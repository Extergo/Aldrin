//! Reading and changing what the menu bar's panels show: network, sound,
//! battery, Wi-Fi networks, Bluetooth, display brightness, and SDR content
//! brightness while the display is in HDR.
//!
//! One background thread does all of it, because several of these are
//! calls into system services and monitor brightness is a conversation
//! with the display over its cable that can take a tenth of a second.
//! The thread reads once a second, or at once after carrying out a
//! [`Command`], and sends a [`Status`] whenever something changed.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use windows::Devices::Radios::{Radio, RadioKind, RadioState};
use windows::Win32::Devices::Display::{
    DestroyPhysicalMonitors, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR,
    GetPhysicalMonitorsFromHMONITOR, PHYSICAL_MONITOR, SetMonitorBrightness,
};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SUCCESS, HANDLE, POINT, PROPERTYKEY};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender,
};
use windows::Win32::NetworkManagement::WiFi::{
    WLAN_AVAILABLE_NETWORK_CONNECTED, WLAN_AVAILABLE_NETWORK_LIST, WLAN_CONNECTION_ATTRIBUTES,
    WLAN_CONNECTION_PARAMETERS, WLAN_INTERFACE_INFO_LIST, WlanCloseHandle, WlanConnect,
    WlanEnumInterfaces, WlanFreeMemory, WlanGetAvailableNetworkList, WlanOpenHandle,
    WlanQueryInterface, WlanScan, dot11_BSS_type_any, wlan_connection_mode_profile,
    wlan_interface_state_connected, wlan_intf_opcode_current_connection,
};
use windows::Win32::Networking::NetworkListManager::{INetworkListManager, NetworkListManager};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::core::{GUID, HSTRING, PCWSTR};

use super::process::Apartment;
use super::window::Notifier;
use crate::menubar::status::{Battery, Command, Network, Output, Sound, Status, Wifi, WifiNetwork};

/// NLM_CONNECTIVITY flags meaning some network, local or internet, over
/// IPv4 or IPv6.
const CONNECTED: i32 = 0x10 | 0x20 | 0x40 | 0x100 | 0x200 | 0x400;
const POLL_INTERVAL: Duration = Duration::from_secs(1);
/// Brightness is read this often, since asking the display is slow.
const BRIGHTNESS_INTERVAL: Duration = Duration::from_secs(5);

/// PKEY_Device_FriendlyName: a sound device's name as Windows shows it.
const FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};

/// The UI thread's end of the background thread.
pub struct Service {
    commands: Sender<Command>,
    readings: Receiver<Status>,
}

impl Service {
    /// Starts the thread. The first reading arrives at once; `notifier`
    /// wakes the UI thread for each.
    pub fn start(notifier: Notifier) -> Self {
        let (commands, inbox) = mpsc::channel();
        let (outbox, readings) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("system".into())
            .spawn(move || run(&inbox, &outbox, notifier));
        if let Err(error) = spawned {
            log::error!("could not start the system thread: {error}");
        }
        Self { commands, readings }
    }

    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    /// The newest reading since the last call, if any.
    pub fn latest(&self) -> Option<Status> {
        self.readings.try_iter().last()
    }
}

/// Reads everything once. For previews and the command line.
pub fn read_once() -> Status {
    let _apartment = Apartment::enter_multithreaded();
    System::new().read()
}

