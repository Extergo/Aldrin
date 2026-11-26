//! What each menu bar panel contains and where: Control Center, Sound,
//! Wi-Fi, Battery and the calendar under the clock. Modelled on the
//! panels the same items open on macOS.
//!
//! Pure: a [`Sheet`] is a list of positioned [`Widget`]s built from the
//! current readings. The panel controller paints them and turns clicks
//! into their [`Action`]s.

use super::calendar::Today;
use super::status::{Status, glyph};
use crate::geometry::{Point, Rect};

/// The panels, one per status item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    ControlCenter,
    Network,
    Sound,
    Battery,
    Clock,
}

/// What a widget does when clicked or dragged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    ToggleWifi,
    ToggleBluetooth,
    /// A slider; its value comes from where the pointer is.
    Volume,
    Brightness,
    /// SDR content brightness, while the display is in HDR.
    HdrBrightness,
    /// Replace this panel with another, as Control Center's modules do.
    Show(Kind),
    /// Join the Wi-Fi network at this index of the readings' list.
    Join(usize),
    /// A network Windows has no profile for; Windows asks for its password.
    JoinNew,
    /// Open a Windows Settings page.
    Settings(&'static str),
    Notifications,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Look {
    /// A Control Center module's rounded background.
    Tile,
    /// A panel or module heading, in bold.
    Title(String),
    /// A value at the right end of a title row, such as "85%".
    Value(String),
    /// A small section heading, such as "Output".
    Header(String),
    Text(String),
    /// An on/off switch.
    Switch(bool),
    /// A round button with an icon, blue when on.
    Circle {
        glyph: char,
        on: bool,
        enabled: bool,
    },
    /// A name and a status line next to a [`Look::Circle`].
    Named {
        title: String,
        detail: String,
    },
    Slider {
        value: f32,
        glyph: char,
        /// Greyed out when off.
        enabled: bool,
    },
    /// A menu row, highlighted under the pointer.
    Row {
        circle: Option<(char, bool)>,
        text: String,
        /// Dim text at the right end.
        detail: Option<String>,
        /// A small icon at the right end, such as a lock.
        trailing: Option<char>,
    },
    Separator,
    /// The calendar's month, in red capitals.
    Month(String),
    Weekday(String),
    Day {
        number: u32,
        today: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Widget {
    pub rect: Rect,
    pub look: Look,
    pub action: Option<Action>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sheet {
    pub width: i32,
    pub height: i32,
    pub widgets: Vec<Widget>,
}

/// Logical pixels.
mod size {
    pub const MENU_WIDTH: f32 = 290.0;
    pub const CONTROL_CENTER_WIDTH: f32 = 320.0;
    pub const PADDING: f32 = 10.0;
    /// Rows sit this far in from the panel's edge.
    pub const ROW_INSET: f32 = 6.0;
    pub const ROW: f32 = 30.0;
    pub const TITLE: f32 = 32.0;
    pub const HEADER: f32 = 24.0;
    pub const SEPARATOR: f32 = 11.0;
    pub const CIRCLE: f32 = 28.0;
    pub const SLIDER: f32 = 24.0;
    pub const TILE_ROW: f32 = 46.0;
    pub const SWITCH_WIDTH: f32 = 34.0;
    pub const DAY: f32 = 34.0;
}

pub const PANEL_RADIUS: f32 = 16.0;
pub const TILE_RADIUS: f32 = 14.0;
pub const ROW_RADIUS: f32 = 6.0;

impl Sheet {
    pub fn build(kind: Kind, status: &Status, today: &Today, scale: f32) -> Self {
        let mut builder = Builder::new(scale, kind);
        match kind {
            Kind::ControlCenter => builder.control_center(status),
            Kind::Network => builder.network(status),
            Kind::Sound => builder.sound(status),
            Kind::Battery => builder.battery(status),
            Kind::Clock => builder.clock(today),
        }
        builder.finish()
    }

    /// The topmost widget with an action under `point`.
    pub fn hit(&self, point: Point) -> Option<usize> {
        self.widgets
            .iter()
            .rposition(|widget| widget.action.is_some() && widget.rect.contains(point))
    }

    /// A slider's value at horizontal position `x`.
    pub fn slider_value(&self, index: usize, x: i32) -> f32 {
        let rect = self.widgets[index].rect;
        ((x - rect.left) as f32 / rect.width().max(1) as f32).clamp(0.0, 1.0)
    }
}

struct Builder {
    scale: f32,
    width: i32,
    y: i32,
    widgets: Vec<Widget>,
}

impl Builder {
    fn new(scale: f32, kind: Kind) -> Self {
        let width = match kind {
            Kind::ControlCenter => size::CONTROL_CENTER_WIDTH,
            _ => size::MENU_WIDTH,
        };
        let mut builder = Self {
            scale,
            width: 0,
            y: 0,
            widgets: Vec::new(),
        };
        builder.width = builder.px(width);
        builder.y = builder.px(size::PADDING) - builder.px(size::ROW_INSET);
        builder
    }

    fn px(&self, logical: f32) -> i32 {
        (logical * self.scale).round() as i32
    }

    fn push(&mut self, rect: Rect, look: Look, action: Option<Action>) {
        self.widgets.push(Widget { rect, look, action });
    }

    fn finish(mut self) -> Sheet {
        self.y += self.px(size::PADDING) - self.px(size::ROW_INSET);
        Sheet {
            width: self.width,
            height: self.y,
            widgets: self.widgets,
        }
    }

    /// The horizontal extent of rows: inset from the panel's edges.
    fn row_span(&self) -> (i32, i32) {
        let inset = self.px(size::ROW_INSET);
        (inset, self.width - inset)
    }

    /// Text and controls inside rows start this far in.
    fn content_span(&self) -> (i32, i32) {
        let inset = self.px(size::PADDING) + self.px(size::ROW_INSET);
        (inset, self.width - inset)
    }

    fn title(&mut self, text: &str) -> Rect {
        let (left, right) = self.content_span();
        let rect = Rect::new(left, self.y, right, self.y + self.px(size::TITLE));
        self.push(rect, Look::Title(text.into()), None);
        self.y = rect.bottom;
        rect
    }

    fn header(&mut self, text: &str) {
        let (left, right) = self.content_span();
        let rect = Rect::new(left, self.y, right, self.y + self.px(size::HEADER));
        self.push(rect, Look::Header(text.into()), None);
        self.y = rect.bottom;
    }

    fn text(&mut self, text: &str) {
        let (left, right) = self.content_span();
        let rect = Rect::new(left, self.y, right, self.y + self.px(size::ROW) * 3 / 4);
        self.push(rect, Look::Text(text.into()), None);
        self.y = rect.bottom;
    }

    fn separator(&mut self) {
        let (left, right) = self.content_span();
        let rect = Rect::new(left, self.y, right, self.y + self.px(size::SEPARATOR));
        self.push(rect, Look::Separator, None);
        self.y = rect.bottom;
    }

    fn row(
        &mut self,
        circle: Option<(char, bool)>,
        text: &str,
        detail: Option<String>,
        trailing: Option<char>,
        action: Option<Action>,
    ) {
        let (left, right) = self.row_span();
        let height = if circle.is_some() {
            self.px(size::ROW) + self.px(4.0)
        } else {
            self.px(size::ROW) * 5 / 6
        };
        let rect = Rect::new(left, self.y, right, self.y + height);
        let look = Look::Row {
            circle,
            text: text.into(),
            detail,
            trailing,
        };
        self.push(rect, look, action);
        self.y = rect.bottom;
    }

    /// A slider; greyed out and inert without an action.
    fn slider(&mut self, value: f32, glyph: char, action: Option<Action>, left: i32, right: i32) {
        let rect = Rect::new(left, self.y, right, self.y + self.px(size::SLIDER));
        let enabled = action.is_some();
        self.push(
            rect,
            Look::Slider {
                value,
                glyph,
                enabled,
            },
            action,
        );
        self.y = rect.bottom;
    }

    fn gap(&mut self, logical: f32) {
        self.y += self.px(logical);
    }

    fn settings(&mut self, label: &str, page: &'static str) {
        self.row(None, label, None, None, Some(Action::Settings(page)));
    }

    fn control_center(&mut self, status: &Status) {
        let pad = self.px(size::PADDING);
        let (left, right) = (pad, self.width - pad);
        let tile_pad = self.px(10.0);
        self.y = pad;

        // Connections: Wi-Fi or Ethernet, and Bluetooth.
        let mut connections = Vec::new();
        match &status.wifi {
            Some(wifi) => {
                let name = wifi
                    .networks
                    .iter()
                    .find(|network| network.connected)
                    .map(|network| network.ssid.clone());
                let detail = match (wifi.on, name) {
                    (false, _) => "Off".to_string(),
                    (true, Some(name)) => name,
                    (true, None) => "Not Connected".to_string(),
                };
                connections.push((
                    glyph::WIFI,
                    wifi.on,
                    true,
                    "Wi-Fi",
                    detail,
                    Some(Action::ToggleWifi),
                    Some(Action::Show(Kind::Network)),
                ));
            }
            None => {
                let connected = status.network == super::status::Network::Ethernet;
                let detail = if connected {
                    "Connected"
                } else {
                    "Not Connected"
                };
                connections.push((
                    glyph::ETHERNET,
                    connected,
                    true,
                    "Ethernet",
                    detail.to_string(),
                    Some(Action::Show(Kind::Network)),
                    Some(Action::Show(Kind::Network)),
                ));
            }
        }
        let bluetooth = match status.bluetooth {
            Some(true) => "On",
            Some(false) => "Off",
            None => "Not Available",
        };
        connections.push((
            glyph::BLUETOOTH,
            status.bluetooth == Some(true),
            status.bluetooth.is_some(),
            "Bluetooth",
            bluetooth.to_string(),
            status.bluetooth.map(|_| Action::ToggleBluetooth),
            Some(Action::Settings("ms-settings:bluetooth")),
        ));

        let row = self.px(size::TILE_ROW);
        let tile = Rect::new(
            left,
            self.y,
            right,
            self.y + tile_pad + row * connections.len() as i32 + tile_pad - self.px(4.0),
        );
        self.push(tile, Look::Tile, None);
        let mut y = tile.top + tile_pad - self.px(2.0);
        let circle = self.px(size::CIRCLE);
        for (glyph, on, enabled, title, detail, circle_action, label_action) in connections {
            let middle = y + row / 2;
            let circle_rect = Rect::new(
                tile.left + tile_pad,
                middle - circle / 2,
                tile.left + tile_pad + circle,
                middle - circle / 2 + circle,
            );
            let label = Rect::new(
                circle_rect.right + self.px(10.0),
                y,
                tile.right - tile_pad,
                y + row,
            );
            self.push(
                label,
                Look::Named {
                    title: title.into(),
                    detail,
                },
                label_action,
            );
            self.push(
                circle_rect,
                Look::Circle { glyph, on, enabled },
                circle_action,
            );
            y += row;
        }
        self.y = tile.bottom + pad;

        // Display, then Sound: a heading and a slider each. A note at the
        // heading's right says why a slider is greyed out.
        let module = |builder: &mut Self,
                      title: &str,
                      note: Option<&str>,
                      value: f32,
                      glyph: char,
                      action: Option<Action>,
                      more: Option<Action>| {
            let top = builder.y;
            let heading = Rect::new(
                left + tile_pad,
                top + builder.px(4.0),
                right - tile_pad,
                top + builder.px(30.0),
            );
            let height = builder.px(30.0) + builder.px(size::SLIDER) + tile_pad;
            let tile = Rect::new(left, top, right, top + height);
            builder.push(tile, Look::Tile, more);
            builder.push(heading, Look::Title(title.into()), None);
            if let Some(note) = note {
                builder.push(heading, Look::Value(note.into()), None);
            }
            builder.y = top + builder.px(30.0);
            builder.slider(value, glyph, action, left + tile_pad, right - tile_pad);
            builder.y = tile.bottom + pad;
        };
        match status.hdr_brightness {
            // In HDR the monitor locks its own brightness; Windows' SDR
            // content brightness takes over.
            Some(hdr) => {
                module(
                    self,
                    "Display",
                    Some("SDR brightness not available"),
                    status.brightness.unwrap_or(0.0),
                    glyph::BRIGHTNESS,
                    None,
                    None,
                );
                module(
                    self,
                    "HDR Brightness",
                    None,
                    hdr,
                    glyph::BRIGHTNESS,
                    Some(Action::HdrBrightness),
                    None,
                );
            }
            None => {
                if let Some(brightness) = status.brightness {
                    module(
                        self,
                        "Display",
                        None,
                        brightness,
                        glyph::BRIGHTNESS,
                        Some(Action::Brightness),
                        None,
                    );
                }
            }
        }
        if let Some(sound) = status.sound {
            let glyph = if sound.muted {
                glyph::SPEAKER_MUTED
            } else {
                glyph::SPEAKER
            };
            let value = if sound.muted { 0.0 } else { sound.level };
            module(
                self,
                "Sound",
                None,
                value,
                glyph,
                Some(Action::Volume),
                Some(Action::Show(Kind::Sound)),
            );
        }
        // `finish` adds the bottom padding back.
        self.y -= pad;
        self.y += self.px(size::ROW_INSET);
    }

    fn sound(&mut self, status: &Status) {
        self.title("Sound");
        if let Some(sound) = status.sound {
            let (left, right) = self.content_span();
            let glyph = if sound.muted {
                glyph::SPEAKER_MUTED
            } else {
                glyph::SPEAKER
            };
            let value = if sound.muted { 0.0 } else { sound.level };
            self.slider(value, glyph, Some(Action::Volume), left, right);
            self.gap(6.0);
        }
        if !status.outputs.is_empty() {
            self.separator();
            self.header("Output");
            for output in &status.outputs {
                self.row(
                    Some((output.glyph(), output.default)),
                    &output.name,
                    None,
                    None,
                    Some(Action::Settings("ms-settings:sound")),
                );
            }
        }
        self.separator();
        self.settings("Sound Settings\u{2026}", "ms-settings:sound");
    }

    fn network(&mut self, status: &Status) {
        let Some(wifi) = &status.wifi else {
            self.title("Network");
            let connected = status.network == super::status::Network::Ethernet;
            self.row(
                Some((glyph::ETHERNET, connected)),
                "Ethernet",
                Some(
                    if connected {
                        "Connected"
                    } else {
                        "Not Connected"
                    }
                    .into(),
                ),
                None,
                Some(Action::Settings("ms-settings:network-ethernet")),
            );
            self.separator();
            self.settings("Network Settings\u{2026}", "ms-settings:network");
            return;
        };

        let title = self.title("Wi-Fi");
        let switch = self.px(size::SWITCH_WIDTH);
        self.push(
            Rect::new(title.right - switch, title.top, title.right, title.bottom),
            Look::Switch(wifi.on),
            Some(Action::ToggleWifi),
        );
        if wifi.on && wifi.location_denied {
            self.text("Turn on location access for apps");
            self.text("to see Wi-Fi networks.");
            self.settings("Location Settings\u{2026}", "ms-settings:privacy-location");
        } else if wifi.on {
            let lock = |secured: bool| secured.then_some(glyph::LOCK);
            let mut known = Vec::new();
            let mut other = Vec::new();
            for (index, network) in wifi.networks.iter().enumerate() {
                if network.connected {
                    self.row(
                        Some((glyph::WIFI, true)),
                        &network.ssid,
                        None,
                        lock(network.secured),
                        Some(Action::Settings("ms-settings:network-wifi")),
                    );
                } else if network.profile.is_some() {
                    known.push(index);
                } else {
                    other.push(index);
                }
            }
            for (heading, list, new) in [
                ("Known Networks", known, false),
                ("Other Networks", other, true),
            ] {
                if list.is_empty() {
                    continue;
                }
                self.header(heading);
                for index in list {
                    let network = &wifi.networks[index];
                    let action = if new {
                        Action::JoinNew
                    } else {
                        Action::Join(index)
                    };
                    self.row(
                        Some((glyph::WIFI, false)),
                        &network.ssid,
                        None,
                        lock(network.secured),
                        Some(action),
                    );
                }
            }
        }
        self.separator();
        self.settings("Wi-Fi Settings\u{2026}", "ms-settings:network-wifi");
    }

    fn battery(&mut self, status: &Status) {
        let title = self.title("Battery");
        if let Some(battery) = status.battery {
            self.push(title, Look::Value(format!("{}%", battery.percent)), None);
            self.text(if battery.plugged_in {
                "Power Source: Power Adapter"
            } else {
                "Power Source: Battery"
            });
        }
        self.separator();
        self.settings("Battery Settings\u{2026}", "ms-settings:batterysaver");
    }

    fn clock(&mut self, today: &Today) {
        let (left, right) = self.content_span();
        let heading = Rect::new(left, self.y, right, self.y + self.px(size::TITLE));
        self.push(heading, Look::Month(today.month_name.to_uppercase()), None);
        self.y = heading.bottom;

        let cell = self.px(size::DAY);
        let grid_left = (self.width - cell * 7) / 2;
        for (column, letter) in today.headings().into_iter().enumerate() {
            let x = grid_left + cell * column as i32;
            let rect = Rect::new(x, self.y, x + cell, self.y + self.px(22.0));
            self.push(rect, Look::Weekday(letter.into()), None);
        }
        self.y += self.px(22.0);
        let mut rows = 0;
        for (day, column, row) in today.grid() {
            let x = grid_left + cell * column as i32;
            let y = self.y + cell * row as i32;
            let rect = Rect::new(x, y, x + cell, y + cell);
            self.push(
                rect,
                Look::Day {
                    number: day,
                    today: day == today.day,
                },
                None,
            );
            rows = rows.max(row + 1);
        }
        self.y += cell * rows as i32 + self.px(4.0);
        self.separator();
        self.row(
            None,
            "Notification Center",
            None,
            None,
            Some(Action::Notifications),
        );
        self.settings("Date & Time Settings\u{2026}", "ms-settings:dateandtime");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menubar::status::{Network, Output, Sound, Wifi, WifiNetwork};

    fn today() -> Today {
        Today {
            year: 2026,
            month: 11,
            day: 22,
            month_name: "November".into(),
            weekday_letters: ["S", "M", "T", "W", "T", "F", "S"].map(String::from),
            first_weekday: 0,
        }
    }

    fn desktop() -> Status {
        Status {
            network: Network::Ethernet,
            sound: Some(Sound {
                level: 0.5,
                muted: false,
            }),
            outputs: vec![
                Output {
                    name: "Speakers".into(),
                    default: true,
                },
                Output {
                    name: "Headphones".into(),
                    default: false,
                },
            ],
            brightness: Some(0.5),
            ..Status::default()
        }
    }

    fn actions(sheet: &Sheet) -> Vec<Action> {
        sheet.widgets.iter().filter_map(|w| w.action).collect()
    }

    #[test]
    fn widgets_stay_inside_the_panel() {
        let mut laptop = desktop();
        laptop.wifi = Some(Wifi {
            on: true,
            networks: vec![WifiNetwork {
                ssid: "Home".into(),
                signal: 80,
                secured: true,
                profile: Some("Home".into()),
                connected: true,
            }],
            location_denied: false,
        });
        let mut hdr = desktop();
        hdr.hdr_brightness = Some(0.5);
        for status in [desktop(), laptop, hdr] {
            for kind in [
                Kind::ControlCenter,
                Kind::Network,
                Kind::Sound,
                Kind::Battery,
                Kind::Clock,
            ] {
                for scale in [1.0, 1.25, 2.0] {
                    let sheet = Sheet::build(kind, &status, &today(), scale);
                    assert!(sheet.height > 0);
                    for widget in &sheet.widgets {
                        let r = widget.rect;
                        assert!(
                            r.left >= 0
                                && r.top >= 0
                                && r.right <= sheet.width
                                && r.bottom <= sheet.height,
                            "{kind:?} at {scale}: {widget:?} outside {}x{}",
                            sheet.width,
                            sheet.height
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn control_center_on_a_desktop_has_ethernet_and_both_sliders() {
        let sheet = Sheet::build(Kind::ControlCenter, &desktop(), &today(), 1.0);
        let actions = actions(&sheet);
        assert!(actions.contains(&Action::Brightness));
        assert!(actions.contains(&Action::Volume));
        assert!(actions.contains(&Action::Show(Kind::Sound)));
        // No Bluetooth radio: nothing to toggle.
        assert!(!actions.contains(&Action::ToggleBluetooth));
        assert!(
            sheet
                .widgets
                .iter()
                .any(|w| matches!(&w.look, Look::Named { title, .. } if title == "Ethernet"))
        );
    }

    fn sliders(sheet: &Sheet) -> Vec<(Option<Action>, bool)> {
        sheet
            .widgets
            .iter()
            .filter_map(|w| match w.look {
                Look::Slider { enabled, .. } => Some((w.action, enabled)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn in_hdr_the_display_slider_greys_out_and_hdr_brightness_appears_below() {
        let mut hdr = desktop();
        hdr.hdr_brightness = Some(0.25);
        let sheet = Sheet::build(Kind::ControlCenter, &hdr, &today(), 1.0);
        assert_eq!(
            sliders(&sheet),
            [
                (None, false),
                (Some(Action::HdrBrightness), true),
                (Some(Action::Volume), true)
            ]
        );
        let texts: Vec<_> = sheet
            .widgets
            .iter()
            .filter_map(|w| match &w.look {
                Look::Title(text) | Look::Value(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(texts.starts_with(&["Display", "SDR brightness not available", "HDR Brightness"]));
        // Even a display without DDC/CI keeps its greyed-out slider in HDR.
        hdr.brightness = None;
        let sheet = Sheet::build(Kind::ControlCenter, &hdr, &today(), 1.0);
        assert_eq!(sliders(&sheet)[0], (None, false));
    }

    #[test]
    fn in_sdr_there_is_no_hdr_brightness() {
        let sheet = Sheet::build(Kind::ControlCenter, &desktop(), &today(), 1.0);
        assert_eq!(
            sliders(&sheet),
            [
                (Some(Action::Brightness), true),
                (Some(Action::Volume), true)
            ]
        );
    }

    #[test]
    fn the_slider_wins_over_its_tile_and_maps_position_to_value() {
        let sheet = Sheet::build(Kind::ControlCenter, &desktop(), &today(), 1.0);
        let slider = sheet
            .widgets
            .iter()
            .position(|w| w.action == Some(Action::Volume))
            .unwrap();
        let rect = sheet.widgets[slider].rect;
        let middle = Point::new((rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2);
        assert_eq!(sheet.hit(middle), Some(slider));
        assert!((sheet.slider_value(slider, middle.x) - 0.5).abs() < 0.02);
        assert_eq!(sheet.slider_value(slider, rect.left - 50), 0.0);
        assert_eq!(sheet.slider_value(slider, rect.right + 50), 1.0);
    }

    #[test]
    fn sound_lists_outputs_with_the_default_on() {
        let sheet = Sheet::build(Kind::Sound, &desktop(), &today(), 1.0);
        let rows: Vec<_> = sheet
            .widgets
            .iter()
            .filter_map(|w| match &w.look {
                Look::Row {
                    circle: Some((_, on)),
                    text,
                    ..
                } => Some((text.as_str(), *on)),
                _ => None,
            })
            .collect();
        assert_eq!(rows, [("Speakers", true), ("Headphones", false)]);
    }

    #[test]
    fn wifi_splits_known_and_other_networks() {
        let network = |ssid: &str, profile: bool, connected| WifiNetwork {
            ssid: ssid.into(),
            signal: 50,
            secured: true,
            profile: profile.then(|| ssid.to_string()),
            connected,
        };
        let mut status = desktop();
        status.wifi = Some(Wifi {
            on: true,
            networks: vec![
                network("Home", true, true),
                network("Office", true, false),
                network("Cafe", false, false),
            ],
            location_denied: false,
        });
        let actions = actions(&Sheet::build(Kind::Network, &status, &today(), 1.0));
        assert!(actions.contains(&Action::ToggleWifi));
        assert!(actions.contains(&Action::Join(1)));
        assert!(actions.contains(&Action::JoinNew));
        assert!(!actions.contains(&Action::Join(0)));
    }

    #[test]
    fn the_calendar_marks_today() {
        let sheet = Sheet::build(Kind::Clock, &desktop(), &today(), 1.0);
        let days: Vec<_> = sheet
            .widgets
            .iter()
            .filter_map(|w| match w.look {
                Look::Day { number, today } => Some((number, today)),
                _ => None,
            })
            .collect();
        assert_eq!(days.len(), 30);
        assert_eq!(days.iter().filter(|(_, today)| *today).count(), 1);
        assert!(days.contains(&(22, true)));
    }
}
