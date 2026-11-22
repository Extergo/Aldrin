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
}

/// Everything the status items show except the clock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Status {
    pub network: Network,
    /// `None` when there is no output device.
    pub sound: Option<Sound>,
    /// `None` on a PC without a battery, which then shows no battery item.
    pub battery: Option<Battery>,
}

impl Default for Status {
    fn default() -> Self {
        Self {
            network: Network::Offline,
            sound: None,
            battery: None,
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
        let battery = |percent, charging| Battery { percent, charging }.glyph();
        assert_eq!(battery(0, false), '\u{EBA0}');
        assert_eq!(battery(1, false), '\u{EBA1}');
        assert_eq!(battery(100, false), '\u{EBAA}');
        assert_eq!(battery(100, true), '\u{EBB5}');
        assert_eq!(battery(250, false), '\u{EBAA}');
    }
}
