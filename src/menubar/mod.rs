//! The menu bar along the top of the screen, as on macOS: the system menu
//! and the frontmost app's name on the left, status items and the clock on
//! the right. Everything the taskbar showed that the dock does not.
//!
//! This file is the controller: it owns the window, keeps the readings,
//! decides when the bar is on screen, and paints. The status items open
//! their panels here; clicks on the menus at the left are handed back to
//! the owner as an [`Item`] and where its menu should hang.

pub mod calendar;
pub mod layout;
pub mod panel;
pub mod power;
pub mod settings;
pub mod sheet;
pub mod status;

use std::time::{Duration, Instant};

use panel::{Effect, Panel};
use sheet::Kind;

pub use layout::Item;
use layout::{Contents, Layout};
use settings::{Visibility, Watched};
use status::Status;

use crate::dock::autohide::{AutoHide, Pointer, Timing};
use crate::geometry::{Point, Rect};
use crate::platform::menubar::{Input, MenuBarWindow};
use crate::platform::monitor::Monitor;
use crate::platform::status as readings;
use crate::platform::system::{self, Service};
use crate::platform::text::Font;
use crate::platform::window::{Notifier, Window};
use crate::platform::{keyboard, shell};
use crate::render::{Bitmap, Color};

/// Timer id for slide animation ticks; the owner forwards it to
/// [`MenuBar::on_tick`].
pub const ANIMATION_TIMER: usize = 300;
const ANIMATION_INTERVAL: Duration = Duration::from_millis(8);
/// Stand-in push for devices that report absolute positions.
const ABSOLUTE_DEVICE_PUSH: i32 = 4;
/// The app name is cut short beyond this, in logical pixels.
const MAX_APP_NAME: f32 = 320.0;
const SYSTEM_ICON: f32 = 14.0;
const CONTROL_CENTER_ICON: f32 = 16.0;

// Near-black, like the dock: on an OLED panel a dark strip costs almost
// nothing, and the screen behind still shows through a little.
const BACKDROP: Color = Color::rgba(14, 14, 16, 220);
const TEXT: Color = Color::rgba(255, 255, 255, 235);
const DIM: Color = Color::rgba(255, 255, 255, 80);
const HIGHLIGHT: Color = Color::rgba(255, 255, 255, 46);

/// A click on an item: which one, and the screen point its menu or panel
/// should hang from (the item's bottom-left corner).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Click {
    pub item: Item,
    pub anchor: Point,
}

struct Fonts {
    text: Font,
    bold: Font,
    icons: Font,
    scale: f32,
}

impl Fonts {
    fn new(scale: f32) -> Option<Self> {
        let px = |logical: f32| (logical * scale).round() as i32;
        Some(Self {
            text: Font::regular(px(layout::FONT))?,
            bold: Font::new(px(layout::FONT), 700)?,
            icons: Font::icons(px(layout::ICON_FONT))?,
            scale,
        })
    }
}

/// What the bar shows; the same data drives layout and painting.
struct Shown {
    app_name: String,
    clock: String,
    status: Status,
}

pub struct MenuBar {
    window: Option<MenuBarWindow>,
    host: Window,
    monitor: Monitor,
    settings: Watched,
    autohide: AutoHide,
    /// Windows says a full-screen app has the screen.
    fullscreen: bool,
    system: Option<Service>,
    panel: Panel,
    shown: Shown,
    fonts: Option<Fonts>,
    layout: Layout,
    /// The item whose menu is open, drawn highlighted.
    open: Option<Item>,
    dirty: bool,
    on_screen: bool,
    ticking: bool,
    last_origin: Option<Point>,
}

