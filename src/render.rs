//! A small CPU canvas: premultiplied 32-bit pixels and the few anti-aliased
//! primitives the dock needs.
//!
//! This is deliberately tiny. It exists so the dock's look is described in
//! safe, testable Rust; the platform layer only uploads the finished bitmap.

use crate::geometry::Rect;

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
        self.draw_clipped(src, x, y, self.bounds());
    }

    /// Like [`draw`](Self::draw), but only inside `clip`.
    pub fn draw_clipped(&mut self, src: &Bitmap, x: i32, y: i32, clip: Rect) {
        let clip = self.clip(clip);
        for sy in 0..src.height as i32 {
            let dy = y + sy;
            if dy < clip.top || dy >= clip.bottom {
                continue;
            }
            for sx in 0..src.width as i32 {
                let dx = x + sx;
                if dx < clip.left || dx >= clip.right {
                    continue;
                }
                let s = src.pixels[(sy as u32 * src.width + sx as u32) as usize];
                let dst = &mut self.pixels[(dy as u32 * self.width + dx as u32) as usize];
                *dst = blend(*dst, s, 255);
            }
        }
    }

    /// Paints `color` through a coverage mask (rendered text) with the
    /// mask's top-left at `(x, y)`, only inside `clip`.
    pub fn draw_mask(&mut self, mask: &Mask, x: i32, y: i32, color: Color, clip: Rect) {
        let clip = self.clip(clip);
        for my in 0..mask.height as i32 {
            let dy = y + my;
            if dy < clip.top || dy >= clip.bottom {
                continue;
            }
            for mx in 0..mask.width as i32 {
                let dx = x + mx;
                if dx < clip.left || dx >= clip.right {
                    continue;
                }
                let coverage = mask.coverage[(my as u32 * mask.width + mx as u32) as usize];
                if coverage != 0 {
                    let dst = &mut self.pixels[(dy as u32 * self.width + dx as u32) as usize];
                    *dst = blend(*dst, color.0, coverage as u32);
                }
            }
        }
    }

    /// Composites `src` with its top-left at `(x, y)`, cut to a rounded
    /// rectangle of its own size with corner `radius`.
    pub fn draw_rounded(&mut self, src: &Bitmap, x: i32, y: i32, radius: f32) {
        let (w, h) = (src.width as f32, src.height as f32);
        let radius = radius.clamp(0.0, w.min(h) / 2.0);
        let (inner_x, inner_y) = (w / 2.0 - radius, h / 2.0 - radius);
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
                let qx = (sx as f32 + 0.5 - w / 2.0).abs() - inner_x;
                let qy = (sy as f32 + 0.5 - h / 2.0).abs() - inner_y;
                let distance = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius;
                let coverage = (0.5 - distance).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    let s = src.pixels[(sy as u32 * src.width + sx as u32) as usize];
                    let dst = &mut self.pixels[(dy as u32 * self.width + dx as u32) as usize];
                    *dst = blend(*dst, s, (coverage * 255.0).round() as u32);
                }
            }
        }
    }

    /// Strokes a rounded rectangle's outline, `width` pixels thick, just
    /// inside the rectangle's edge.
    #[allow(clippy::too_many_arguments)]
    pub fn stroke_rounded_rect(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        width: f32,
        color: Color,
    ) {
        let radius = radius.clamp(0.0, w.min(h) / 2.0);
        let (cx, cy) = (x + w / 2.0, y + h / 2.0);
        let (inner_x, inner_y) = (w / 2.0 - radius, h / 2.0 - radius);
        self.fill_shape(x, y, x + w, y + h, color, |px, py| {
            let qx = (px - cx).abs() - inner_x;
            let qy = (py - cy).abs() - inner_y;
            let edge = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius;
            (edge + width / 2.0).abs() - width / 2.0
        });
    }

    /// Strokes a circle's outline, `width` pixels thick, centred on `radius`.
    pub fn stroke_circle(&mut self, cx: f32, cy: f32, radius: f32, width: f32, color: Color) {
        let reach = radius + width;
        self.fill_shape(
            cx - reach,
            cy - reach,
            cx + reach,
            cy + reach,
            color,
            |x, y| ((x - cx).hypot(y - cy) - radius).abs() - width / 2.0,
        );
    }

    /// Fills a line segment with round ends, `width` pixels thick.
    pub fn fill_capsule(&mut self, from: (f32, f32), to: (f32, f32), width: f32, color: Color) {
        let r = width / 2.0;
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let length_sq = (dx * dx + dy * dy).max(f32::EPSILON);
        self.fill_shape(
            from.0.min(to.0) - r,
            from.1.min(to.1) - r,
            from.0.max(to.0) + r,
            from.1.max(to.1) + r,
            color,
            |x, y| {
                let t = (((x - from.0) * dx + (y - from.1) * dy) / length_sq).clamp(0.0, 1.0);
                (x - from.0 - t * dx).hypot(y - from.1 - t * dy) - r
            },
        );
    }

    /// Anti-aliased fill of any shape given as a signed distance function
    /// (negative inside), over the bounding box `(x0, y0)..(x1, y1)`.
    fn fill_shape(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        color: Color,
        distance: impl Fn(f32, f32) -> f32,
    ) {
        let px0 = x0.floor().max(0.0) as u32;
        let py0 = y0.floor().max(0.0) as u32;
        let px1 = (x1.ceil().max(0.0) as u32).min(self.width);
        let py1 = (y1.ceil().max(0.0) as u32).min(self.height);
        for py in py0..py1 {
            for px in px0..px1 {
                let coverage = (0.5 - distance(px as f32 + 0.5, py as f32 + 0.5)).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    let dst = &mut self.pixels[(py * self.width + px) as usize];
                    *dst = blend(*dst, color.0, (coverage * 255.0).round() as u32);
                }
            }
        }
    }

    /// Blends rows `top..bottom` towards `under` (same size as this bitmap,
    /// or a plain colour if `None`), from `start` to `end` of the way there
    /// down the band. Used to fade content into the backdrop at an edge.
    pub fn fade_rows(
        &mut self,
        under: Option<&Bitmap>,
        fallback: Color,
        top: i32,
        bottom: i32,
        start: f32,
        end: f32,
    ) {
        let under = under.filter(|b| b.width == self.width && b.height == self.height);
        let (top, bottom) = (top.max(0), bottom.min(self.height as i32));
        let span = (bottom - top).max(1) as f32;
        for y in top..bottom {
            let t = (y - top) as f32 / span;
            let weight = (start + (end - start) * t).clamp(0.0, 1.0);
            let row = y as usize * self.width as usize;
            for x in 0..self.width as usize {
                let target = under.map_or(fallback.0, |b| b.pixels[row + x]);
                self.pixels[row + x] = mix(self.pixels[row + x], target, weight);
            }
        }
    }

    /// Overwrites this bitmap with `src`, which must be the same size.
    pub fn copy_from(&mut self, src: &Bitmap) {
        if src.width == self.width && src.height == self.height {
            self.pixels.copy_from_slice(&src.pixels);
        }
    }

    /// The part of this bitmap at (`x`, `y`) of size `width` x `height`,
    /// clipped to what exists; anything outside stays transparent.
    pub fn cropped(&self, x: u32, y: u32, width: u32, height: u32) -> Bitmap {
        let mut out = Bitmap::new(width, height);
        let columns = width.min(self.width.saturating_sub(x)) as usize;
        for row in 0..height.min(self.height.saturating_sub(y)) {
            let from = ((y + row) * self.width + x) as usize;
            let to = (row * width) as usize;
            out.pixels[to..to + columns].copy_from_slice(&self.pixels[from..from + columns]);
        }
        out
    }

    /// Blurs in place: three box-blur passes per axis, which together
    /// approximate a Gaussian. Meant for small images (a wallpaper scaled
    /// down) that are then enlarged.
    pub fn blur(&mut self, radius: u32) {
        let (width, height) = (self.width as usize, self.height as usize);
        if radius == 0 || width == 0 || height == 0 {
            return;
        }
        let mut scratch = vec![0u32; self.pixels.len()];
        for _ in 0..3 {
            box_blur(&self.pixels, &mut scratch, width, height, 1, width, radius);
            box_blur(&scratch, &mut self.pixels, height, width, width, 1, radius);
        }
    }

    /// A soft drop shadow of this bitmap's shape: black, `opacity` at its
    /// densest, blurred by `radius`. It is larger than the bitmap by
    /// `2 * radius` on every side, so draw it `2 * radius` up and left of
    /// where the bitmap goes (plus any offset).
    pub fn shadow(&self, opacity: f32, radius: u32) -> Bitmap {
        let margin = 2 * radius;
        let mut out = Bitmap::new(self.width + 2 * margin, self.height + 2 * margin);
        let keep = opacity.clamp(0.0, 1.0);
        for y in 0..self.height {
            for x in 0..self.width {
                let alpha = (self.pixels[(y * self.width + x) as usize] >> 24) as f32 * keep;
                // Premultiplied black is just alpha.
                out.pixels[((y + margin) * out.width + x + margin) as usize] =
                    (alpha.round() as u32) << 24;
            }
        }
        out.blur(radius);
        out
    }

    /// Multiplies every channel by `factor` (0 = black, 1 = unchanged).
    pub fn darken(&mut self, factor: f32) {
        let keep = (factor.clamp(0.0, 1.0) * 256.0) as u32;
        for p in &mut self.pixels {
            let channel = |shift: u32| ((((*p >> shift) & 0xFF) * keep) >> 8) << shift;
            *p = (*p & 0xFF00_0000) | channel(16) | channel(8) | channel(0);
        }
    }

    /// A copy scaled to `width` x `height` with bilinear filtering.
    pub fn resized(&self, width: u32, height: u32) -> Bitmap {
        let mut out = Bitmap::new(width, height);
        if self.width == 0 || self.height == 0 {
            return out;
        }
        let sx = self.width as f32 / width.max(1) as f32;
        let sy = self.height as f32 / height.max(1) as f32;
        let max_x = self.width as f32 - 1.0;
        let max_y = self.height as f32 - 1.0;
        for y in 0..height {
            let fy = ((y as f32 + 0.5) * sy - 0.5).clamp(0.0, max_y);
            let (y0, ty) = (fy as u32, fy.fract());
            let y1 = (y0 + 1).min(self.height - 1);
            for x in 0..width {
                let fx = ((x as f32 + 0.5) * sx - 0.5).clamp(0.0, max_x);
                let (x0, tx) = (fx as u32, fx.fract());
                let x1 = (x0 + 1).min(self.width - 1);
                let at = |x: u32, y: u32| self.pixels[(y * self.width + x) as usize];
                out.pixels[(y * width + x) as usize] = mix(
                    mix(at(x0, y0), at(x1, y0), tx),
                    mix(at(x0, y1), at(x1, y1), tx),
                    ty,
                );
            }
        }
        out
    }

    /// The bitmap as a 32-bit Windows BMP file, for development previews.
    pub fn to_bmp(&self) -> Vec<u8> {
        const HEADERS: u32 = 14 + 40;
        let size = HEADERS + self.pixels.len() as u32 * 4;
        let mut out = Vec::with_capacity(size as usize);
        out.extend_from_slice(b"BM");
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&HEADERS.to_le_bytes());
        out.extend_from_slice(&40u32.to_le_bytes());
        out.extend_from_slice(&(self.width as i32).to_le_bytes());
        // Negative height: rows stored top-down.
        out.extend_from_slice(&(-(self.height as i32)).to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&[0; 24]);
        for pixel in &self.pixels {
            out.extend_from_slice(&pixel.to_le_bytes());
        }
        out
    }

    /// A smaller copy. Halves repeatedly with 2x2 averaging before the
    /// final bilinear step, so large reductions stay smooth.
    pub fn downscaled(&self, width: u32, height: u32) -> Bitmap {
        let mut current = self.clone();
        while current.width >= width.max(1) * 2 && current.height >= height.max(1) * 2 {
            current = current.halved();
        }
        current.resized(width, height)
    }

    fn halved(&self) -> Bitmap {
        let (width, height) = (self.width / 2, self.height / 2);
        let mut out = Bitmap::new(width, height);
        for y in 0..height {
            for x in 0..width {
                let at = |dx: u32, dy: u32| {
                    self.pixels[((2 * y + dy) * self.width + 2 * x + dx) as usize]
                };
                out.pixels[(y * width + x) as usize] = mix(
                    mix(at(0, 0), at(1, 0), 0.5),
                    mix(at(0, 1), at(1, 1), 0.5),
                    0.5,
                );
            }
        }
        out
    }

    fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.width as i32, self.height as i32)
    }

    fn clip(&self, clip: Rect) -> Rect {
        Rect::new(
            clip.left.max(0),
            clip.top.max(0),
            clip.right.min(self.width as i32),
            clip.bottom.min(self.height as i32),
        )
    }
}

