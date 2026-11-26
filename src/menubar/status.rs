//! What the status items on the right of the menu bar show, and which
//! icon stands for each state. The readings come from `platform::status`.
//!
//! Icons are glyphs from Segoe Fluent Icons, the icon font Windows 11
//! draws its own taskbar with, so every state Windows can be in has a
//! matching picture.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Network {
    Offline,
    Ethernet,
    /// Signal quality from 0 to 100, if Windows would say.
    WiFi {
        signal: Option<u8>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sound {
    /// The default output's volume, 0.0 to 1.0.
    pub level: f32,
    pub muted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
    /// Running on mains power, whether or not it is charging.
    pub plugged_in: bool,
}

/// A sound output device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Output {
    pub name: String,
    /// The one Windows plays through by default.
    pub default: bool,
}

/// A Wi-Fi network in range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WifiNetwork {
    pub ssid: String,
    /// 0 to 100.
    pub signal: u8,
    pub secured: bool,
    /// Windows' saved profile for it, through which it can be joined.
    pub profile: Option<String>,
    pub connected: bool,
}

/// The Wi-Fi adapter, when there is one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wifi {
    /// The radio is on.
    pub on: bool,
    /// Networks in range, connected first, then strongest first.
    pub networks: Vec<WifiNetwork>,
    /// Windows withholds the list until desktop apps may use location.
    pub location_denied: bool,
}

/// Everything the status items and their panels show except the clock.
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub network: Network,
    /// `None` when there is no output device.
    pub sound: Option<Sound>,
    /// `None` on a PC without a battery, which then shows no battery item.
    pub battery: Option<Battery>,
    pub outputs: Vec<Output>,
    /// `None` without a Wi-Fi adapter.
    pub wifi: Option<Wifi>,
    /// Whether the Bluetooth radio is on; `None` without one.
    pub bluetooth: Option<bool>,
    /// The display's brightness from 0.0 to 1.0, if it can be changed.
    pub brightness: Option<f32>,
    /// While the display is in HDR: Windows' SDR content brightness from
    /// 0.0 to 1.0 of its range. `None` in SDR.
    pub hdr_brightness: Option<f32>,
}

impl Default for Status {
    fn default() -> Self {
        Self {
            network: Network::Offline,
            sound: None,
            battery: None,
            outputs: Vec::new(),
            wifi: None,
            bluetooth: None,
            brightness: None,
            hdr_brightness: None,
        }
    }
}

/// Changes the panels ask for, carried out off the UI thread.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    SetVolume(f32),
    SetMuted(bool),
    SetBrightness(f32),
    SetHdrBrightness(f32),
    SetWifi(bool),
    SetBluetooth(bool),
    /// Join a network through its saved profile.
    Join(String),
    /// Look for Wi-Fi networks now, for an open Wi-Fi panel.
    Scan,
}

/// Icons the panels draw, from the same font.
pub mod glyph {
    pub const WIFI: char = '\u{E701}';
    pub const ETHERNET: char = '\u{E839}';
    pub const BLUETOOTH: char = '\u{E702}';
    pub const BRIGHTNESS: char = '\u{E706}';
    pub const SPEAKER: char = '\u{E995}';
    pub const SPEAKER_MUTED: char = '\u{E74F}';
    pub const OUTPUT: char = '\u{E7F5}';
    pub const HEADPHONES: char = '\u{E7F6}';
    pub const LOCK: char = '\u{E72E}';
}

/// Windows lists a network once per profile and once without; keeps one
/// entry per name (the connected one, else one with a saved profile, else
/// the strongest), connected first, then strongest first.
pub fn tidy_networks(networks: Vec<WifiNetwork>) -> Vec<WifiNetwork> {
    let rank = |n: &WifiNetwork| (n.connected, n.profile.is_some(), n.signal);
    let mut kept: Vec<WifiNetwork> = Vec::new();
    for network in networks {
        match kept.iter_mut().find(|k| k.ssid == network.ssid) {
            Some(existing) if rank(&network) > rank(existing) => *existing = network,
            Some(_) => {}
            None => kept.push(network),
        }
    }
    kept.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then(b.signal.cmp(&a.signal))
            .then(a.ssid.cmp(&b.ssid))
    });
    kept
}

