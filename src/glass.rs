//! Frosted glass: the background shared by the Apps window and the menu
//! bar's panels. A soft shadow, a blurred and darkened copy of what is on
//! screen behind, a dark wash so text stays legible, and a fine rim.

use crate::geometry::{Rect, Size};
use crate::render::{Bitmap, Color};

/// The panel when nothing could be copied from behind it.
pub const SOLID_GLASS: Color = Color::rgba(30, 30, 34, 255);
/// How much of the brightness behind the panel shows through.
const GLASS_BRIGHTNESS: f32 = 0.55;
/// A dark wash over the glass so text stays legible on any background.
const GLASS_TINT: Color = Color::rgba(16, 16, 20, 110);
const RIM: Color = Color::rgba(255, 255, 255, 44);
const SHADOW: Color = Color::rgba(0, 0, 0, 120);

/// A window-sized background with the glass panel at `panel`. `behind` is
/// what is on screen under the panel, the panel's size.
pub fn glass(
    window: Size,
    panel: Rect,
    radius: f32,
    scale: f32,
    behind: Option<&Bitmap>,
) -> Bitmap {
    let (left, top) = (panel.left as f32, panel.top as f32);
    let (w, h) = (panel.width() as f32, panel.height() as f32);

    let mut canvas = Bitmap::new(window.width.max(1) as u32, window.height.max(1) as u32);
    canvas.fill_rounded_rect(left, top + 10.0 * scale, w, h, radius, SHADOW);
    canvas.blur((12.0 * scale).round() as u32);

    let (pw, ph) = (panel.width().max(1) as u32, panel.height().max(1) as u32);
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
