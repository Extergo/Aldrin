//! Drawing the Apps window. Everything shown comes in through a [`Scene`];
//! the [`Painter`] keeps only caches (fonts, rendered text, small icons).

use std::collections::HashMap;

use super::layout::{Layout, View};
use crate::geometry::Rect;
use crate::platform::catalog::Entry;
use crate::platform::text::Font;
use crate::render::{Bitmap, Color, Mask};

/// The panel when nothing could be copied from behind it.
const SOLID_GLASS: Color = Color::rgba(30, 30, 34, 255);
/// How much of the brightness behind the panel shows through.
const GLASS_BRIGHTNESS: f32 = 0.55;
/// A dark wash over the glass so text stays legible on any background.
const GLASS_TINT: Color = Color::rgba(16, 16, 20, 110);
const RIM: Color = Color::rgba(255, 255, 255, 44);
const SHADOW: Color = Color::rgba(0, 0, 0, 120);
const DIVIDER: Color = Color::rgba(255, 255, 255, 22);

const TEXT: Color = Color::rgba(255, 255, 255, 242);
const SECONDARY: Color = Color::rgba(255, 255, 255, 150);
const LABEL: Color = Color::rgba(255, 255, 255, 230);
const TAB: Color = Color::rgba(255, 255, 255, 18);
const TAB_ACTIVE: Color = Color::rgba(255, 255, 255, 62);
const TAB_TEXT: Color = Color::rgba(255, 255, 255, 190);
const SELECTION: Color = Color::rgba(255, 255, 255, 40);
const ICON_PLACEHOLDER: Color = Color::rgba(255, 255, 255, 22);

/// Height of the fade where content meets the top and bottom of the
/// scrolling area, in logical pixels.
const FADE_BAND: f32 = 28.0;

pub enum IconState {
    Pending,
    Ready(Bitmap),
    Missing,
}

/// Everything one frame shows.
pub struct Scene<'a> {
    pub layout: &'a Layout,
    pub query: &'a str,
    pub caret: bool,
    pub tabs: &'a [&'a str],
    pub active_tab: usize,
    pub apps: &'a [Entry],
    /// Indices into `apps`, in display order.
    pub results: &'a [usize],
    /// Index into `results`.
    pub selected: Option<usize>,
    pub scroll: i32,
    pub icons: &'a HashMap<String, IconState>,
    /// The panel's background, from [`chrome`].
    pub chrome: Option<&'a Bitmap>,
}

/// The panel's background for one opening: its shadow, frosted glass made
/// from `behind` (what is on screen under the panel), and a fine rim.
pub fn chrome(layout: &Layout, behind: Option<&Bitmap>) -> Bitmap {
    let (width, height) = (layout.window.width as u32, layout.window.height as u32);
    let scale = layout.metrics.scale;
    let radius = layout.metrics.radius;
    let panel = layout.panel;
    let (left, top) = (panel.left as f32, panel.top as f32);
    let (w, h) = (panel.width() as f32, panel.height() as f32);

    let mut canvas = Bitmap::new(width, height);
    canvas.fill_rounded_rect(left, top + 10.0 * scale, w, h, radius, SHADOW);
    canvas.blur((12.0 * scale).round() as u32);

    let (pw, ph) = (panel.width() as u32, panel.height() as u32);
    let glass = match behind {
        Some(image) if image.width() == pw && image.height() == ph => {
            let mut small = image.downscaled((pw / 4).max(1), (ph / 4).max(1));
            small.blur(4);
            small.darken(GLASS_BRIGHTNESS);
            small.resized(pw, ph)
        }
        _ => {
            let mut solid = Bitmap::new(pw, ph);
            solid.fill_rounded_rect(0.0, 0.0, w, h, 0.0, SOLID_GLASS);
            solid
        }
    };
    canvas.draw_rounded(&glass, panel.left, panel.top, radius);
    canvas.fill_rounded_rect(left, top, w, h, radius, GLASS_TINT);
    canvas.stroke_rounded_rect(left, top, w, h, radius, scale.max(1.0), RIM);
    canvas
}