fn run(inbox: &Receiver<Command>, outbox: &Sender<Status>, notifier: Notifier) {
    // Multithreaded, so the radios' asynchronous calls can be waited on.
    let _apartment = match Apartment::enter_multithreaded() {
        Ok(apartment) => apartment,
        Err(error) => {
            log::error!("system readings unavailable: {error}");
            return;
        }
    };
    let mut system = System::new();
    let mut last = None;
    loop {
        let status = system.read();
        if last.as_ref() != Some(&status) {
            if outbox.send(status.clone()).is_err() {
                return;
            }
            notifier.notify();
            last = Some(status);
        }
        match inbox.recv_timeout(POLL_INTERVAL) {
            Ok(first) => {
                // Dragging a slider sends a stream; only the newest of each
                // kind matters.
                let mut pending = vec![first];
                pending.extend(inbox.try_iter());
                for command in coalesce(pending) {
                    system.perform(command);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Keeps the last of each slider command, and every other command, in
/// order.
fn coalesce(commands: Vec<Command>) -> Vec<Command> {
    let same_kind = |a: &Command, b: &Command| {
        matches!(
            (a, b),
            (Command::SetVolume(_), Command::SetVolume(_))
                | (Command::SetBrightness(_), Command::SetBrightness(_))
                | (Command::SetHdrBrightness(_), Command::SetHdrBrightness(_))
        )
    };
    let mut kept: Vec<Command> = Vec::new();
    for command in commands {
        kept.retain(|earlier| !same_kind(earlier, &command));
        kept.push(command);
    }
    kept
}

struct System {
    networks: Option<INetworkListManager>,
    devices: Option<IMMDeviceEnumerator>,
    wlan: Option<HANDLE>,
    wifi_radio: Option<Radio>,
    bluetooth_radio: Option<Radio>,
    brightness: Option<f32>,
    brightness_read: Option<Instant>,
}

impl System {
    fn new() -> Self {
        // SAFETY: COM is initialised on this thread (see the callers); each
        // object is used only on it.
        let networks = unsafe { CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL) }
            .inspect_err(|error| log::warn!("network state unavailable: {error}"))
            .ok();
        // SAFETY: as above.
        let devices = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .inspect_err(|error| log::warn!("sound state unavailable: {error}"))
            .ok();
        let mut version = 0;
        let mut handle = HANDLE::default();
        // SAFETY: both out-pointers are live locals. A PC without Wi-Fi (or
        // with its service stopped) fails here, which only means no Wi-Fi.
        let wlan = (unsafe { WlanOpenHandle(2, None, &mut version, &mut handle) }
            == ERROR_SUCCESS.0)
            .then_some(handle);
        let (wifi_radio, bluetooth_radio) = radios();
        Self {
            networks,
            devices,
            wlan,
            wifi_radio,
            bluetooth_radio,
            brightness: None,
            brightness_read: None,
        }
    }

    fn read(&mut self) -> Status {
        let wifi = self.wifi();
        let network = match &wifi {
            Some(wifi) if let Some(connected) = wifi.networks.iter().find(|n| n.connected) => {
                Network::WiFi {
                    signal: Some(connected.signal),
                }
            }
            _ => match self.wifi_signal() {
                Some(signal) => Network::WiFi { signal },
                None if self.connected() => Network::Ethernet,
                None => Network::Offline,
            },
        };
        if self
            .brightness_read
            .is_none_or(|read| read.elapsed() >= BRIGHTNESS_INTERVAL)
        {
            self.brightness = brightness::get();
            self.brightness_read = Some(Instant::now());
        }
        Status {
            network,
            sound: self.sound(),
            battery: battery(),
            outputs: self.outputs(),
            wifi,
            bluetooth: radio_on(self.bluetooth_radio.as_ref()),
            brightness: self.brightness,
            hdr_brightness: hdr::get(),
        }
    }

    fn perform(&mut self, command: Command) {
        log::debug!("system: {command:?}");
        let result = match &command {
            Command::SetVolume(level) => self.volume().and_then(|volume| {
                // SAFETY: a plain COM call; a null context GUID is allowed.
                unsafe {
                    volume.SetMasterVolumeLevelScalar(level.clamp(0.0, 1.0), std::ptr::null())
                }
                .ok()
            }),
            Command::SetMuted(muted) => self.volume().and_then(|volume| {
                // SAFETY: as above.
                unsafe { volume.SetMute(*muted, std::ptr::null()) }.ok()
            }),
            Command::SetBrightness(level) => {
                let set = brightness::set(*level);
                if set {
                    self.brightness = Some(level.clamp(0.0, 1.0));
                    self.brightness_read = Some(Instant::now());
                }
                set.then_some(())
            }
            Command::SetHdrBrightness(level) => hdr::set(*level).then_some(()),
            Command::SetWifi(on) => set_radio(self.wifi_radio.as_ref(), *on),
            Command::SetBluetooth(on) => set_radio(self.bluetooth_radio.as_ref(), *on),
            Command::Join(profile) => self.join(profile),
            Command::Scan => self.scan(),
        };
        if result.is_none() {
            log::warn!("system: could not {command:?}");
        }
    }

    fn connected(&self) -> bool {
        // SAFETY: a plain COM call on an object owned by this thread.
        self.networks
            .as_ref()
            .and_then(|networks| unsafe { networks.GetConnectivity() }.ok())
            .is_some_and(|flags| flags.0 & CONNECTED != 0)
    }

    /// The first Wi-Fi adapter's id.
    fn interface(&self) -> Option<(HANDLE, GUID, bool)> {
        let handle = self.wlan?;
        // SAFETY: the list is allocated by the WLAN service, read within the
        // count it reports, and freed before returning.
        unsafe {
            let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
            if WlanEnumInterfaces(handle, None, &mut list) != ERROR_SUCCESS.0 || list.is_null() {
                return None;
            }
            let count = (*list).dwNumberOfItems as usize;
            let interfaces = std::slice::from_raw_parts((*list).InterfaceInfo.as_ptr(), count);
            let first = interfaces.first().map(|interface| {
                (
                    handle,
                    interface.InterfaceGuid,
                    interface.isState == wlan_interface_state_connected,
                )
            });
            WlanFreeMemory(list.cast());
            first
        }
    }

    /// Signal of the connected network when the list is withheld.
    fn wifi_signal(&self) -> Option<Option<u8>> {
        let (handle, guid, connected) = self.interface()?;
        if !connected {
            return None;
        }
        // SAFETY: the attributes are allocated by the WLAN service, read only
        // within the size it reports, and freed before returning.
        unsafe {
            let mut size = 0;
            let mut data = std::ptr::null_mut();
            let queried = WlanQueryInterface(
                handle,
                &guid,
                wlan_intf_opcode_current_connection,
                None,
                &mut size,
                &mut data,
                None,
            ) == ERROR_SUCCESS.0;
            if !queried || data.is_null() {
                return Some(None);
            }
            let signal = (size as usize >= size_of::<WLAN_CONNECTION_ATTRIBUTES>()).then(|| {
                let attributes = &*data.cast::<WLAN_CONNECTION_ATTRIBUTES>();
                attributes
                    .wlanAssociationAttributes
                    .wlanSignalQuality
                    .min(100) as u8
            });
            WlanFreeMemory(data);
            Some(signal)
        }
    }

    fn wifi(&self) -> Option<Wifi> {
        let (handle, guid, _) = self.interface()?;
        let on = radio_on(self.wifi_radio.as_ref()).unwrap_or(true);
        let mut wifi = Wifi {
            on,
            ..Wifi::default()
        };
        if !on {
            return Some(wifi);
        }
        // SAFETY: the list is allocated by the WLAN service, read within the
        // count it reports, and freed before returning.
        unsafe {
            let mut list: *mut WLAN_AVAILABLE_NETWORK_LIST = std::ptr::null_mut();
            let result = WlanGetAvailableNetworkList(handle, &guid, 0, None, &mut list);
            if result == ERROR_ACCESS_DENIED.0 {
                wifi.location_denied = true;
                return Some(wifi);
            }
            if result != ERROR_SUCCESS.0 || list.is_null() {
                return Some(wifi);
            }
            let count = (*list).dwNumberOfItems as usize;
            let entries = std::slice::from_raw_parts((*list).Network.as_ptr(), count);
            for entry in entries {
                let length = (entry.dot11Ssid.uSSIDLength as usize).min(32);
                let ssid = String::from_utf8_lossy(&entry.dot11Ssid.ucSSID[..length]).into_owned();
                if ssid.is_empty() {
                    continue;
                }
                let profile_end = entry
                    .strProfileName
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.strProfileName.len());
                let profile = String::from_utf16_lossy(&entry.strProfileName[..profile_end]);
                wifi.networks.push(WifiNetwork {
                    ssid,
                    signal: entry.wlanSignalQuality.min(100) as u8,
                    secured: entry.bSecurityEnabled.as_bool(),
                    profile: (!profile.is_empty()).then_some(profile),
                    connected: entry.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED != 0,
                });
            }
            WlanFreeMemory(list.cast());
        }
        wifi.networks = crate::menubar::status::tidy_networks(std::mem::take(&mut wifi.networks));
        Some(wifi)
    }

    fn scan(&self) -> Option<()> {
        let (handle, guid, _) = self.interface()?;
        // SAFETY: plain call with a live GUID; results arrive in later reads.
        (unsafe { WlanScan(handle, &guid, None, None, None) } == ERROR_SUCCESS.0).then_some(())
    }

    fn join(&self, profile: &str) -> Option<()> {
        let (handle, guid, _) = self.interface()?;
        let profile = HSTRING::from(profile);
        let parameters = WLAN_CONNECTION_PARAMETERS {
            wlanConnectionMode: wlan_connection_mode_profile,
            strProfile: PCWSTR(profile.as_ptr()),
            dot11BssType: dot11_BSS_type_any,
            ..Default::default()
        };
        // SAFETY: the parameters and the profile name outlive the call.
        (unsafe { WlanConnect(handle, &guid, &parameters, None) } == ERROR_SUCCESS.0).then_some(())
    }

    fn volume(&self) -> Option<IAudioEndpointVolume> {
        let devices = self.devices.as_ref()?;
        // SAFETY: plain COM calls on objects owned by this thread. The
        // default device is looked up each time, so switching outputs is
        // followed.
        unsafe {
            let device = devices.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
            device.Activate(CLSCTX_ALL, None).ok()
        }
    }

    fn sound(&self) -> Option<Sound> {
        let volume = self.volume()?;
        // SAFETY: plain COM calls on an object owned by this thread.
        unsafe {
            Some(Sound {
                level: volume.GetMasterVolumeLevelScalar().ok()?,
                muted: volume.GetMute().ok()?.as_bool(),
            })
        }
    }

    fn outputs(&self) -> Vec<Output> {
        let Some(devices) = self.devices.as_ref() else {
            return Vec::new();
        };
        // SAFETY: plain COM calls on objects owned by this thread. Strings
        // Windows allocates are copied and freed with CoTaskMemFree.
        unsafe {
            let default_id = devices
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .and_then(|device| device.GetId())
                .ok()
                .map(|id| {
                    let text = id.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(id.0.cast()));
                    text
                });
            let Ok(collection) = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else {
                return Vec::new();
            };
            let count = collection.GetCount().unwrap_or(0);
            (0..count)
                .filter_map(|index| {
                    let device = collection.Item(index).ok()?;
                    let id = device.GetId().ok()?;
                    let id_text = id.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(id.0.cast()));
                    let store = device.OpenPropertyStore(STGM_READ).ok()?;
                    let value = store.GetValue(&FRIENDLY_NAME).ok()?;
                    let name = PropVariantToStringAlloc(&value).ok()?;
                    let name_text = name.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(name.0.cast()));
                    Some(Output {
                        name: name_text,
                        default: default_id.as_deref() == Some(id_text.as_str()),
                    })
                })
                .collect()
        }
    }
}

