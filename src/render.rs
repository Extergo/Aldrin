//! A small CPU canvas: premultiplied 32-bit pixels and the few anti-aliased
//! primitives the dock needs.
//!
//! This is deliberately tiny. It exists so the dock's look is described in
//! safe, testable Rust; the platform layer only uploads the finished bitmap.

/// A premultiplied colour packed as `0xAARRGGBB` (BGRA byte order in memory,
/// which is what a 32-bit Windows DIB expects).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color(u32);

impl Color {
    /// Builds a colour from straight (non-premultiplied) components.
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        const fn premultiply(channel: u8, alpha: u8) -> u32 {
            (channel as u32 * alpha as u32 + 127) / 255
        }
        Self(
            (a as u32) << 24 | premultiply(r, a) << 16 | premultiply(g, a) << 8 | premultiply(b, a),
        )
    }
}

#[derive(Clone, Debug)]
pub struct Bitmap {
    width: u32,
    height: u32,
    pixels: Vec<u32>,
}

impl Bitmap {
    /// A fully transparent bitmap.
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            pixels: vec![0; width as usize * height as usize],
        }
    }

    /// Wraps existing pixels. Straight-alpha or alpha-less input is
    /// normalised to premultiplied, because icon sources are inconsistent.
    pub fn from_pixels(width: u32, height: u32, mut pixels: Vec<u32>) -> Option<Self> {
        if pixels.len() != width as usize * height as usize {
            return None;
        }
        normalise_alpha(&mut pixels);
        Some(Self {
            width,
            height,
            pixels,
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn pixels(&self) -> &[u32] {
        &self.pixels
    }

    #[cfg(test)]
    fn pixel(&self, x: u32, y: u32) -> u32 {
        self.pixels[(y * self.width + x) as usize]
    }

    /// Fills an anti-aliased rounded rectangle. A radius of half the shorter
    /// side gives a pill or a circle.
    pub fn fill_rounded_rect(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: Color) {
        let radius = radius.clamp(0.0, w.min(h) / 2.0);
        let (cx, cy) = (x + w / 2.0, y + h / 2.0);
        let (inner_x, inner_y) = (w / 2.0 - radius, h / 2.0 - radius);

        let x0 = (x.floor().max(0.0)) as u32;
        let y0 = (y.floor().max(0.0)) as u32;
        let x1 = ((x + w).ceil().max(0.0) as u32).min(self.width);
        let y1 = ((y + h).ceil().max(0.0) as u32).min(self.height);

        for py in y0..y1 {
            let row = (py * self.width) as usize;
            for px in x0..x1 {
                // Signed distance from the pixel centre to the shape's edge.
                let qx = (px as f32 + 0.5 - cx).abs() - inner_x;
                let qy = (py as f32 + 0.5 - cy).abs() - inner_y;
                let outside = qx.max(0.0).hypot(qy.max(0.0));
                let distance = outside + qx.max(qy).min(0.0) - radius;
                let coverage = (0.5 - distance).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    let dst = &mut self.pixels[row + px as usize];
                    *dst = blend(*dst, color.0, (coverage * 255.0).round() as u32);
                }
            }
        }
    }

    pub fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, color: Color) {
        self.fill_rounded_rect(
            cx - radius,
            cy - radius,
            radius * 2.0,
            radius * 2.0,
            radius,
            color,
        );
    }

    /// Composites `src` over this bitmap with its top-left at `(x, y)`,
    /// clipping whatever falls outside.
    pub fn draw(&mut self, src: &Bitmap, x: i32, y: i32) {
        for sy in 0..src.height as i32 {
            let dy = y + sy;
            if dy < 0 || dy >= self.height as i32 {
                continue;
            }
            for sx in 0..src.width as i32 {
                let dx = x + sx;
                if dx < 0 || dx >= self.width as i32 {
                    continue;
                }
                let s = src.pixels[(sy as u32 * src.width + sx as u32) as usize];
                let dst = &mut self.pixels[(dy as u32 * self.width + dx as u32) as usize];
                *dst = blend(*dst, s, 255);
            }
        }
    }
}

