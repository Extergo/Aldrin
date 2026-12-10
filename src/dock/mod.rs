//! The dock: the launcher and app icons, sliding up from the bottom edge.
//!
//! This file is the controller. It owns the window and glues together the
//! two pure pieces, [`layout`] (where things go) and [`autohide`] (when the
//! dock is on screen), plus painting. What the dock *contains* is decided
//! elsewhere and handed in as [`shelf::Item`]s.

pub mod autohide;
mod layout;
pub mod peek;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use autohide::{AutoHide, Pointer, Timing};
use layout::{Layout, Metrics};

use crate::apps::AppIdentity;
use crate::geometry::{Point, Rect};
use crate::platform::icon;
use crate::platform::monitor::Monitor;
use crate::platform::window::Window;
use crate::render::{Bitmap, Color};
use crate::shelf::Item;

/// Timer id for animation ticks; the owner forwards it to [`Dock::on_tick`].
pub const ANIMATION_TIMER: usize = 1;
const ANIMATION_INTERVAL: Duration = Duration::from_millis(8);

/// Stand-in push for devices that report absolute positions and so cannot
/// express pressure against an edge.
const ABSOLUTE_DEVICE_PUSH: i32 = 4;

// Near-black and mostly opaque: on an OLED panel a dark dock costs almost
// nothing while it is up, and nothing at all once it has slid away.
const BACKDROP: Color = Color::rgba(22, 22, 24, 214);
const INDICATOR: Color = Color::rgba(255, 255, 255, 200);
const PLACEHOLDER: Color = Color::rgba(255, 255, 255, 40);
const LAUNCHER_TILE: Color = Color::rgba(255, 255, 255, 26);
const LAUNCHER_GLYPH: Color = Color::rgba(255, 255, 255, 230);

/// An [`Item`] with everything needed to draw it.
enum Tile {
    Launcher,
    App {
        icon: Option<Bitmap>,
        running: bool,
        /// Open windows; two or more show as a stack.
        windows: usize,
    },
}

pub struct Dock {
    window: Window,
    monitor: Monitor,
    metrics: Metrics,
    layout: Layout,
    autohide: AutoHide,
    /// While the dock is up from the keyboard: a click elsewhere sends it
    /// away.
    press_watch: Option<crate::platform::press::PressWatch>,
    items: Vec<Item>,
    tiles: Vec<Tile>,
    /// Icons by app key and pixel size, so each is loaded once.
    icons: HashMap<(String, u32), Option<Bitmap>>,

    /// The window's contents are out of date.
    dirty: bool,
    on_screen: bool,
    ticking: bool,
    last_origin: Option<Point>,
}

impl Dock {
    pub fn new(window: Window, monitor: Monitor) -> Self {
        let mut dock = Self {
            window,
            monitor,
            metrics: Metrics::for_scale(monitor.scale),
            layout: Layout::default(),
            autohide: AutoHide::new(Timing::default()),
            press_watch: None,
            items: Vec::new(),
            tiles: Vec::new(),
            icons: HashMap::new(),
            dirty: true,
            on_screen: false,
            ticking: false,
            last_origin: None,
        };
        dock.rebuild();
        dock
    }

    /// Replaces the dock's contents.
    pub fn set_items(&mut self, items: &[Item]) {
        self.items = items.to_vec();
        self.rebuild();
    }

    /// Adopts new display geometry.
    pub fn set_monitor(&mut self, monitor: Monitor) {
        if monitor == self.monitor {
            return;
        }
        self.monitor = monitor;
        self.metrics = Metrics::for_scale(monitor.scale);
        // Icons were loaded for the old scale.
        self.icons.clear();
        self.rebuild();
    }

    /// Puts the dock back above other topmost windows, such as the app
    /// drawer opening beneath it, if it is on screen.
    pub fn raise(&self) {
        if self.on_screen {
            self.window.show();
        }
    }

    pub fn monitor(&self) -> Monitor {
        self.monitor
    }

    /// Feeds one mouse movement. `fullscreen` is only consulted when the
    /// pointer is on the dock's edge, so it may be expensive.
    pub fn on_pointer(
        &mut self,
        now: Instant,
        position: Point,
        dy: i32,
        relative: bool,
        fullscreen: impl FnOnce() -> bool,
    ) {
        let screen = self.monitor.bounds;
        let at_edge = position.y >= screen.bottom - 1
            && position.x >= screen.left
            && position.x < screen.right;
        let pointer = Pointer {
            at_edge,
            over_dock: self.layout.hold_zone().contains(position),
            push: if relative { dy } else { ABSOLUTE_DEVICE_PUSH },
            fullscreen: at_edge && !self.autohide.is_active() && fullscreen(),
        };
        self.autohide.on_pointer(now, pointer);
        self.sync(now);
    }