impl MenuBar {
    /// `host` runs the animation timer; `notifier` wakes it when new
    /// readings arrive.
    pub fn new(host: Window, notifier: Notifier, monitor: Monitor) -> Self {
        let window = MenuBarWindow::create()
            .inspect_err(|error| log::error!("no menu bar: {error}"))
            .ok();
        let system = window.is_some().then(|| Service::start(notifier));
        let mut bar = Self {
            window,
            host,
            monitor,
            settings: Watched::load(),
            autohide: AutoHide::new(Timing::default()),
            fullscreen: false,
            system,
            panel: Panel::new(),
            shown: Shown {
                app_name: String::new(),
                clock: readings::clock(),
                status: Status::default(),
            },
            fonts: Fonts::new(monitor.scale),
            layout: Layout::default(),
            open: None,
            dirty: true,
            on_screen: false,
            ticking: false,
            last_origin: None,
        };
        log::info!(
            "menu bar: {}",
            if bar.window.is_some() {
                bar.settings.visibility().name()
            } else {
                "unavailable"
            }
        );
        bar.apply_visibility();
        bar.relayout();
        bar
    }

    /// For anchoring dialogs, such as the one before shutting down.
    pub fn dialog_owner(&self) -> Window {
        self.window
            .as_ref()
            .map_or(self.host, MenuBarWindow::handle)
    }

    pub fn set_monitor(&mut self, monitor: Monitor) {
        if monitor == self.monitor {
            return;
        }
        self.monitor = monitor;
        if self
            .fonts
            .as_ref()
            .is_none_or(|fonts| fonts.scale != monitor.scale)
        {
            self.fonts = Fonts::new(monitor.scale);
        }
        self.apply_visibility();
        self.relayout();
    }

    /// The frontmost app's name, shown in bold after the system menu.
    pub fn set_app_name(&mut self, name: &str) {
        if self.shown.app_name != name {
            self.shown.app_name = name.to_string();
            self.relayout();
        }
    }

    /// Highlights an item while its menu is open, as macOS does.
    pub fn set_open(&mut self, item: Option<Item>) {
        if self.open != item {
            self.open = item;
            self.dirty = true;
            self.sync(Instant::now());
        }
    }

    /// Once a second: the clock, and the setting in case it was changed.
    pub fn tick(&mut self) {
        if self.settings.reload() {
            log::info!("menu bar: now {}", self.settings.visibility().name());
            self.apply_visibility();
        }
        let clock = readings::clock();
        if clock != self.shown.clock {
            self.shown.clock = clock;
            self.relayout();
        }
    }

    /// New network, sound or battery readings may be waiting.
    pub fn on_background(&mut self) {
        let Some(latest) = self.system.as_ref().and_then(Service::latest) else {
            return;
        };
        if latest != self.shown.status {
            self.panel.update(&latest);
            self.shown.status = latest;
            self.relayout();
        }
    }

    /// Closes any open panel, as clicking elsewhere does on macOS.
    pub fn close_panel(&mut self) {
        if self.panel.close() {
            self.set_open(None);
        }
    }

    pub fn on_panel_input(&mut self, input: crate::platform::panel::Input) {
        for effect in self.panel.on_input(input) {
            match effect {
                Effect::Command(command) => {
                    if let Some(system) = &self.system {
                        system.send(command);
                    }
                }
                Effect::Open(location) => {
                    shell::open_location(location);
                }
                Effect::Notifications => keyboard::send_shortcut(&[0x5B, 0x4E]),
                Effect::Closed => self.set_open(None),
            }
        }
        // A panel can switch to another (Control Center to Sound).
        let item = self.panel.kind().map(item_for);
        if item.is_some() && item != self.open {
            self.set_open(item);
        }
    }

    /// Opens a status item's panel, or closes it if it is already open.
    fn toggle_panel(&mut self, item: Item, rect: Rect) {
        let Some(kind) = kind_for(item) else {
            return;
        };
        if self.panel.kind() == Some(kind) {
            self.close_panel();
            return;
        }
        let origin = self.last_origin.unwrap_or_default();
        let on_screen = Rect::new(
            origin.x + rect.left,
            origin.y + rect.top,
            origin.x + rect.right,
            origin.y + rect.bottom,
        );
        self.set_open(Some(item));
        self.panel.open(
            kind,
            on_screen,
            self.monitor.bounds,
            self.monitor.scale,
            &self.shown.status,
            readings::today(),
        );
    }

