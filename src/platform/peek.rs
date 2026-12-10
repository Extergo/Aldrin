//! The window picker above a stacked dock icon: a live thumbnail and the
//! title of each of an app's windows, on the same frosted glass as the Apps
//! window, in a panel that never takes the keyboard from the window you are
//! in.
//!
//! The panel is drawn with Andril's own renderer (anti-aliased text, glass
//! made from what is on screen behind it) and the thumbnails by the
//! compositor on top. It stays an ordinary window rather than a layered one
//! because that is what the compositor's thumbnails reliably draw into;
//! Windows 11 rounds its corners and gives it its shadow.
//!
//! When it opens and where its cards go is decided in `dock::peek`; this
//! draws it and reports the chosen window to the dock as
//! [`Event::OverviewSelected`](super::window::Event::OverviewSelected).

use std::cell::RefCell;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, DIB_RGB_COLORS, EndPaint, HDC,
    InvalidateRect, PAINTSTRUCT, SetDIBitsToDevice,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, IDC_HAND, LoadCursorW,
    MA_NOACTIVATE, RegisterClassW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SetWindowPos, ShowWindow, WM_ERASEBKGND, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_PAINT, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{Error, Result, w};

use super::overview::Thumbnail;
use super::text::Font;
use super::window::Window;
use crate::dock::peek::PanelLayout;
use crate::geometry::{Point, Rect, Size};
use crate::menu::{AppWindow, label};
use crate::render::{Bitmap, Color};

// Text as in the Apps window (launcher::view): regular weight, 12 px
// labels at 90% white, secondary text dimmer and smaller.
const TITLE: Color = Color::rgba(255, 255, 255, 230);
const NOTE: Color = Color::rgba(255, 255, 255, 150);
const TITLE_SIZE: f32 = 12.0;
const NOTE_SIZE: f32 = 11.0;
/// Below this height (logical pixels) a minimised window's picture is only
/// its minimised title bar, not worth showing.
const MIN_PICTURE: f32 = 60.0;
/// The well each thumbnail sits in; shows around windows of other shapes.
const WELL: Color = Color::rgba(0, 0, 0, 64);
const HOVER: Color = Color::rgba(255, 255, 255, 30);
const HOVER_RIM: Color = Color::rgba(255, 255, 255, 46);

thread_local! {
    static PEEK: RefCell<Option<Peek>> = const { RefCell::new(None) };
}

struct Peek {
    window: HWND,
    dock: Window,
    /// On screen.
    panel: Rect,
    windows: Vec<AppWindow>,
    /// Card and thumbnail area, relative to the panel, one per window.
    cards: Vec<(Rect, Rect)>,
    /// Kept alive while the panel is up; dropping one unregisters it.
    _thumbnails: Vec<Option<Thumbnail>>,
    /// Which cards have a picture; the others say "Minimised".
    previews: Vec<bool>,
    hovered: Option<usize>,
    scale: f32,
    /// What was on screen behind the panel, for the glass.
    behind: Option<Bitmap>,
    title_font: Option<Font>,
    note_font: Option<Font>,
    /// The last frame drawn, redrawn when the hovered card changes.
    frame: Option<Bitmap>,
}