    /// The Windows key: brings the dock up, or sends it away if it is up.
    pub fn toggle_summoned(&mut self, now: Instant) {
        if self.autohide.is_showing() {
            self.autohide.dismiss(now);
        } else {
            self.autohide.summon(now);
        }
        self.sync(now);
    }

    /// Sends the dock away, as a click elsewhere does after the Windows key.
    pub fn dismiss(&mut self, now: Instant) {
        if self.autohide.is_summoned() {
            self.autohide.dismiss(now);
            self.sync(now);
        }
    }

    pub fn on_tick(&mut self, now: Instant) {
        self.autohide.on_tick(now);
        self.sync(now);
    }

    /// Which item a dock-relative point is on, as an index into the list
    /// given to [`set_items`](Self::set_items).
    pub fn item_at(&self, point: Point) -> Option<usize> {
        self.layout.slot_at(point)
    }

    /// Which item a point on screen is on, while the dock is fully up.
    pub fn item_at_screen(&self, point: Point) -> Option<usize> {
        if !self.on_screen || self.autohide.visibility(Instant::now()) < 1.0 {
            return None;
        }
        let origin = self.layout.origin_at(1.0);
        self.layout
            .slot_at(Point::new(point.x - origin.x, point.y - origin.y))
    }

    /// An item's icon on screen with the dock fully up, and the dock's top
    /// edge: where to anchor something that opens above the icon.
    pub fn icon_on_screen(&self, index: usize) -> Option<(Rect, i32)> {
        let origin = self.layout.origin_at(1.0);
        let slot = self.layout.slots.get(index)?;
        Some((
            Rect::new(
                slot.left + origin.x,
                slot.top + origin.y,
                slot.right + origin.x,
                slot.bottom + origin.y,
            ),
            origin.y,
        ))
    }

    /// Keeps the dock up while something attached to it is open.
    pub fn set_pinned(&mut self, now: Instant, pinned: bool) {
        self.autohide.set_pinned(now, pinned);
        self.sync(now);
    }

    /// Recomputes tiles and layout from the current items and metrics.
    fn rebuild(&mut self) {
        let full = self.metrics.icon as u32;
        let items = std::mem::take(&mut self.items);
        self.tiles = items
            .iter()
            .map(|item| match item {
                Item::Launcher => Tile::Launcher,
                Item::App {
                    identity,
                    running,
                    windows,
                    ..
                } => Tile::App {
                    icon: self.icon(identity, full),
                    running: *running,
                    windows: *windows,
                },
            })
            .collect();
        self.items = items;

        self.layout = Layout::compute(self.tiles.len(), &self.metrics, self.monitor.bounds);
        self.dirty = true;
        self.sync(Instant::now());
    }

    fn icon(&mut self, identity: &AppIdentity, size: u32) -> Option<Bitmap> {
        self.icons
            .entry((identity.key.clone(), size))
            .or_insert_with(|| {
                let loaded = identity
                    .icon_sources
                    .iter()
                    .find_map(|source| Some((source, icon::load(source, size)?)));
                match loaded {
                    Some((source, icon)) => {
                        log::info!("icon for {} ({size}px) from {source}", identity.key);
                        Some(icon)
                    }
                    None => {
                        log::warn!(
                            "no icon for {} from {:?}",
                            identity.key,
                            identity.icon_sources
                        );
                        None
                    }
                }
            })
            .clone()
    }

    /// Makes the window match the current state: position, contents,
    /// visibility, and whether the animation timer runs.
    fn sync(&mut self, now: Instant) {
        let visibility = self.autohide.visibility(now);

        if visibility <= 0.0 {
            if self.on_screen {
                self.window.hide();
                self.on_screen = false;
                self.last_origin = None;
            }
        } else {
            let origin = self.layout.origin_at(visibility);
            if self.dirty || !self.on_screen {
                match self.window.present(&self.paint(), origin) {
                    Ok(()) => self.dirty = false,
                    Err(error) => log::error!("could not draw the dock: {error}"),
                }
                self.window.show();
                self.on_screen = true;
            } else if self.last_origin != Some(origin) {
                self.window.move_to(origin);
            }
            self.last_origin = Some(origin);
        }

        // Watch for clicks elsewhere only while summoned: once the pointer
        // has been over the dock, leaving it is what hides it.
        let summoned = self.autohide.is_summoned();
        if summoned != self.press_watch.is_some() {
            self.press_watch = summoned
                .then(|| self.window.watch_outside_presses())
                .flatten();
        }

        let wants_ticks = self.autohide.is_active();
        if wants_ticks != self.ticking {
            if wants_ticks {
                self.window.start_timer(ANIMATION_TIMER, ANIMATION_INTERVAL);
            } else {
                self.window.stop_timer(ANIMATION_TIMER);
            }
            self.ticking = wants_ticks;
        }
    }