    /// Feeds one mouse movement, for auto-hide.
    pub fn on_pointer(
        &mut self,
        now: Instant,
        position: Point,
        dy: i32,
        relative: bool,
        fullscreen: impl FnOnce() -> bool,
    ) {
        if self.settings.visibility() != Visibility::AutoHide || self.window.is_none() {
            return;
        }
        let screen = self.monitor.bounds;
        let at_edge =
            position.y <= screen.top && position.x >= screen.left && position.x < screen.right;
        let over_bar = position.y < screen.top + self.layout.height
            && position.x >= screen.left
            && position.x < screen.right;
        let pointer = Pointer {
            at_edge,
            over_dock: (over_bar || self.panel.kind().is_some()) && self.autohide.is_active(),
            // Upward travel pushes into the top edge.
            push: if relative { -dy } else { ABSOLUTE_DEVICE_PUSH },
            fullscreen: at_edge && !self.autohide.is_active() && fullscreen(),
        };
        self.autohide.on_pointer(now, pointer);
        self.sync(now);
    }

    pub fn on_tick(&mut self, now: Instant) {
        self.autohide
            .set_pinned(now, crate::platform::tray::is_active());
        self.autohide.on_tick(now);
        self.sync(now);
    }

    pub fn on_input(&mut self, input: Input) -> Option<Click> {
        match input {
            Input::Press(point) => {
                let (item, rect) = self.layout.item_at(point)?;
                if kind_for(item).is_some() {
                    self.toggle_panel(item, rect);
                    return None;
                }
                self.close_panel();
                if item == Item::Tray {
                    self.autohide.set_pinned(Instant::now(), true);
                }
                let origin = self.last_origin.unwrap_or_default();
                Some(Click {
                    item,
                    anchor: Point::new(origin.x + rect.left, origin.y + rect.bottom),
                })
            }
            Input::Fullscreen(fullscreen) => {
                log::info!("menu bar: full-screen app {fullscreen}");
                self.fullscreen = fullscreen;
                self.sync(Instant::now());
                None
            }
            Input::AppBarsChanged => {
                self.apply_visibility();
                None
            }
        }
    }

    /// Reserves or releases the top strip to match the setting.
    fn apply_visibility(&mut self) {
        let height = (layout::HEIGHT * self.monitor.scale).round() as i32;
        let screen = self.monitor.bounds;
        let Some(window) = self.window.as_mut() else {
            return;
        };
        match self.settings.visibility() {
            Visibility::AlwaysShown => {
                let strip = Rect::new(screen.left, screen.top, screen.right, screen.top + height);
                let granted = window.reserve(strip);
                if granted != strip {
                    log::info!("menu bar: space reserved at {granted:?}, not {strip:?}");
                }
            }
            Visibility::AutoHide => window.release(),
        }
        self.dirty = true;
        self.sync(Instant::now());
    }

    fn relayout(&mut self) {
        let Some(fonts) = &self.fonts else {
            return;
        };
        self.layout = Layout::compute(
            self.monitor.bounds.width(),
            self.monitor.scale,
            &contents(fonts, &self.shown),
        );
        self.dirty = true;
        self.sync(Instant::now());
    }

    fn visibility(&self, now: Instant) -> f32 {
        match self.settings.visibility() {
            Visibility::AlwaysShown if self.fullscreen => 0.0,
            Visibility::AlwaysShown => 1.0,
            Visibility::AutoHide => self.autohide.visibility(now),
        }
    }