/// Opens the picker for `windows` (most recent first), replacing any open
/// one. Shows as many as `layout` has cards for.
pub fn show(mut windows: Vec<AppWindow>, layout: PanelLayout, scale: f32, dock: Window) {
    close();
    windows.truncate(layout.cards.len());
    if windows.is_empty() {
        return;
    }
    // Copied before the panel exists, or it would copy itself.
    let behind = super::drawer::capture(layout.panel);
    let window = match create(layout.panel) {
        Ok(window) => window,
        Err(error) => {
            log::warn!("could not open the window picker: {error}");
            return;
        }
    };
    // Windows keeps a minimised window's last picture, which is what its
    // own taskbar previews show; use it too, unless all it has is the small
    // minimised title bar.
    let thumbnails: Vec<Option<Thumbnail>> = windows
        .iter()
        .zip(&layout.cards)
        .map(|(source, (_, thumb))| {
            Thumbnail::new(window, source.id, *thumb).filter(|thumbnail| {
                !source.minimized
                    || thumbnail
                        .source_size()
                        .is_some_and(|(_, height)| height as f32 >= MIN_PICTURE * scale)
            })
        })
        .collect();
    for (source, thumbnail) in windows.iter().zip(&thumbnails) {
        if source.minimized {
            log::info!(
                "window picker: minimised {:?} {}",
                label(&source.title),
                match thumbnail.as_ref().and_then(Thumbnail::source_size) {
                    Some((w, h)) => format!("shows its last picture ({w}x{h})"),
                    None => "has no picture".into(),
                }
            );
        }
    }
    let previews = thumbnails.iter().map(Option::is_some).collect();
    let px = |v: f32| (v * scale).round() as i32;
    PEEK.with(|peek| {
        peek.replace(Some(Peek {
            window,
            dock,
            panel: layout.panel,
            windows,
            cards: layout.cards,
            _thumbnails: thumbnails,
            previews,
            hovered: None,
            scale,
            behind,
            title_font: Font::regular(px(TITLE_SIZE)),
            note_font: Font::regular(px(NOTE_SIZE)),
            frame: None,
        }))
    });
    // SAFETY: shows our own window without activating it, above the dock.
    unsafe {
        let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
        let _ = SetWindowPos(
            window,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

/// Closes the picker if it is open.
pub fn close() {
    // Take the state out first: destroying the window sends it messages.
    if let Some(peek) = PEEK.with(|peek| peek.borrow_mut().take()) {
        let window = peek.window;
        drop(peek);
        // SAFETY: destroys our own window.
        let _ = unsafe { DestroyWindow(window) };
    }
}

/// Where the picker is on screen, if it is open.
pub fn bounds() -> Option<Rect> {
    PEEK.with(|peek| peek.borrow().as_ref().map(|p| p.panel))
}

fn create(bounds: Rect) -> Result<HWND> {
    let class = w!("AndrilWindowPicker");
    // SAFETY: registers a process-local class and creates a popup on the
    // dock thread; every pointer outlives the call that reads it.
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        let registration = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_HAND)?,
            lpszClassName: class,
            ..Default::default()
        };
        if RegisterClassW(&registration) == 0 {
            let error = Error::from_thread();
            if error.code() != windows::Win32::Foundation::ERROR_CLASS_ALREADY_EXISTS.to_hresult() {
                return Err(error);
            }
        }
        let window = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            class,
            w!("Windows"),
            WS_POPUP,
            bounds.left,
            bounds.top,
            bounds.width(),
            bounds.height(),
            None,
            None,
            Some(instance),
            None,
        )?;
        // Windows 11 rounds the corners and adds its own soft shadow.
        let round = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            window,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const round).cast(),
            size_of_val(&round) as u32,
        );
        Ok(window)
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        // Clicking a card must not take focus from the user's window.
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        // Every pixel is painted in WM_PAINT; erasing first would flicker.
        WM_ERASEBKGND => return LRESULT(1),
        _ => {}
    }
    let point = || Point::new(lparam.0 as i16 as i32, (lparam.0 >> 16) as i16 as i32);
    let handled = PEEK.with(|peek| {
        let Ok(mut peek) = peek.try_borrow_mut() else {
            return false;
        };
        let Some(state) = peek.as_mut().filter(|state| state.window == window) else {
            return false;
        };
        match message {
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                // SAFETY: paints this window, pairing BeginPaint with EndPaint.
                unsafe {
                    let dc = BeginPaint(window, &mut paint);
                    state.paint(dc);
                    let _ = EndPaint(window, &paint);
                }
                true
            }
            WM_MOUSEMOVE => {
                let hovered = state.card_at(point());
                if hovered != state.hovered {
                    state.hovered = hovered;
                    state.frame = None;
                    // SAFETY: invalidates our own window.
                    let _ = unsafe { InvalidateRect(Some(window), None, false) };
                }
                true
            }
            WM_LBUTTONUP => {
                if let Some(index) = state.card_at(point()) {
                    state.dock.select_from_overview(state.windows[index].id);
                }
                true
            }
            _ => false,
        }
    });
    if handled {
        return LRESULT(0);
    }
    // SAFETY: forwards the arguments unchanged.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

impl Peek {
    fn card_at(&self, point: Point) -> Option<usize> {
        self.cards.iter().position(|(card, _)| card.contains(point))
    }

    fn paint(&mut self, dc: HDC) {
        if self.frame.is_none() {
            self.frame = Some(self.render());
        }
        if let Some(frame) = &self.frame {
            blit(dc, frame);
        }
    }

    fn render(&self) -> Bitmap {
        render(
            Size {
                width: self.panel.width(),
                height: self.panel.height(),
            },
            &self.windows,
            &self.previews,
            &self.cards,
            self.hovered,
            self.scale,
            self.behind.as_ref(),
            self.title_font.as_ref(),
            self.note_font.as_ref(),
        )
    }
}