/// Source-over for premultiplied pixels, with `coverage` in `0..=255`.
fn blend(dst: u32, src: u32, coverage: u32) -> u32 {
    let scale = |v: u32, by: u32| (v * by + 127) / 255;
    let src_alpha = scale(src >> 24, coverage);
    if src_alpha == 0 {
        return dst;
    }
    let keep = 255 - src_alpha;
    let channel = |shift: u32| {
        let s = scale((src >> shift) & 0xFF, coverage);
        let d = scale((dst >> shift) & 0xFF, keep);
        (s + d).min(255) << shift
    };
    channel(24) | channel(16) | channel(8) | channel(0)
}

fn normalise_alpha(pixels: &mut [u32]) {
    let channels = |p: u32| [(p >> 16) & 0xFF, (p >> 8) & 0xFF, p & 0xFF];

    if pixels.iter().all(|p| p >> 24 == 0) {
        // No alpha channel at all (old-style icons): treat as opaque.
        pixels.iter_mut().for_each(|p| *p |= 0xFF00_0000);
        return;
    }
    let straight = pixels
        .iter()
        .any(|&p| channels(p).iter().any(|&c| c > p >> 24));
    if straight {
        for p in pixels.iter_mut() {
            let a = *p >> 24;
            let [r, g, b] = channels(*p).map(|c| (c * a + 127) / 255);
            *p = a << 24 | r << 16 | g << 8 | b;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: Color = Color::rgba(255, 255, 255, 255);

    #[test]
    fn rgba_premultiplies() {
        assert_eq!(Color::rgba(255, 0, 0, 128).0, 0x8080_0000);
    }

    #[test]
    fn rounded_rect_fills_centre_and_spares_corners() {
        let mut b = Bitmap::new(20, 20);
        b.fill_rounded_rect(0.0, 0.0, 20.0, 20.0, 8.0, WHITE);
        assert_eq!(b.pixel(10, 10), 0xFFFF_FFFF);
        assert_eq!(b.pixel(0, 0), 0);
        assert_eq!(b.pixel(19, 19), 0);
        // The edge midpoints are inside the shape.
        assert_eq!(b.pixel(10, 0), 0xFFFF_FFFF);
    }

    #[test]
    fn rounded_rect_clips_to_the_bitmap() {
        let mut b = Bitmap::new(4, 4);
        b.fill_rounded_rect(-10.0, -10.0, 100.0, 100.0, 0.0, WHITE);
        assert!(b.pixels().iter().all(|&p| p == 0xFFFF_FFFF));
    }

    #[test]
    fn draw_composites_and_clips() {
        let mut dst = Bitmap::new(4, 4);
        let mut src = Bitmap::new(4, 4);
        src.fill_rounded_rect(0.0, 0.0, 4.0, 4.0, 0.0, WHITE);
        dst.draw(&src, 2, 2);
        dst.draw(&src, -100, -100);
        assert_eq!(dst.pixel(1, 1), 0);
        assert_eq!(dst.pixel(3, 3), 0xFFFF_FFFF);
    }

    #[test]
    fn blend_half_coverage_over_opaque_black() {
        let out = blend(0xFF00_0000, 0xFFFF_FFFF, 128);
        assert_eq!(out >> 24, 255);
        assert!((0x7F..=0x81).contains(&(out & 0xFF)));
    }

    #[test]
    fn alpha_less_pixels_become_opaque() {
        let b = Bitmap::from_pixels(1, 1, vec![0x0012_3456]).unwrap();
        assert_eq!(b.pixel(0, 0), 0xFF12_3456);
    }

    #[test]
    fn straight_alpha_is_premultiplied() {
        let b = Bitmap::from_pixels(1, 1, vec![0x80FF_FFFF]).unwrap();
        assert_eq!(b.pixel(0, 0), 0x8080_8080);
    }

    #[test]
    fn from_pixels_rejects_wrong_length() {
        assert!(Bitmap::from_pixels(2, 2, vec![0; 3]).is_none());
    }
}
