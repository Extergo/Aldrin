//! Drawing the app drawer. Everything shown comes in through a [`Scene`];
//! the [`Painter`] keeps only caches (fonts and rendered labels).

use std::collections::HashMap;

use super::layout::Layout;
use crate::geometry::Rect;
use crate::platform::catalog::Entry;
use crate::platform::text::Font;
use crate::render::{Bitmap, Color, Mask};

const BACKDROP: Color = Color::rgba(14, 14, 16, 255);
const FIELD: Color = Color::rgba(255, 255, 255, 34);
const FIELD_TEXT: Color = Color::rgba(255, 255, 255, 242);
const PLACEHOLDER: Color = Color::rgba(255, 255, 255, 140);
const LABEL: Color = Color::rgba(255, 255, 255, 235);
const SELECTION: Color = Color::rgba(255, 255, 255, 46);
const ICON_PLACEHOLDER: Color = Color::rgba(255, 255, 255, 26);
/// Height of the fade where the grid meets its top and bottom edges, in
/// logical pixels.
const FADE_BAND: f32 = 110.0;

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
    pub apps: &'a [Entry],
    /// Indices into `apps`, in display order.
    pub results: &'a [usize],
    /// Index into `results`.
    pub selected: Option<usize>,
    pub scroll: i32,
    pub icons: &'a HashMap<String, IconState>,
    /// The prepared desktop picture, the size of the screen.
    pub backdrop: Option<&'a Bitmap>,
}

#[derive(Default)]
pub struct Painter {
    label_font: Option<Font>,
    search_font: Option<Font>,
    labels: HashMap<String, Mask>,
}

impl Painter {
    /// Drops everything sized for the old display scale.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Drops rendered labels, which depend on the grid's cell width.
    pub fn forget_labels(&mut self) {
        self.labels.clear();
    }

    /// Draws `scene` over the whole of `canvas`. Returns the positions in
    /// `scene.results` that are on screen but have no icon yet.
    pub fn paint(&mut self, canvas: &mut Bitmap, scene: &Scene) -> Vec<usize> {
        let (width, height) = (canvas.width() as f32, canvas.height() as f32);
        match scene.backdrop {
            Some(image) if image.width() == canvas.width() && image.height() == canvas.height() => {
                canvas.copy_from(image)
            }
            _ => canvas.fill_rounded_rect(0.0, 0.0, width, height, 0.0, BACKDROP),
        }
        self.paint_search(canvas, scene);
        let wanted = self.paint_grid(canvas, scene);
        self.fade_edges(canvas, scene);
        wanted
    }

    /// Softens the grid's top and bottom edges where content is cut off.
    fn fade_edges(&self, canvas: &mut Bitmap, scene: &Scene) {
        let grid = scene.layout.grid;
        let band = (FADE_BAND * scene.layout.metrics.scale) as i32;
        if scene.scroll > 0 {
            canvas.fade_rows(
                scene.backdrop,
                BACKDROP,
                grid.top,
                grid.top + band,
                1.0,
                0.0,
            );
        }
        if scene.scroll < grid.max_scroll() {
            canvas.fade_rows(
                scene.backdrop,
                BACKDROP,
                grid.bottom - band,
                grid.bottom,
                0.0,
                1.0,
            );
        }
    }