impl Drop for System {
    fn drop(&mut self) {
        if let Some(handle) = self.wlan {
            // SAFETY: closes the handle opened in `new`, once.
            unsafe { WlanCloseHandle(handle, None) };
        }
    }
}

/// The Wi-Fi and Bluetooth radios, through the same API Quick Settings
/// uses for its switches.
fn radios() -> (Option<Radio>, Option<Radio>) {
    let all = Radio::GetRadiosAsync().and_then(|operation| operation.join());
    let Ok(all) = all else {
        return (None, None);
    };
    let find = |kind: RadioKind| {
        all.clone()
            .into_iter()
            .find(|radio| radio.Kind().is_ok_and(|k| k == kind))
    };
    (find(RadioKind::WiFi), find(RadioKind::Bluetooth))
}

fn radio_on(radio: Option<&Radio>) -> Option<bool> {
    radio?.State().ok().map(|state| state == RadioState::On)
}

fn set_radio(radio: Option<&Radio>, on: bool) -> Option<()> {
    let state = if on { RadioState::On } else { RadioState::Off };
    radio?
        .SetStateAsync(state)
        .and_then(|operation| operation.join())
        .ok()
        .map(drop)
}

fn battery() -> Option<Battery> {
    let mut power = SYSTEM_POWER_STATUS::default();
    // SAFETY: `power` is a live out-parameter of the right type.
    unsafe { GetSystemPowerStatus(&mut power) }.ok()?;
    // 128: no system battery; 255: unknown.
    if power.BatteryFlag & 128 != 0 || power.BatteryFlag == 255 || power.BatteryLifePercent > 100 {
        return None;
    }
    Some(Battery {
        percent: power.BatteryLifePercent,
        charging: power.BatteryFlag & 8 != 0,
        plugged_in: power.ACLineStatus == 1,
    })
}

