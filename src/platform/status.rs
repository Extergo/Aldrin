//! Readings for the menu bar: network, sound, battery, the clock, and
//! names of people and programs.
//!
//! Network, sound and battery are read once a second on a background
//! thread, since some of them are calls into system services, and only
//! changes are sent on. The clock is cheap and read on the UI thread.

use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE};
use windows::Win32::Globalization::{
    GetDateFormatEx, GetLocaleInfoEx, GetTimeFormatEx, LOCALE_SLONGDATE, TIME_NOSECONDS,
};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender};
use windows::Win32::NetworkManagement::WiFi::{
    WLAN_CONNECTION_ATTRIBUTES, WLAN_INTERFACE_INFO_LIST, WlanCloseHandle, WlanEnumInterfaces,
    WlanFreeMemory, WlanOpenHandle, WlanQueryInterface, wlan_interface_state_connected,
    wlan_intf_opcode_current_connection,
};
use windows::Win32::Networking::NetworkListManager::{INetworkListManager, NetworkListManager};
use windows::Win32::Security::Authentication::Identity::{GetUserNameExW, NameDisplay};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use super::process::Apartment;
use super::window::Notifier;
use crate::menubar::status::{Battery, Network, Sound, Status};

/// NLM_CONNECTIVITY flags meaning some network, local or internet, over
/// IPv4 or IPv6.
const CONNECTED: i32 = 0x10 | 0x20 | 0x40 | 0x100 | 0x200 | 0x400;
const POLL_INTERVAL: Duration = Duration::from_secs(1);

/// Starts reading network, sound and battery. The first reading is sent at
/// once, then each change; `notifier` wakes the UI thread for each.
pub fn watch(notifier: Notifier) -> Receiver<Status> {
    let (sender, receiver) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("status".into())
        .spawn(move || {
            let _apartment = match Apartment::enter() {
                Ok(apartment) => apartment,
                Err(error) => {
                    log::error!("status readings unavailable: {error}");
                    return;
                }
            };
            let mut reader = Reader::new();
            let mut last = None;
            loop {
                let status = reader.read();
                if last != Some(status) {
                    if sender.send(status).is_err() {
                        return;
                    }
                    notifier.notify();
                    last = Some(status);
                }
                std::thread::sleep(POLL_INTERVAL);
            }
        });
    if let Err(error) = spawned {
        log::error!("could not start the status thread: {error}");
    }
    receiver
}

/// Reads everything once. For previews and the command line.
pub fn read_once() -> Status {
    let _apartment = Apartment::enter();
    Reader::new().read()
}

struct Reader {
    networks: Option<INetworkListManager>,
    devices: Option<IMMDeviceEnumerator>,
    wlan: Option<HANDLE>,
}

impl Reader {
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
        Self {
            networks,
            devices,
            wlan,
        }
    }

    fn read(&mut self) -> Status {
        Status {
            network: self.network(),
            sound: self.sound(),
            battery: battery(),
        }
    }

    fn network(&self) -> Network {
        if let Some(signal) = self.wifi() {
            return Network::WiFi { signal };
        }
        // SAFETY: a plain COM call on an object owned by this thread.
        let connected = self
            .networks
            .as_ref()
            .and_then(|networks| unsafe { networks.GetConnectivity() }.ok())
            .is_some_and(|flags| flags.0 & CONNECTED != 0);
        if connected {
            Network::Ethernet
        } else {
            Network::Offline
        }
    }

    /// `Some` if a Wi-Fi adapter is connected, with its signal if Windows
    /// will share it (recent versions may want location permission).
    fn wifi(&self) -> Option<Option<u8>> {
        let handle = self.wlan?;
        // SAFETY: the interface list and connection attributes are
        // allocated by the WLAN service, read only within the sizes it
        // reports, and freed with WlanFreeMemory before returning.
        unsafe {
            let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
            if WlanEnumInterfaces(handle, None, &mut list) != ERROR_SUCCESS.0 || list.is_null() {
                return None;
            }
            let count = (*list).dwNumberOfItems as usize;
            let interfaces = std::slice::from_raw_parts((*list).InterfaceInfo.as_ptr(), count);
            let connected = interfaces
                .iter()
                .find(|interface| interface.isState == wlan_interface_state_connected)
                .map(|interface| interface.InterfaceGuid);
            WlanFreeMemory(list.cast());
            let guid = connected?;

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

    fn sound(&self) -> Option<Sound> {
        let devices = self.devices.as_ref()?;
        // SAFETY: plain COM calls on objects owned by this thread. The
        // default device is looked up each time, so switching outputs is
        // followed.
        unsafe {
            let device = devices.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
            let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None).ok()?;
            Some(Sound {
                level: volume.GetMasterVolumeLevelScalar().ok()?,
                muted: volume.GetMute().ok()?.as_bool(),
            })
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        if let Some(handle) = self.wlan {
            // SAFETY: closes the handle opened in `new`, once.
            unsafe { WlanCloseHandle(handle, None) };
        }
    }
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
    })
}