    fn sync(&mut self, now: Instant) {
        let visibility = self.visibility(now);
        let Some(window) = &self.window else {
            return;
        };
        if visibility <= 0.0 {
            if self.on_screen {
                window.hide();
                self.on_screen = false;
                self.last_origin = None;
            }
        } else {
            let screen = self.monitor.bounds;
            let hidden_by = (self.layout.height as f32 * (1.0 - visibility)).round() as i32;
            let origin = Point::new(screen.left, screen.top - hidden_by);
            if self.dirty || !self.on_screen {
                if let Some(fonts) = &self.fonts {
                    window.present(&paint(fonts, &self.layout, &self.shown, self.open), origin);
                    self.dirty = false;
                }
                window.show();
                self.on_screen = true;
            } else if self.last_origin != Some(origin) {
                window.move_to(origin);
            }
            self.last_origin = Some(origin);
        }

        let wants_ticks =
            self.settings.visibility() == Visibility::AutoHide && self.autohide.is_active();
        if wants_ticks != self.ticking {
            if wants_ticks {
                self.host.start_timer(ANIMATION_TIMER, ANIMATION_INTERVAL);
            } else {
                self.host.stop_timer(ANIMATION_TIMER);
            }
            self.ticking = wants_ticks;
        }
    }
}

/// The panel a status item opens; the menus at the left have none.
fn kind_for(item: Item) -> Option<Kind> {
    match item {
        Item::System | Item::App | Item::Tray => None,
        Item::Network => Some(Kind::Network),
        Item::Sound => Some(Kind::Sound),
        Item::Battery => Some(Kind::Battery),
        Item::ControlCenter => Some(Kind::ControlCenter),
        Item::Clock => Some(Kind::Clock),
    }
}

fn item_for(kind: Kind) -> Item {
    match kind {
        Kind::Network => Item::Network,
        Kind::Sound => Item::Sound,
        Kind::Battery => Item::Battery,
        Kind::ControlCenter => Item::ControlCenter,
        Kind::Clock => Item::Clock,
    }
}

const TRAY_CHEVRON: char = '\u{e70d}';

fn contents(fonts: &Fonts, shown: &Shown) -> Contents {
    let px = |logical: f32| (logical * fonts.scale).round() as i32;
    let icon = |glyph: char| fonts.icons.measure(&glyph.to_string());
    let mut left = vec![(Item::System, px(SYSTEM_ICON))];
    if !shown.app_name.is_empty() {
        let width = fonts.bold.measure(&shown.app_name).min(px(MAX_APP_NAME));
        left.push((Item::App, width));
    }
    let mut right = vec![
        (Item::Tray, icon(TRAY_CHEVRON)),
        (Item::Network, icon(shown.status.network.glyph())),
    ];
    if let Some(sound) = shown.status.sound {
        right.push((Item::Sound, icon(sound.glyph())));
    }
    if let Some(battery) = shown.status.battery {
        right.push((Item::Battery, icon(battery.glyph())));
    }
    right.push((Item::ControlCenter, px(CONTROL_CENTER_ICON)));
    right.push((Item::Clock, fonts.text.measure(&shown.clock)));
    Contents { left, right }
}

fn paint(fonts: &Fonts, layout: &Layout, shown: &Shown, open: Option<Item>) -> Bitmap {
    let (width, height) = (layout.width.max(1), layout.height.max(1));
    let mut canvas = Bitmap::new(width as u32, height as u32);
    canvas.fill_rounded_rect(0.0, 0.0, width as f32, height as f32, 0.0, BACKDROP);
    let full = Rect::new(0, 0, width, height);
    let scale = fonts.scale;
    let padding = (8.0 * scale).round() as i32;

    for &(item, rect) in &layout.items {
        if open == Some(item) {
            let (x, y, w, h) = layout.highlight(rect, scale);
            canvas.fill_rounded_rect(x, y, w, h, layout::HIGHLIGHT_RADIUS * scale, HIGHLIGHT);
        }
        let x = rect.left + padding;
        let content = rect.width() - 2 * padding;
        let text_at = |canvas: &mut Bitmap, font: &Font, text: &str, color: Color| {
            let mask = font.render(text, content);
            let y = (height - font.line_height()) / 2;
            canvas.draw_mask(&mask, x, y, color, full);
        };
        match item {
            Item::System => paint_system(&mut canvas, x, content, height),
            Item::App => text_at(&mut canvas, &fonts.bold, &shown.app_name, TEXT),
            Item::Tray => text_at(&mut canvas, &fonts.icons, &TRAY_CHEVRON.to_string(), TEXT),
            Item::Network => {
                let color = match shown.status.network {
                    status::Network::Offline => DIM,
                    _ => TEXT,
                };
                text_at(
                    &mut canvas,
                    &fonts.icons,
                    &shown.status.network.glyph().to_string(),
                    color,
                );
            }
            Item::Sound => {
                if let Some(sound) = shown.status.sound {
                    text_at(&mut canvas, &fonts.icons, &sound.glyph().to_string(), TEXT);
                }
            }
            Item::Battery => {
                if let Some(battery) = shown.status.battery {
                    text_at(
                        &mut canvas,
                        &fonts.icons,
                        &battery.glyph().to_string(),
                        TEXT,
                    );
                }
            }
            Item::ControlCenter => paint_control_center(&mut canvas, x, content, height, scale),
            Item::Clock => text_at(&mut canvas, &fonts.text, &shown.clock, TEXT),
        }
    }
    canvas
}