#[derive(Default)]
pub struct Painter {
    search_font: Option<Font>,
    tab_font: Option<Font>,
    label_font: Option<Font>,
    row_font: Option<Font>,
    /// Rendered app names, for the grid and for the list.
    labels: HashMap<String, Mask>,
    rows: HashMap<String, Mask>,
    /// Icons reduced to list size.
    small_icons: HashMap<String, Bitmap>,
}

impl Painter {
    /// Drops everything sized for the old display scale.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Drops rendered names, which depend on the layout's widths.
    pub fn forget_labels(&mut self) {
        self.labels.clear();
        self.rows.clear();
    }

    /// The widths of the tab labels' text, for laying the tabs out.
    pub fn tab_widths(&mut self, font_size: i32, labels: &[&str]) -> Vec<i32> {
        let font = font(&mut self.tab_font, font_size);
        labels.iter().map(|label| font.measure(label)).collect()
    }

    /// Draws `scene` over the whole of `canvas`, which is the window's
    /// size. Returns the positions in `scene.results` that are on screen
    /// but have no icon yet.
    pub fn paint(&mut self, canvas: &mut Bitmap, scene: &Scene) -> Vec<usize> {
        match scene.chrome {
            Some(chrome) => canvas.copy_from(chrome),
            None => {
                let fallback = chrome(scene.layout, None);
                canvas.copy_from(&fallback);
            }
        }
        self.paint_search(canvas, scene);
        self.paint_tabs(canvas, scene);
        let wanted = match scene.layout.view {
            View::Grid => self.paint_grid(canvas, scene),
            View::List => self.paint_list(canvas, scene),
        };
        fade_edges(canvas, scene);
        wanted
    }

    fn paint_search(&mut self, canvas: &mut Bitmap, scene: &Scene) {
        let layout = scene.layout;
        let row = layout.search;
        let scale = layout.metrics.scale;
        let padding = 18.0 * scale;
        let middle = (row.top + row.bottom) as f32 / 2.0;

        // The magnifying glass.
        let radius = 7.5 * scale;
        let centre = (
            row.left as f32 + padding + 12.0 * scale,
            middle - 1.5 * scale,
        );
        canvas.stroke_circle(centre.0, centre.1, radius, 2.0 * scale, SECONDARY);
        let handle = radius * std::f32::consts::FRAC_1_SQRT_2;
        canvas.fill_capsule(
            (centre.0 + handle * 1.2, centre.1 + handle * 1.2),
            (centre.0 + radius * 1.55, centre.1 + radius * 1.55),
            2.4 * scale,
            SECONDARY,
        );

        let font = font(&mut self.search_font, layout.metrics.search_font);
        let text_left = row.left + (padding + 34.0 * scale) as i32;
        let text_right = row.right - padding as i32;
        let line = font.line_height();
        let text_top = (middle as i32) - line / 2;
        let clip = Rect::new(text_left, row.top, text_right, row.bottom);
        let (text, color) = if scene.query.is_empty() {
            ("Search Apps", SECONDARY)
        } else {
            (scene.query, TEXT)
        };
        let mask = font.render(text, text_right - text_left);
        canvas.draw_mask(&mask, text_left, text_top, color, clip);

        if scene.caret {
            // Before the placeholder, or after what has been typed.
            let caret_x = if scene.query.is_empty() {
                text_left as f32 - 2.0 * scale
            } else {
                (text_left + mask.width() as i32) as f32 + scale
            };
            let caret_height = line as f32 * 0.85;
            canvas.fill_rounded_rect(
                caret_x,
                middle - caret_height / 2.0,
                (2.0 * scale).max(1.0),
                caret_height,
                scale,
                TEXT,
            );
        }

        canvas.fill_rounded_rect(
            row.left as f32 + padding,
            row.bottom as f32 - scale,
            row.width() as f32 - 2.0 * padding,
            scale.max(1.0),
            0.0,
            DIVIDER,
        );
    }