    fn paint(&self) -> Bitmap {
        let m = &self.metrics;
        let size = self.layout.size;
        let mut canvas = Bitmap::new(size.width as u32, size.height as u32);
        canvas.fill_rounded_rect(
            0.0,
            0.0,
            size.width as f32,
            size.height as f32,
            m.corner_radius,
            BACKDROP,
        );

        for (slot, tile) in self.layout.slots.iter().zip(&self.tiles) {
            match tile {
                Tile::Launcher => paint_launcher(&mut canvas, *slot),
                Tile::App {
                    icon,
                    running,
                    windows,
                } => {
                    match icon {
                        Some(icon) if *windows > 1 => {
                            paint_stacked(&mut canvas, *slot, icon, *windows)
                        }
                        _ => paint_icon(&mut canvas, *slot, icon.as_ref()),
                    }
                    if *running {
                        // Centred in the padding under the icon.
                        let centre_x = (slot.left + slot.right) as f32 / 2.0;
                        let centre_y = size.height as f32 - m.padding as f32 / 2.0;
                        canvas.fill_circle(centre_x, centre_y, m.indicator_radius, INDICATOR);
                    }
                }
            }
        }
        canvas
    }
}

fn fill_tile(canvas: &mut Bitmap, slot: Rect, color: Color) {
    let side = slot.width() as f32;
    canvas.fill_rounded_rect(
        slot.left as f32,
        slot.top as f32,
        side,
        slot.height() as f32,
        side * 0.22,
        color,
    );
}

/// An app icon filling its slot, or a blank tile if it has none.
fn paint_icon(canvas: &mut Bitmap, slot: Rect, icon: Option<&Bitmap>) {
    match icon {
        Some(icon) => canvas.draw(icon, slot.left, slot.top),
        None => fill_tile(canvas, slot, PLACEHOLDER),
    }
}

/// Each extra window lays another copy of the icon on top of it, shifted up
/// and to the right by this fraction of the icon's size per layer, like a
/// pile of cards. At most two copies are added, however many windows there
/// are.
const STACK_STEP: f32 = 0.065;
const STACK_LAYERS: usize = 2;
/// Layers are told apart by elevation, as in Material: each one casts a
/// soft shadow on the one beneath it. Strength, softness and drop are
/// fractions of the icon's size, except the opacity.
const STACK_SHADOW_OPACITY: f32 = 0.55;
const STACK_SHADOW_BLUR: f32 = 0.04;
const STACK_SHADOW_DROP: f32 = 0.025;

/// An app with several windows: copies of its icon piled on top of it, each
/// a little higher and further right, so the dock shows at a glance that
/// there is more than one. Every layer is the icon at full colour; only
/// shadows separate them.
fn paint_stacked(canvas: &mut Bitmap, slot: Rect, icon: &Bitmap, windows: usize) {
    let side = slot.width() as f32;
    let step = side * STACK_STEP;
    let blur = (side * STACK_SHADOW_BLUR).round().max(1.0) as u32;
    let drop = (side * STACK_SHADOW_DROP).round() as i32;
    let shadow = icon.shadow(STACK_SHADOW_OPACITY, blur);
    let margin = 2 * blur as i32;
    let layers = (windows - 1).min(STACK_LAYERS);
    // The icon in its slot first; each copy on top casts its shadow onto the
    // one beneath.
    for layer in 0..=layers {
        let shift = (step * layer as f32).round() as i32;
        let (x, y) = (slot.left + shift, slot.top - shift);
        if layer > 0 {
            canvas.draw(&shadow, x - margin, y - margin + drop);
        }
        canvas.draw(icon, x, y);
    }
}