/// The system menu's mark: the same three-by-three grid of dots as the
/// dock's Apps button, small.
fn paint_system(canvas: &mut Bitmap, x: i32, size: i32, height: i32) {
    let side = size as f32;
    let pitch = side * 0.36;
    let radius = side * 0.12;
    let centre = (x as f32 + side / 2.0, height as f32 / 2.0);
    for row in -1..=1 {
        for column in -1..=1 {
            canvas.fill_circle(
                centre.0 + column as f32 * pitch,
                centre.1 + row as f32 * pitch,
                radius,
                TEXT,
            );
        }
    }
}

/// Control Center's mark, as on macOS: two switches, one on, one off.
fn paint_control_center(canvas: &mut Bitmap, x: i32, size: i32, height: i32, scale: f32) {
    let width = size as f32;
    let track = 5.0 * scale;
    let knob = 2.0 * scale;
    let gap = 3.0 * scale;
    let middle = height as f32 / 2.0;
    let (left, right) = (x as f32 + track / 2.0, x as f32 + width - track / 2.0);
    for (row, on) in [(-1.0, true), (1.0, false)] {
        let y = middle + row * (track + gap) / 2.0;
        canvas.fill_capsule((left, y), (right, y), track, Color::rgba(255, 255, 255, 90));
        let knob_x = if on { right } else { left };
        canvas.fill_circle(knob_x, y, knob, TEXT);
    }
}

/// The bar as it would look now, over what is on screen behind it, for
/// `andril preview-menubar`.
/// A panel as it would look now, for `andril preview-panel`.
pub fn preview_panel(kind: Kind) -> Option<Bitmap> {
    let monitor = crate::platform::monitor::primary();
    let status = system::read_once();
    log::info!("preview status: {status:?}");
    Panel::preview(
        kind,
        &status,
        readings::today(),
        monitor.bounds,
        monitor.scale,
    )
}

pub fn preview(app_name: &str, open: Option<Item>) -> Option<Bitmap> {
    let monitor = crate::platform::monitor::primary();
    let fonts = Fonts::new(monitor.scale)?;
    let shown = Shown {
        app_name: app_name.to_string(),
        clock: readings::clock(),
        status: system::read_once(),
    };
    log::info!("preview status: {:?}", shown.status);
    let layout = Layout::compute(
        monitor.bounds.width(),
        monitor.scale,
        &contents(&fonts, &shown),
    );
    let bar = paint(&fonts, &layout, &shown, open);
    let screen = monitor.bounds;
    let area = Rect::new(
        screen.left,
        screen.top,
        screen.right,
        screen.top + layout.height,
    );
    let mut frame = crate::platform::drawer::capture(area)
        .unwrap_or_else(|| Bitmap::new(bar.width(), bar.height()));
    frame.draw(&bar, 0, 0);
    Some(frame)
}