    fn paint_search(&mut self, canvas: &mut Bitmap, scene: &Scene) {
        let field = scene.layout.search;
        let scale = scene.layout.metrics.scale;
        let height = field.height() as f32;
        canvas.fill_rounded_rect(
            field.left as f32,
            field.top as f32,
            field.width() as f32,
            height,
            height / 2.0,
            FIELD,
        );

        // The magnifying glass.
        let centre = (
            field.left as f32 + height * 0.5,
            field.top as f32 + height * 0.47,
        );
        let radius = height * 0.15;
        canvas.stroke_circle(centre.0, centre.1, radius, 1.8 * scale, PLACEHOLDER);
        let handle = radius * std::f32::consts::FRAC_1_SQRT_2;
        canvas.fill_capsule(
            (centre.0 + handle * 1.25, centre.1 + handle * 1.25),
            (centre.0 + radius * 1.6, centre.1 + radius * 1.6),
            2.0 * scale,
            PLACEHOLDER,
        );

        let size = scene.layout.metrics.search_font;
        let font = self.search_font.get_or_insert_with(|| {
            Font::regular(size).expect("the system UI font is always available")
        });
        let text_left = field.left + (height * 0.95) as i32;
        let text_right = field.right - (height * 0.5) as i32;
        let line = font.line_height();
        let text_top = field.top + (field.height() - line) / 2;
        let clip = Rect::new(text_left, field.top, text_right, field.bottom);
        let (text, color) = if scene.query.is_empty() {
            ("Search", PLACEHOLDER)
        } else {
            (scene.query, FIELD_TEXT)
        };
        let mask = font.render(text, text_right - text_left);
        canvas.draw_mask(&mask, text_left, text_top, color, clip);

        if scene.caret {
            // Before the placeholder, or after what has been typed.
            let caret_x = if scene.query.is_empty() {
                text_left - (3.0 * scale) as i32
            } else {
                text_left + mask.width() as i32
            };
            let caret_height = line as f32 * 0.8;
            canvas.fill_rounded_rect(
                caret_x as f32 + scale,
                field.top as f32 + (height - caret_height) / 2.0,
                (1.5 * scale).max(1.0),
                caret_height,
                0.0,
                FIELD_TEXT,
            );
        }
    }

    fn paint_grid(&mut self, canvas: &mut Bitmap, scene: &Scene) -> Vec<usize> {
        let grid = scene.layout.grid;
        let scroll = scene.scroll;
        let clip = Rect::new(0, grid.top, canvas.width() as i32, grid.bottom);
        let size = scene.layout.metrics.label_font;
        let font = self.label_font.get_or_insert_with(|| {
            Font::regular(size).expect("the system UI font is always available")
        });

        if scene.results.is_empty() && !scene.query.is_empty() {
            let mask = font.render("No Results", grid.viewport().width());
            let x = (canvas.width() as i32 - mask.width() as i32) / 2;
            canvas.draw_mask(&mask, x, grid.top + grid.cell_height / 2, PLACEHOLDER, clip);
            return Vec::new();
        }

        let first = (scroll / grid.cell_height.max(1)) as usize * grid.columns;
        let rows = grid.visible_rows() + 2;
        let last = (first + rows * grid.columns).min(scene.results.len());
        let mut wanted = Vec::new();
        for index in first..last {
            let app = &scene.apps[scene.results[index]];
            let icon_rect = grid.icon_rect(index, scroll);

            if scene.selected == Some(index) {
                let cell = grid.cell(index, scroll);
                let inset = grid.cell_width as f32 / 14.0;
                canvas.fill_rounded_rect(
                    cell.left as f32 + inset,
                    cell.top as f32 + grid.icon_top as f32 / 2.0,
                    cell.width() as f32 - 2.0 * inset,
                    cell.height() as f32 - grid.icon_top as f32,
                    scene.layout.metrics.selection_radius,
                    SELECTION,
                );
            }

            match scene.icons.get(&app.id) {
                Some(IconState::Ready(icon)) => {
                    let x = icon_rect.left + (icon_rect.width() - icon.width() as i32) / 2;
                    let y = icon_rect.top + (icon_rect.height() - icon.height() as i32) / 2;
                    canvas.draw_clipped(icon, x, y, clip);
                }
                state => {
                    if !matches!(state, Some(IconState::Missing)) {
                        wanted.push(index);
                    }
                    paint_placeholder(canvas, icon_rect, clip);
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
}

fn paint_placeholder(canvas: &mut Bitmap, rect: Rect, clip: Rect) {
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
