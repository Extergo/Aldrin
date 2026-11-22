//! Text, rendered by GDI into coverage masks the CPU canvas can paint with.
//!
//! GDI draws white text on black into a private bitmap with grayscale
//! anti-aliasing; the brightness of each pixel is then its coverage. That
//! keeps all compositing in `render.rs`, in any colour, with correct alpha.

use windows::Win32::Foundation::COLORREF;
use windows::Win32::Foundation::{RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS,
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DEFAULT_PITCH,
    DIB_RGB_COLORS, DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE, DeleteDC, DeleteObject, DrawTextW,
    FW_NORMAL, GetTextExtentPoint32W, GetTextMetricsW, HDC, HFONT, OUT_DEFAULT_PRECIS,
    SelectObject, SetBkMode, SetTextColor, TEXTMETRICW, TRANSPARENT,
};
use windows::core::{PCWSTR, w};

use crate::render::Mask;

/// A font with a memory DC to measure and draw with. UI thread only.
pub struct Font {
    dc: HDC,
    font: HFONT,
    line_height: i32,
}

impl Font {
    /// The system UI face at `pixel_size` pixels per em.
    pub fn new(pixel_size: i32, weight: i32) -> Option<Self> {
        Self::with_face(w!("Segoe UI Variable Text"), pixel_size, weight)
    }

    /// The icon font Windows 11 draws its own taskbar with; each icon is
    /// one character (see `menubar::status`).
    pub fn icons(pixel_size: i32) -> Option<Self> {
        Self::with_face(w!("Segoe Fluent Icons"), pixel_size, FW_NORMAL.0 as i32)
    }

    fn with_face(face: PCWSTR, pixel_size: i32, weight: i32) -> Option<Self> {
        // SAFETY: the DC and font are created here and owned by the value,
        // which deletes them on drop. GDI substitutes a similar face if the
        // named one is missing.
        unsafe {
            let font = CreateFontW(
                -pixel_size.max(1),
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                ANTIALIASED_QUALITY,
                DEFAULT_PITCH.0 as u32,
                face,
            );
            if font.is_invalid() {
                return None;
            }
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                let _ = DeleteObject(font.into());
                return None;
            }
            SelectObject(dc, font.into());
            let mut metrics = TEXTMETRICW::default();
            let _ = GetTextMetricsW(dc, &mut metrics);
            Some(Self {
                dc,
                font,
                line_height: metrics.tmHeight.max(pixel_size),
            })
        }
    }

    pub fn regular(pixel_size: i32) -> Option<Self> {
        Self::new(pixel_size, FW_NORMAL.0 as i32)
    }

    /// The height of one line, which is every mask's height.
    pub fn line_height(&self) -> i32 {
        self.line_height
    }

    /// The width `text` would take on one line.
    pub fn measure(&self, text: &str) -> i32 {
        let text: Vec<u16> = text.encode_utf16().collect();
        let mut size = SIZE::default();
        // SAFETY: the DC has our font selected; the slice and out-pointer
        // are live for the call.
        let _ = unsafe { GetTextExtentPoint32W(self.dc, &text, &mut size) };
        size.cx
    }

    /// Renders one line of `text`, cut with an ellipsis if it is wider than
    /// `max_width`.
    pub fn render(&self, text: &str, max_width: i32) -> Mask {
        let width = self.measure(text).clamp(1, max_width.max(1));
        let height = self.line_height;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut utf16: Vec<u16> = text.encode_utf16().collect();
        let pixel_count = width as usize * height as usize;
        // SAFETY: the DIB section is `width` x `height` 32-bit pixels and is
        // only read within that size, after GDI has finished drawing
        // (GdiFlush is implied by reading after DrawText returns on this
        // thread). The section is deselected and deleted before returning.
        let coverage = unsafe {
            let mut bits = std::ptr::null_mut();
            let Ok(section) =
                CreateDIBSection(Some(self.dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                return Mask::default();
            };
            std::ptr::write_bytes(bits.cast::<u32>(), 0, pixel_count);
            let previous = SelectObject(self.dc, section.into());
            SetBkMode(self.dc, TRANSPARENT);
            SetTextColor(self.dc, COLORREF(0x00FF_FFFF));
            let mut rect = RECT {
                left: 0,
                top: 0,
                right: width,
                bottom: height,
            };
            DrawTextW(
                self.dc,
                &mut utf16,
                &mut rect,
                DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
            let _ = windows::Win32::Graphics::Gdi::GdiFlush();
            let pixels = std::slice::from_raw_parts(bits.cast::<u32>(), pixel_count);
            let coverage: Vec<u8> = pixels.iter().map(|p| ((p >> 8) & 0xFF) as u8).collect();
            SelectObject(self.dc, previous);
            let _ = DeleteObject(section.into());
            coverage
        };
        Mask::new(width as u32, height as u32, coverage).unwrap_or_default()
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        // SAFETY: both handles were created by `new` and are deleted once.
        // The DC goes first so the font is no longer selected into it.
        unsafe {
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.font.into());
        }
    }
}