/// The Start button: a tile with a 3x3 grid of dots.
fn paint_launcher(canvas: &mut Bitmap, slot: Rect) {
    fill_tile(canvas, slot, LAUNCHER_TILE);
    let side = slot.width() as f32;
    let pitch = side * 0.22;
    let radius = side * 0.065;
    let centre = (slot.left as f32 + side / 2.0, slot.top as f32 + side / 2.0);
    for row in -1..=1 {
        for column in -1..=1 {
            let x = centre.0 + column as f32 * pitch;
            let y = centre.1 + row as f32 * pitch;
            canvas.fill_circle(x, y, radius, LAUNCHER_GLYPH);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in icon: a rounded square with a disc on it.
    fn sample_icon(side: u32, color: Color) -> Bitmap {
        let mut icon = Bitmap::new(side, side);
        let s = side as f32;
        icon.fill_rounded_rect(0.0, 0.0, s, s, s * 0.22, color);
        icon.fill_circle(s / 2.0, s / 2.0, s * 0.3, Color::rgba(255, 255, 255, 255));
        icon
    }

    #[test]
    fn a_stack_shows_more_than_a_single_icon() {
        let icon = sample_icon(48, Color::rgba(40, 120, 220, 255));
        let slot = Rect::new(20, 10, 68, 58);
        let ink = |b: &Bitmap| b.pixels().iter().filter(|p| *p >> 24 > 0).count();

        let mut single = Bitmap::new(100, 70);
        paint_icon(&mut single, slot, Some(&icon));
        let mut two = Bitmap::new(100, 70);
        paint_stacked(&mut two, slot, &icon, 2);
        let mut three = Bitmap::new(100, 70);
        paint_stacked(&mut three, slot, &icon, 5);

        assert!(ink(&two) > ink(&single));
        assert!(ink(&three) > ink(&two));
    }

    /// Writes the dock's stacks with real icons to
    /// target/dock-stack-preview-icons.bmp, for tuning the look.
    #[test]
    #[ignore = "writes a preview image; needs the real app icons"]
    fn preview_stack_with_real_icons() {
        let _com = crate::platform::process::Apartment::enter();
        let scale = 1.25f32;
        let m = layout::Metrics::for_scale(scale);
        let sources = [
            (r"shell:AppsFolder\Chrome", 1usize),
            (r"shell:AppsFolder\Chrome", 2),
            (r"shell:AppsFolder\Chrome", 4),
            (r"shell:AppsFolder\com.squirrel.Discord.Discord", 2),
            (
                r"shell:AppsFolder\5319275A.WhatsAppDesktop_cv1g1gvanyjgm!App",
                3,
            ),
            (r"shell:AppsFolder\Claude_pzs8sxrjxfjjc!Claude", 2),
        ];
        let icons: Vec<(Bitmap, usize)> = sources
            .iter()
            .map(|(source, n)| (icon::load(source, m.icon as u32).expect(source), *n))
            .collect();
        let row_w = m.padding * 2 + icons.len() as i32 * (m.icon + m.gap) - m.gap;
        let row_h = m.padding * 2 + m.icon;
        let mut sheet = Bitmap::new(row_w as u32, row_h as u32);
        sheet.fill_rounded_rect(
            0.0,
            0.0,
            row_w as f32,
            row_h as f32,
            m.corner_radius,
            BACKDROP,
        );
        for (i, (icon, windows)) in icons.iter().enumerate() {
            let left = m.padding + i as i32 * (m.icon + m.gap);
            let slot = Rect::new(left, m.padding, left + m.icon, m.padding + m.icon);
            if *windows > 1 {
                paint_stacked(&mut sheet, slot, icon, *windows);
            } else {
                paint_icon(&mut sheet, slot, Some(icon));
            }
        }
        std::fs::write("target/dock-stack-preview-icons.bmp", sheet.to_bmp()).unwrap();
    }

    /// Writes stacked stand-in icons to target/dock-stack-preview.bmp.
    #[test]
    #[ignore = "writes a preview image"]
    fn preview_stack() {
        let mut canvas = Bitmap::new(260, 90);
        canvas.fill_rounded_rect(0.0, 0.0, 260.0, 90.0, 18.0, BACKDROP);
        let icon = sample_icon(56, Color::rgba(220, 70, 50, 255));
        for (i, windows) in [1usize, 2, 4].into_iter().enumerate() {
            let left = 20 + i as i32 * 80;
            let slot = Rect::new(left, 16, left + 56, 72);
            if windows > 1 {
                paint_stacked(&mut canvas, slot, &icon, windows);
            } else {
                paint_icon(&mut canvas, slot, Some(&icon));
            }
        }
        std::fs::write("target/dock-stack-preview.bmp", canvas.to_bmp()).unwrap();
    }
}