    fn paint_tabs(&mut self, canvas: &mut Bitmap, scene: &Scene) {
        let layout = scene.layout;
        let font = font(&mut self.tab_font, layout.metrics.tab_font);
        for (index, (tab, label)) in layout.tabs.iter().zip(scene.tabs).enumerate() {
            if tab.width() == 0 {
                continue;
            }
            let active = index == scene.active_tab;
            let height = tab.height() as f32;
            canvas.fill_rounded_rect(
                tab.left as f32,
                tab.top as f32,
                tab.width() as f32,
                height,
                height / 2.0,
                if active { TAB_ACTIVE } else { TAB },
            );
            let mask = font.render(label, tab.width());
            let x = tab.left + (tab.width() - mask.width() as i32) / 2;
            let y = tab.top + (tab.height() - font.line_height()) / 2;
            canvas.draw_mask(&mask, x, y, if active { TEXT } else { TAB_TEXT }, *tab);
        }

        // The More button: three dots in a circle.
        let more = layout.more;
        let (cx, cy) = (
            (more.left + more.right) as f32 / 2.0,
            (more.top + more.bottom) as f32 / 2.0,
        );
        canvas.fill_circle(cx, cy, more.height() as f32 / 2.0, TAB);
        let dot = 1.7 * layout.metrics.scale;
        for offset in [-1.0, 0.0, 1.0] {
            canvas.fill_circle(cx + offset * dot * 3.2, cy, dot, TAB_TEXT);
        }
    }

    fn paint_grid(&mut self, canvas: &mut Bitmap, scene: &Scene) -> Vec<usize> {
        let layout = scene.layout;
        let grid = layout.grid;
        let scroll = scene.scroll;
        let clip = content_clip(layout);
        let font = font(&mut self.label_font, layout.metrics.label_font);
        if no_results(canvas, scene, font, clip) {
            return Vec::new();
        }

        let mut wanted = Vec::new();
        for index in visible(scene) {
            let app = &scene.apps[scene.results[index]];
            if scene.selected == Some(index) {
                let cell = grid.cell(index, scroll);
                let inset = grid.cell_width as f32 / 14.0;
                canvas.fill_rounded_rect(
                    cell.left as f32 + inset,
                    cell.top as f32 + grid.icon_top as f32 / 2.0,
                    cell.width() as f32 - 2.0 * inset,
                    cell.height() as f32 - grid.icon_top as f32,
                    layout.metrics.selection_radius,
                    SELECTION,
                );
            }
            let icon_rect = grid.icon_rect(index, scroll);
            match scene.icons.get(&app.id) {
                Some(IconState::Ready(icon)) => draw_centred(canvas, icon, icon_rect, clip),
                state => {
                    if !matches!(state, Some(IconState::Missing)) {
                        wanted.push(index);
                    }
                    placeholder(canvas, icon_rect, clip);
                }
            }
            let (origin, width) = grid.label_origin(index, scroll);
            let mask = self
                .labels
                .entry(app.id.clone())
                .or_insert_with(|| font.render(&app.name, width));
            let x = origin.x + (width - mask.width() as i32) / 2;
            canvas.draw_mask(mask, x, origin.y, LABEL, clip);
        }
        wanted
    }