/// The primary display's brightness over DDC/CI, the standard way a PC
/// talks to its monitor. Displays that do not support it have no slider.
mod brightness {
    use super::*;

    /// Runs `body` on the primary display's physical monitors.
    fn with_monitors<T>(body: impl FnOnce(&[PHYSICAL_MONITOR]) -> Option<T>) -> Option<T> {
        // SAFETY: the physical monitor handles are created for this call and
        // destroyed before returning; the array is sized from Windows' count.
        unsafe {
            let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
            let mut count = 0;
            GetNumberOfPhysicalMonitorsFromHMONITOR(monitor, &mut count).ok()?;
            if count == 0 {
                return None;
            }
            let mut monitors = vec![PHYSICAL_MONITOR::default(); count as usize];
            GetPhysicalMonitorsFromHMONITOR(monitor, &mut monitors).ok()?;
            let result = body(&monitors);
            let _ = DestroyPhysicalMonitors(&monitors);
            result
        }
    }

    pub fn get() -> Option<f32> {
        with_monitors(|monitors| {
            monitors.iter().find_map(|monitor| {
                let (mut low, mut current, mut high) = (0, 0, 0);
                // SAFETY: a live handle and three live out-parameters.
                let ok = unsafe {
                    GetMonitorBrightness(
                        monitor.hPhysicalMonitor,
                        &mut low,
                        &mut current,
                        &mut high,
                    )
                } != 0;
                (ok && high > low)
                    .then(|| (current.saturating_sub(low)) as f32 / (high - low) as f32)
            })
        })
    }