impl Output {
    /// Headphones for anything that sounds like them, else a speaker.
    pub fn glyph(&self) -> char {
        let name = self.name.to_lowercase();
        if ["headphone", "headset", "earbud", "airpods", "buds"]
            .iter()
            .any(|word| name.contains(word))
        {
            glyph::HEADPHONES
        } else {
            glyph::OUTPUT
        }
    }
}

impl Network {
    pub fn glyph(self) -> char {
        match self {
            Network::Offline => '\u{F384}',
            Network::Ethernet => '\u{E839}',
            Network::WiFi { signal: None } => '\u{E701}',
            Network::WiFi {
                signal: Some(signal),
            } => match signal {
                0..=24 => '\u{E872}',
                25..=49 => '\u{E873}',
                50..=74 => '\u{E874}',
                _ => '\u{E701}',
            },
        }
    }
}

impl Sound {
    pub fn glyph(self) -> char {
        if self.muted {
            return '\u{E74F}';
        }
        match (self.level * 100.0).round() as u32 {
            0 => '\u{E992}',
            1..=33 => '\u{E993}',
            34..=66 => '\u{E994}',
            _ => '\u{E995}',
        }
    }
}

impl Battery {
    /// One glyph per tenth of charge, with a charging set alongside.
    pub fn glyph(self) -> char {
        let tenths = u32::from(self.percent.min(100)).div_ceil(10);
        let first = if self.charging { 0xEBAB } else { 0xEBA0 };
        char::from_u32(first + tenths).unwrap_or('\u{EBA0}')
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn networks_are_listed_once_connected_first_then_by_signal() {
        let network = |ssid: &str, signal, profile: bool, connected| WifiNetwork {
            ssid: ssid.into(),
            signal,
            secured: true,
            profile: profile.then(|| ssid.to_string()),
            connected,
        };
        let tidy = tidy_networks(vec![
            network("Cafe", 90, false, false),
            network("Home", 40, false, false),
            network("Home", 40, true, true),
            network("Neighbour", 60, false, false),
        ]);
        let names: Vec<_> = tidy.iter().map(|n| n.ssid.as_str()).collect();
        assert_eq!(names, ["Home", "Cafe", "Neighbour"]);
        assert!(tidy[0].connected && tidy[0].profile.is_some());
    }

    #[test]
    fn headphones_look_like_headphones() {
        let output = |name: &str| Output {
            name: name.into(),
            default: false,
        };
        assert_eq!(output("Headphones (WH-1000XM5)").glyph(), glyph::HEADPHONES);
        assert_eq!(output("Speakers (Realtek)").glyph(), glyph::OUTPUT);
    }

    #[test]
    fn wifi_bars_follow_signal() {
        let wifi = |signal| Network::WiFi { signal }.glyph();
        assert_eq!(wifi(Some(10)), '\u{E872}');
        assert_eq!(wifi(Some(40)), '\u{E873}');
        assert_eq!(wifi(Some(60)), '\u{E874}');
        assert_eq!(wifi(Some(90)), '\u{E701}');
        // Unknown strength shows full bars rather than a weak signal.
        assert_eq!(wifi(None), '\u{E701}');
    }

    #[test]
    fn sound_follows_level_and_mute() {
        let sound = |level, muted| Sound { level, muted }.glyph();
        assert_eq!(sound(0.0, false), '\u{E992}');
        assert_eq!(sound(0.2, false), '\u{E993}');
        assert_eq!(sound(0.5, false), '\u{E994}');
        assert_eq!(sound(1.0, false), '\u{E995}');
        assert_eq!(sound(1.0, true), '\u{E74F}');
    }

    #[test]
    fn battery_rounds_up_to_the_next_tenth() {
        let battery = |percent, charging| {
            Battery {
                percent,
                charging,
                plugged_in: charging,
            }
            .glyph()
        };
        assert_eq!(battery(0, false), '\u{EBA0}');
        assert_eq!(battery(1, false), '\u{EBA1}');
        assert_eq!(battery(100, false), '\u{EBAA}');
        assert_eq!(battery(100, true), '\u{EBB5}');
        assert_eq!(battery(250, false), '\u{EBAA}');
    }
}