/// The clock as macOS shows it, in the user's language and with their
/// 12- or 24-hour preference: "Sun 22 Nov  14:05".
pub fn clock() -> String {
    let date = format_with(|buffer| {
        let pattern = HSTRING::from(date_pattern());
        // SAFETY: null locale and date mean the user's locale and now; the
        // buffer is a live slice the call writes within.
        unsafe {
            GetDateFormatEx(
                PCWSTR::null(),
                Default::default(),
                None,
                &pattern,
                buffer,
                PCWSTR::null(),
            )
        }
    });
    let time = format_with(|buffer| {
        // SAFETY: as above, with the user's own time format.
        unsafe { GetTimeFormatEx(PCWSTR::null(), TIME_NOSECONDS, None, PCWSTR::null(), buffer) }
    });
    format!("{date}  {time}")
}

fn date_pattern() -> &'static str {
    let long_date = format_with(|buffer| {
        // SAFETY: null locale means the user's; the buffer is live.
        unsafe { GetLocaleInfoEx(PCWSTR::null(), LOCALE_SLONGDATE, buffer) }
    });
    crate::menubar::layout::clock_date_pattern(&long_date)
}

/// Calls a Windows formatter that fills a UTF-16 buffer and returns the
/// count written including the terminator, or 0 on failure.
fn format_with(call: impl FnOnce(Option<&mut [u16]>) -> i32) -> String {
    let mut buffer = [0u16; 128];
    let written = call(Some(&mut buffer));
    let len = (written.max(1) as usize - 1).min(buffer.len());
    String::from_utf16_lossy(&buffer[..len])
}

/// The signed-in person's name as Windows displays it, or their account
/// name if it has none.
pub fn user_name() -> String {
    let mut buffer = [0u16; 256];
    let mut size = buffer.len() as u32;
    // SAFETY: the buffer and its size are live; on success `size` is the
    // count written without the terminator.
    let ok = unsafe { GetUserNameExW(NameDisplay, Some(PWSTR(buffer.as_mut_ptr())), &mut size) };
    let display = ok
        .then(|| String::from_utf16_lossy(&buffer[..(size as usize).min(buffer.len())]))
        .filter(|name| !name.trim().is_empty());
    display
        .or_else(|| std::env::var("USERNAME").ok())
        .unwrap_or_else(|| "User".into())
}

/// A program's own description of itself (the "File description" in its
/// properties), such as "Google Chrome" for chrome.exe.
pub fn describe_executable(path: &str) -> Option<String> {
    let path = HSTRING::from(path);
    // SAFETY: the version block is allocated at the size Windows asks for
    // and only read through VerQueryValue, whose pointers point into it and
    // are used before it is dropped.
    unsafe {
        let size = GetFileVersionInfoSizeW(&path, None);
        if size == 0 {
            return None;
        }
        let mut block = vec![0u8; size as usize];
        GetFileVersionInfoW(&path, None, size, block.as_mut_ptr().cast()).ok()?;

        let mut pointer = std::ptr::null_mut();
        let mut len = 0;
        let translations: &[u16] = if VerQueryValueW(
            block.as_ptr().cast(),
            w!("\\VarFileInfo\\Translation"),
            &mut pointer,
            &mut len,
        )
        .as_bool()
            && len >= 4
        {
            std::slice::from_raw_parts(pointer.cast::<u16>(), len as usize / 2)
        } else {
            // US English, Unicode: the most common.
            &[0x0409, 0x04B0]
        };
        translations.as_chunks::<2>().0.iter().find_map(|pair| {
            let query = HSTRING::from(format!(
                "\\StringFileInfo\\{:04x}{:04x}\\FileDescription",
                pair[0], pair[1]
            ));
            let mut pointer = std::ptr::null_mut();
            let mut len = 0;
            if !VerQueryValueW(block.as_ptr().cast(), &query, &mut pointer, &mut len).as_bool()
                || len == 0
            {
                return None;
            }
            let text = std::slice::from_raw_parts(pointer.cast::<u16>(), len as usize);
            let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
            let name = String::from_utf16_lossy(&text[..end]).trim().to_string();
            (!name.is_empty()).then_some(name)
        })
    }
}