    pub fn set(level: f32) -> bool {
        with_monitors(|monitors| {
            let mut any = false;
            for monitor in monitors {
                let (mut low, mut current, mut high) = (0, 0, 0);
                // SAFETY: as above, then a plain set on the same handle.
                unsafe {
                    if GetMonitorBrightness(
                        monitor.hPhysicalMonitor,
                        &mut low,
                        &mut current,
                        &mut high,
                    ) != 0
                        && high > low
                    {
                        let value =
                            low + ((high - low) as f32 * level.clamp(0.0, 1.0)).round() as u32;
                        any |= SetMonitorBrightness(monitor.hPhysicalMonitor, value) != 0;
                    }
                }
            }
            any.then_some(())
        })
        .is_some()
    }
}

/// SDR content brightness: how bright ordinary content is while the
/// display is in HDR, the slider under Settings > Display > HDR. In HDR the
/// monitor shows absolute brightness and usually locks its own control, so
/// this is the brightness there is.
///
/// Reading it is documented. Changing it is not: Settings does it through
/// `DisplayConfigSetDeviceInfo` with a private request type, the same one
/// open-source brightness tools use. If a Windows update changes that, the
/// call fails and the slider snaps back to Windows' value.
mod hdr {
    use windows::Win32::Devices::Display::{
        DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
        DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
        DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_DEVICE_INFO_TYPE,
        DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
        DISPLAYCONFIG_SDR_WHITE_LEVEL, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
        DisplayConfigGetDeviceInfo, DisplayConfigSetDeviceInfo, GetDisplayConfigBufferSizes,
        QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
    };
    use windows::Win32::Foundation::{ERROR_SUCCESS, LUID, POINT};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFOEXW, MonitorFromPoint,
    };

    /// Windows' range, in thousandths of 80 nits: 80 to 480 nits, the ends
    /// of the Settings slider.
    const LOWEST: u32 = 1000;
    const HIGHEST: u32 = 6000;

    /// The request type Settings sets SDR white with.
    const SET_SDR_WHITE_LEVEL: DISPLAYCONFIG_DEVICE_INFO_TYPE =
        DISPLAYCONFIG_DEVICE_INFO_TYPE(0xFFFF_FFEE_u32 as i32);

    #[repr(C)]
    struct SetSdrWhiteLevel {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
        level: u32,
        /// 1 keeps the value, as Settings does when its slider is let go.
        final_value: u8,
    }

    fn header<T>(
        kind: DISPLAYCONFIG_DEVICE_INFO_TYPE,
        adapter: LUID,
        id: u32,
    ) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
        DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: kind,
            size: size_of::<T>() as u32,
            adapterId: adapter,
            id,
        }
    }

    /// The display targets showing the primary display: one, or several
    /// when it is mirrored.
    fn primary_targets() -> Vec<(LUID, u32)> {
        // SAFETY: every out-parameter is a live local of the right type and
        // size; the arrays are sized from Windows' own counts and trimmed to
        // what it filled in.
        unsafe {
            let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            if !GetMonitorInfoW(monitor, &mut info.monitorInfo).as_bool() {
                return Vec::new();
            }
            let (mut path_count, mut mode_count) = (0, 0);
            if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count)
                != ERROR_SUCCESS
            {
                return Vec::new();
            }
            let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
            let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
            if QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut path_count,
                paths.as_mut_ptr(),
                &mut mode_count,
                modes.as_mut_ptr(),
                None,
            ) != ERROR_SUCCESS
            {
                return Vec::new();
            }
            paths.truncate(path_count as usize);
            paths
                .iter()
                .filter(|path| {
                    let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                        header: header::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>(
                            DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                            path.sourceInfo.adapterId,
                            path.sourceInfo.id,
                        ),
                        ..Default::default()
                    };
                    DisplayConfigGetDeviceInfo(&mut source.header) == 0
                        && source.viewGdiDeviceName == info.szDevice
                })
                .map(|path| (path.targetInfo.adapterId, path.targetInfo.id))
                .collect()
        }
    }

    /// In HDR, as opposed to SDR or wide colour on an SDR display.
    fn in_hdr(adapter: LUID, id: u32) -> bool {
        let mut info = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
            header: header::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>(
                DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
                adapter,
                id,
            ),
            ..Default::default()
        };
        // SAFETY: the packet is a live local whose header gives its size.
        if unsafe { DisplayConfigGetDeviceInfo(&mut info.header) } != 0 {
            return false;
        }
        // SAFETY: the union is a plain u32 of flags either way.
        let flags = unsafe { info.Anonymous.value };
        // Bit 1: advanced colour enabled; bit 2: wide colour enforced, which
        // is advanced colour on an SDR display.
        flags & 0b10 != 0 && flags & 0b100 == 0
    }

    fn white_level(adapter: LUID, id: u32) -> Option<u32> {
        let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL {
            header: header::<DISPLAYCONFIG_SDR_WHITE_LEVEL>(
                DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
                adapter,
                id,
            ),
            SDRWhiteLevel: 0,
        };
        // SAFETY: as above.
        (unsafe { DisplayConfigGetDeviceInfo(&mut white.header) } == 0)
            .then_some(white.SDRWhiteLevel)
    }

    /// The primary display's SDR content brightness from 0.0 to 1.0 while
    /// it is in HDR; `None` in SDR.
    pub fn get() -> Option<f32> {
        let (adapter, id) = primary_targets()
            .into_iter()
            .find(|&(adapter, id)| in_hdr(adapter, id))?;
        white_level(adapter, id).map(to_slider)
    }

    pub fn set(value: f32) -> bool {
        let level = from_slider(value);
        let mut any = false;
        for (adapter, id) in primary_targets() {
            if !in_hdr(adapter, id) {
                continue;
            }
            let packet = SetSdrWhiteLevel {
                header: header::<SetSdrWhiteLevel>(SET_SDR_WHITE_LEVEL, adapter, id),
                level,
                final_value: 1,
            };
            // SAFETY: the packet is a live local whose header gives its size.
            any |= unsafe { DisplayConfigSetDeviceInfo(&packet.header) } == 0;
        }
        any
    }

    pub(super) fn to_slider(level: u32) -> f32 {
        (level.clamp(LOWEST, HIGHEST) - LOWEST) as f32 / (HIGHEST - LOWEST) as f32
    }

    pub(super) fn from_slider(value: f32) -> u32 {
        LOWEST + ((HIGHEST - LOWEST) as f32 * value.clamp(0.0, 1.0)).round() as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hdr_slider_spans_the_settings_range() {
        assert_eq!(hdr::from_slider(0.0), 1000);
        assert_eq!(hdr::from_slider(1.0), 6000);
        assert_eq!(hdr::from_slider(0.5), 3500);
        assert_eq!(hdr::to_slider(1000), 0.0);
        assert_eq!(hdr::to_slider(6000), 1.0);
        // Out-of-range readings stay on the slider.
        assert_eq!(hdr::to_slider(500), 0.0);
        assert_eq!(hdr::to_slider(9000), 1.0);
    }

    #[test]
    fn slider_streams_keep_only_the_newest_value_of_each_kind() {
        let kept = coalesce(vec![
            Command::SetVolume(0.1),
            Command::SetBrightness(0.5),
            Command::SetVolume(0.2),
            Command::SetMuted(false),
            Command::SetVolume(0.3),
        ]);
        assert_eq!(
            kept,
            [
                Command::SetBrightness(0.5),
                Command::SetMuted(false),
                Command::SetVolume(0.3)
            ]
        );
    }
}