    fn paint_list(&mut self, canvas: &mut Bitmap, scene: &Scene) -> Vec<usize> {
        let layout = scene.layout;
        let grid = layout.grid;
        let scroll = scene.scroll;
        let scale = layout.metrics.scale;
        let clip = content_clip(layout);
        let font = font(&mut self.row_font, layout.metrics.row_font);
        if no_results(canvas, scene, font, clip) {
            return Vec::new();
        }

        let size = layout.metrics.row_icon as u32;
        let mut wanted = Vec::new();
        for index in visible(scene) {
            let app = &scene.apps[scene.results[index]];
            let row = grid.cell(index, scroll);
            if scene.selected == Some(index) {
                canvas.fill_rounded_rect(
                    row.left as f32,
                    row.top as f32,
                    row.width() as f32,
                    row.height() as f32,
                    10.0 * scale,
                    SELECTION,
                );
            }
            let icon_rect = grid.icon_rect(index, scroll);
            match scene.icons.get(&app.id) {
                Some(IconState::Ready(icon)) => {
                    let small = self
                        .small_icons
                        .entry(app.id.clone())
                        .or_insert_with(|| icon.downscaled(size, size));
                    draw_centred(canvas, small, icon_rect, clip);
                }
                state => {
                    if !matches!(state, Some(IconState::Missing)) {
                        wanted.push(index);
                    }
                    placeholder(canvas, icon_rect, clip);
                }
            }
            let text_left = icon_rect.right + (12.0 * scale) as i32;
            let width = row.right - text_left - (12.0 * scale) as i32;
            let mask = self
                .rows
                .entry(app.id.clone())
                .or_insert_with(|| font.render(&app.name, width));
            let y = row.top + (row.height() - font.line_height()) / 2;
            canvas.draw_mask(mask, text_left, y, LABEL, clip);
        }
        wanted
    }
}

fn font(slot: &mut Option<Font>, size: i32) -> &mut Font {
    slot.get_or_insert_with(|| Font::regular(size).expect("the system UI font is always available"))
}

/// The scrolling area, across the panel's full width.
fn content_clip(layout: &Layout) -> Rect {
    Rect::new(
        layout.panel.left,
        layout.grid.top,
        layout.panel.right,
        layout.grid.bottom,
    )
}

/// Positions in the results that are at least partly on screen.
fn visible(scene: &Scene) -> std::ops::Range<usize> {
    let grid = scene.layout.grid;
    let first = (scene.scroll / grid.cell_height.max(1)) as usize * grid.columns;
    let last = (first + (grid.visible_rows() + 2) * grid.columns).min(scene.results.len());
    first.min(last)..last
}

/// Says "No Results" when a search matched nothing. Returns whether it did.
fn no_results(canvas: &mut Bitmap, scene: &Scene, font: &Font, clip: Rect) -> bool {
    if !scene.results.is_empty() || scene.query.is_empty() {
        return false;
    }
    let grid = scene.layout.grid;
    let mask = font.render("No Results", grid.viewport().width());
    let panel = scene.layout.panel;
    let x = panel.left + (panel.width() - mask.width() as i32) / 2;
    let y = grid.top + (grid.bottom - grid.top) / 3;
    canvas.draw_mask(&mask, x, y, SECONDARY, clip);
    true
}

fn draw_centred(canvas: &mut Bitmap, icon: &Bitmap, rect: Rect, clip: Rect) {
    let x = rect.left + (rect.width() - icon.width() as i32) / 2;
    let y = rect.top + (rect.height() - icon.height() as i32) / 2;
    canvas.draw_clipped(icon, x, y, clip);
}

fn placeholder(canvas: &mut Bitmap, rect: Rect, clip: Rect) {
    if rect.top >= clip.top && rect.bottom <= clip.bottom {
        canvas.fill_rounded_rect(
            rect.left as f32,
            rect.top as f32,
            rect.width() as f32,
            rect.height() as f32,
            rect.width() as f32 * 0.22,
            ICON_PLACEHOLDER,
        );
    }
}

/// Softens the scrolling area's top and bottom where content is cut off.
fn fade_edges(canvas: &mut Bitmap, scene: &Scene) {
    let grid = scene.layout.grid;
    let band = (FADE_BAND * scene.layout.metrics.scale) as i32;
    let under = scene.chrome;
    if scene.scroll > 0 {
        canvas.fade_rows(under, SOLID_GLASS, grid.top, grid.top + band, 1.0, 0.0);
    }
    if scene.scroll < grid.max_scroll() {
        canvas.fade_rows(
            under,
            SOLID_GLASS,
            grid.bottom - band,
            grid.bottom,
            0.0,
            1.0,
        );
    }
}