/// Coverage values (0 = none, 255 = full) for a shape such as rendered text.
#[derive(Clone, Debug, Default)]
pub struct Mask {
    width: u32,
    height: u32,
    coverage: Vec<u8>,
}

impl Mask {
    pub fn new(width: u32, height: u32, coverage: Vec<u8>) -> Option<Self> {
        (coverage.len() == width as usize * height as usize).then_some(Self {
            width,
            height,
            coverage,
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }
}

/// One box-blur pass over `count` lines of `length` pixels. `step` is the
/// distance between neighbouring pixels in a line and `stride` between
/// lines, so the same code blurs rows and columns.
fn box_blur(
    src: &[u32],
    dst: &mut [u32],
    count: usize,
    length: usize,
    stride: usize,
    step: usize,
    radius: u32,
) {
    let r = radius as i64;
    let window = (2 * r + 1) as u32;
    for line in 0..count {
        let base = line * stride;
        let at = |i: i64| src[base + i.clamp(0, length as i64 - 1) as usize * step];
        let mut sums = [0u32; 4];
        for i in -r..=r {
            add(&mut sums, at(i), 1);
        }
        for i in 0..length as i64 {
            dst[base + i as usize * step] = sums
                .iter()
                .enumerate()
                .fold(0, |p, (k, &s)| p | ((s / window).min(255) << (24 - 8 * k)));
            add(&mut sums, at(i + r + 1), 1);
            add(&mut sums, at(i - r), -1);
        }
    }
}

fn add(sums: &mut [u32; 4], pixel: u32, sign: i32) {
    for (k, sum) in sums.iter_mut().enumerate() {
        let channel = (pixel >> (24 - 8 * k)) & 0xFF;
        *sum = (*sum as i32 + sign * channel as i32) as u32;
    }
}

/// Linear interpolation of two premultiplied pixels.
fn mix(a: u32, b: u32, t: f32) -> u32 {
    let weight = (t * 256.0) as u32;
    let channel = |shift: u32| {
        let (ca, cb) = ((a >> shift) & 0xFF, (b >> shift) & 0xFF);
        ((ca * (256 - weight) + cb * weight) >> 8) << shift
    };
    channel(24) | channel(16) | channel(8) | channel(0)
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
    fn a_shadow_is_black_soft_and_padded() {
        let mut b = Bitmap::new(20, 20);
        b.fill_rounded_rect(0.0, 0.0, 20.0, 20.0, 0.0, WHITE);
        let shadow = b.shadow(0.5, 2);
        assert_eq!((shadow.width(), shadow.height()), (28, 28));
        let centre = shadow.pixel(14, 14);
        assert_eq!(centre & 0x00FF_FFFF, 0, "colour channels stay black");
        assert!((120..=130).contains(&(centre >> 24)), "{centre:#x}");
        // Soft: fainter at the original edge than in the middle, nothing in
        // the far corner.
        assert!(shadow.pixel(4, 14) >> 24 < centre >> 24);
        assert_eq!(shadow.pixel(0, 0), 0);
    }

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
    fn draw_clipped_stays_inside_the_clip() {
        let mut dst = Bitmap::new(4, 4);
        let mut src = Bitmap::new(4, 4);
        src.fill_rounded_rect(0.0, 0.0, 4.0, 4.0, 0.0, WHITE);
        dst.draw_clipped(&src, 0, 0, Rect::new(0, 2, 4, 4));
        assert_eq!(dst.pixel(1, 1), 0);
        assert_eq!(dst.pixel(1, 2), 0xFFFF_FFFF);
    }

    #[test]
    fn masks_paint_by_coverage() {
        let mask = Mask::new(2, 1, vec![255, 0]).unwrap();
        let mut b = Bitmap::new(2, 1);
        b.draw_mask(&mask, 0, 0, WHITE, Rect::new(0, 0, 2, 1));
        assert_eq!(b.pixel(0, 0), 0xFFFF_FFFF);
        assert_eq!(b.pixel(1, 0), 0);
        assert!(Mask::new(2, 2, vec![0; 3]).is_none());
    }

    #[test]
    fn blur_spreads_but_preserves_flat_areas() {
        let mut flat = Bitmap::new(8, 8);
        flat.fill_rounded_rect(0.0, 0.0, 8.0, 8.0, 0.0, WHITE);
        flat.blur(2);
        assert!(flat.pixels().iter().all(|&p| p == 0xFFFF_FFFF));

        let mut dot = Bitmap::new(9, 9);
        dot.pixels[4 * 9 + 4] = 0xFFFF_FFFF;
        dot.blur(1);
        assert!(dot.pixel(4, 4) < 0xFFFF_FFFF);
        assert!(dot.pixel(3, 4) > 0);
    }

    #[test]
    fn resize_keeps_solid_colours() {
        let mut b = Bitmap::new(2, 2);
        b.fill_rounded_rect(0.0, 0.0, 2.0, 2.0, 0.0, WHITE);
        let big = b.resized(7, 5);
        assert_eq!((big.width(), big.height()), (7, 5));
        assert!(big.pixels().iter().all(|&p| p == 0xFFFF_FFFF));
    }

    #[test]
    fn darken_scales_colour_not_alpha() {
        let mut b = Bitmap::new(1, 1);
        b.fill_rounded_rect(0.0, 0.0, 1.0, 1.0, 0.0, WHITE);
        b.darken(0.5);
        assert_eq!(b.pixel(0, 0) >> 24, 0xFF);
        assert!((0x7E..=0x80).contains(&(b.pixel(0, 0) & 0xFF)));
    }

    #[test]
    fn shapes_cover_their_centres() {
        let mut b = Bitmap::new(20, 20);
        b.stroke_circle(10.0, 10.0, 6.0, 2.0, WHITE);
        assert_eq!(b.pixel(10, 10), 0);
        assert!(b.pixel(16, 10) >> 24 > 0xF0);
        let mut c = Bitmap::new(20, 20);
        c.fill_capsule((2.0, 10.0), (18.0, 10.0), 4.0, WHITE);
        assert_eq!(c.pixel(10, 10), 0xFFFF_FFFF);
        assert_eq!(c.pixel(10, 2), 0);
    }

    #[test]
    fn fade_rows_blends_towards_the_backdrop() {
        let mut b = Bitmap::new(1, 3);
        b.fill_rounded_rect(0.0, 0.0, 1.0, 3.0, 0.0, WHITE);
        b.fade_rows(None, Color::rgba(0, 0, 0, 255), 0, 3, 1.0, 0.0);
        assert_eq!(b.pixel(0, 0) & 0xFF, 0);
        assert!(b.pixel(0, 2) & 0xFF > 0x50);
    }

    #[test]
    fn draw_rounded_cuts_the_corners() {
        let mut src = Bitmap::new(20, 20);
        src.fill_rounded_rect(0.0, 0.0, 20.0, 20.0, 0.0, WHITE);
        let mut dst = Bitmap::new(20, 20);
        dst.draw_rounded(&src, 0, 0, 8.0);
        assert_eq!(dst.pixel(0, 0), 0);
        assert_eq!(dst.pixel(10, 10), 0xFFFF_FFFF);
        assert_eq!(dst.pixel(10, 0), 0xFFFF_FFFF);
    }

    #[test]
    fn rounded_outline_leaves_the_middle_empty() {
        let mut b = Bitmap::new(20, 20);
        b.stroke_rounded_rect(0.0, 0.0, 20.0, 20.0, 6.0, 1.0, WHITE);
        assert_eq!(b.pixel(10, 10), 0);
        assert_eq!(b.pixel(10, 0) >> 24, 0xFF);
        assert_eq!(b.pixel(0, 0), 0);
    }

    #[test]
    fn downscaled_keeps_solid_colours_and_size() {
        let mut b = Bitmap::new(64, 64);
        b.fill_rounded_rect(0.0, 0.0, 64.0, 64.0, 0.0, WHITE);
        let small = b.downscaled(28, 28);
        assert_eq!((small.width(), small.height()), (28, 28));
        assert!(small.pixels().iter().all(|&p| p >> 24 >= 0xFE));
    }

    #[test]
    fn bmp_has_header_and_pixels() {
        let bmp = Bitmap::new(3, 2).to_bmp();
        assert_eq!(&bmp[..2], b"BM");
        assert_eq!(bmp.len(), 54 + 3 * 2 * 4);
        assert_eq!(i32::from_le_bytes(bmp[22..26].try_into().unwrap()), -2);
    }

    #[test]
    fn from_pixels_rejects_wrong_length() {
        assert!(Bitmap::from_pixels(2, 2, vec![0; 3]).is_none());
    }
}