/// The whole panel: glass, then each card's well, highlight and title. The
/// compositor draws the thumbnails over the wells.
#[allow(clippy::too_many_arguments)]
fn render(
    size: Size,
    windows: &[AppWindow],
    previews: &[bool],
    cards: &[(Rect, Rect)],
    hovered: Option<usize>,
    s: f32,
    behind: Option<&Bitmap>,
    title_font: Option<&Font>,
    note_font: Option<&Font>,
) -> Bitmap {
    // The window is the panel; Windows rounds the corners, so the glass
    // itself is square.
    let bounds = Rect::new(0, 0, size.width, size.height);
    let mut canvas = crate::glass::glass(size, bounds, 0.0, s, behind);
    for (index, ((window, (card, thumb)), preview)) in
        windows.iter().zip(cards).zip(previews).enumerate()
    {
        let (cx, cy, cw, ch) = (
            card.left as f32,
            card.top as f32,
            card.width() as f32,
            card.height() as f32,
        );
        if hovered == Some(index) {
            canvas.fill_rounded_rect(cx, cy, cw, ch, 9.0 * s, HOVER);
            canvas.stroke_rounded_rect(cx, cy, cw, ch, 9.0 * s, s.max(1.0), HOVER_RIM);
        }
        canvas.fill_rounded_rect(
            thumb.left as f32,
            thumb.top as f32,
            thumb.width() as f32,
            thumb.height() as f32,
            6.0 * s,
            WELL,
        );
        if window.minimized
            && !preview
            && let Some(font) = note_font
        {
            draw_centred(&mut canvas, font, "Minimised", *thumb, NOTE, bounds);
        }
        if let Some(font) = title_font {
            let pad = (8.0 * s).round() as i32;
            let line = Rect::new(card.left + pad, thumb.bottom, card.right - pad, card.bottom);
            draw_centred(
                &mut canvas,
                font,
                &label(&window.title),
                line,
                TITLE,
                bounds,
            );
        }
    }
    canvas
}

/// One line of text centred in `area`, cut with an ellipsis if too wide.
fn draw_centred(
    canvas: &mut Bitmap,
    font: &Font,
    text: &str,
    area: Rect,
    color: Color,
    clip: Rect,
) {
    let mask = font.render(text, area.width());
    let x = area.left + (area.width() - mask.width() as i32) / 2;
    let y = area.top + (area.height() - font.line_height()) / 2;
    canvas.draw_mask(&mask, x, y, color, clip);
}

/// Copies a finished frame to the window. The glass is opaque, so the
/// premultiplied pixels are plain colours here.
fn blit(dc: HDC, frame: &Bitmap) {
    let (width, height) = (frame.width() as i32, frame.height() as i32);
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            // Negative: rows run top-down, like `Bitmap`.
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: the pixel buffer holds width * height 32-bit pixels, as the
    // header says, and outlives the call.
    unsafe {
        SetDIBitsToDevice(
            dc,
            0,
            0,
            width as u32,
            height as u32,
            0,
            0,
            0,
            height as u32,
            frame.pixels().as_ptr().cast(),
            &info,
            DIB_RGB_COLORS,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::WindowId;

    /// Writes the picker, glass made from the real screen, to
    /// target/window-picker-preview.bmp. Grey boxes stand in for the
    /// compositor's thumbnails.
    #[test]
    #[ignore = "writes a preview image"]
    fn preview_picker() {
        let scale = 1.25;
        let icon = Rect::new(900, 1300, 960, 1360);
        let layout = crate::dock::peek::layout(3, icon, 1290, Rect::new(0, 0, 2752, 1400), scale);
        let size = Size {
            width: layout.panel.width(),
            height: layout.panel.height(),
        };
        let behind =
            super::super::drawer::capture(Rect::new(300, 200, 300 + size.width, 200 + size.height));
        let windows: Vec<AppWindow> = [
            ("Andril/README.md at main - Google Chrome", false),
            ("Releases - Rust Programming Language", false),
            ("Inbox (3) - Gmail", true),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (title, minimized))| AppWindow {
            id: WindowId::from_raw(i as isize + 1),
            title: title.into(),
            minimized,
        })
        .collect();
        let px = |v: f32| (v * scale).round() as i32;
        let mut frame = render(
            size,
            &windows,
            &[true, true, false],
            &layout.cards,
            Some(1),
            scale,
            behind.as_ref(),
            Font::regular(px(TITLE_SIZE)).as_ref(),
            Font::regular(px(NOTE_SIZE)).as_ref(),
        );
        for (window, (_, thumb)) in windows.iter().zip(&layout.cards) {
            if !window.minimized {
                let inset = px(14.0) as f32;
                frame.fill_rounded_rect(
                    thumb.left as f32 + inset,
                    thumb.top as f32 + inset / 2.0,
                    thumb.width() as f32 - 2.0 * inset,
                    thumb.height() as f32 - inset,
                    2.0,
                    Color::rgba(200, 200, 205, 255),
                );
            }
        }
        std::fs::write("target/window-picker-preview.bmp", frame.to_bmp()).unwrap();
    }
}
