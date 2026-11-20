//! The Apps window: a floating, keyboard-focused panel with per-pixel alpha
//! (rounded corners and a soft shadow), faded in and out as a whole.
//!
//! Like the dock window, it reports input as [`Event`]s through the one
//! handler and shows whatever finished bitmap it is given. It decides
//! nothing.

use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, BitBlt,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, ReleaseDC,
    SRCCOPY, SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetForegroundWindow, GetWindowThreadProcessId, HWND_TOPMOST,
    IDC_ARROW, LoadCursorW, PostMessageW, RegisterClassExW, SW_HIDE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos, ShowWindow, ULW_ALPHA, UpdateLayeredWindow,
    WM_ACTIVATE, WM_APP, WM_CHAR, WM_CLOSE, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEWHEEL, WM_RBUTTONUP,
    WM_SYSKEYDOWN, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{Error, Result, w};

use super::window::{Event, dispatch};
use crate::geometry::{Point, Rect};
use crate::render::Bitmap;

const CLASS_NAME: windows::core::PCWSTR = w!("AndrilDrawer");
const PAINT_REQUEST: u32 = WM_APP + 1;

/// A repaint has been requested and not yet delivered, so further requests
/// can be dropped: one paint covers them all.
static PAINT_PENDING: AtomicBool = AtomicBool::new(false);

/// What happened in the Apps window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    /// A printable character was typed.
    Char(char),
    /// A key went down. `code` is the Windows virtual-key code.
    Key {
        code: u16,
        control: bool,
        shift: bool,
    },
    /// Left click, in window pixels.
    Click(Point),
    /// Right click, in window pixels.
    ContextMenu(Point),
    /// Wheel or touchpad scroll; positive is away from the user (content
    /// moves down). 120 is one notch.
    Wheel(i32),
    /// The window lost the foreground. `to_own_window` is true when focus
    /// went to another Andril window, such as a menu it opened.
    Deactivated { to_own_window: bool },
    /// Alt+F4 or another close request.
    CloseRequested,
    /// Time to draw: reply with [`Drawer::present`].
    Paint,
}

/// A handle to the Apps window. Cheap to copy.
#[derive(Clone, Copy)]
pub struct Drawer(HWND);

impl Drawer {
    pub fn create() -> Result<Self> {
        // SAFETY: standard class registration and creation; the class and
        // its strings outlive the calls that read them.
        unsafe {
            let instance = GetModuleHandleW(None)?.into();
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(window_procedure),
                hInstance: instance,
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: CLASS_NAME,
                ..Default::default()
            };
            if RegisterClassExW(&class) == 0 {
                return Err(Error::from_thread());
            }
            // Layered: per-pixel alpha. Tool window: no Alt+Tab entry.
            let window = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                CLASS_NAME,
                w!("Apps"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            )?;
            Ok(Self(window))
        }
    }

    /// Shows the window above everything and gives it the keyboard. Call
    /// [`present`](Self::present) first so it has contents.
    pub fn show(&self) {
        // SAFETY: restacks, shows and activates our own window. The process
        // has just received the user's click, so it may take the foreground.
        unsafe {
            let _ = SetWindowPos(
                self.0,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
            );
        }
        // Opened from a shortcut, the user's key press went to another
        // program. Windows lets the process that sent the latest input take
        // the foreground, so send a meaningless key first.
        super::keyboard::send_mask();
        // SAFETY: activates our own window.
        unsafe {
            let _ = SetForegroundWindow(self.0);
        }
    }

    /// Whether this window has the keyboard.
    pub fn has_focus(&self) -> bool {
        // SAFETY: takes no arguments.
        unsafe { GetForegroundWindow() == self.0 }
    }

    /// Takes the keyboard back, for example after a menu closes.
    pub fn focus(&self) {
        // SAFETY: activates our own window.
        let _ = unsafe { SetForegroundWindow(self.0) };
    }

    pub fn hide(&self) {
        // SAFETY: hides our own window.
        let _ = unsafe { ShowWindow(self.0, SW_HIDE) };
    }

    /// Asks for an [`Input::Paint`] once the input already queued has been
    /// handled. Repeated requests before then cost nothing.
    pub fn invalidate(&self) {
        if !PAINT_PENDING.swap(true, Ordering::Relaxed) {
            // SAFETY: posts a message with no pointers to our own window.
            let _ = unsafe { PostMessageW(Some(self.0), PAINT_REQUEST, WPARAM(0), LPARAM(0)) };
        }
    }

    /// Replaces the window's contents (premultiplied alpha), puts its
    /// top-left at `origin`, and sets its overall opacity (0.0 to 1.0).
    pub fn present(&self, bitmap: &Bitmap, origin: Point, opacity: f32) {
        let (width, height) = (bitmap.width() as i32, bitmap.height() as i32);
        let info = dib_header(width, height);
        let blend = blend(opacity);
        // SAFETY: the DIB section has exactly the bitmap's dimensions, so
        // copying `pixels().len()` u32s fits. Every GDI object created here
        // is released before returning.
        unsafe {
            let screen = GetDC(None);
            let memory = CreateCompatibleDC(Some(screen));
            let mut bits = std::ptr::null_mut();
            if let Ok(section) =
                CreateDIBSection(Some(memory), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            {
                std::ptr::copy_nonoverlapping(
                    bitmap.pixels().as_ptr(),
                    bits.cast::<u32>(),
                    bitmap.pixels().len(),
                );
                let previous = SelectObject(memory, section.into());
                if let Err(error) = UpdateLayeredWindow(
                    self.0,
                    Some(screen),
                    Some(&POINT {
                        x: origin.x,
                        y: origin.y,
                    }),
                    Some(&SIZE {
                        cx: width,
                        cy: height,
                    }),
                    Some(memory),
                    Some(&POINT::default()),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                ) {
                    log::warn!("could not draw the Apps window: {error}");
                }
                SelectObject(memory, previous);
                let _ = DeleteObject(section.into());
            }
            let _ = DeleteDC(memory);
            ReleaseDC(None, screen);
        }
    }

    /// Changes only the overall opacity, keeping the contents.
    pub fn set_opacity(&self, opacity: f32) {
        let blend = blend(opacity);
        // SAFETY: with no source DC, UpdateLayeredWindow keeps the current
        // contents, position and size and applies only the blend.
        let _ = unsafe {
            UpdateLayeredWindow(
                self.0,
                None,
                None,
                None,
                None,
                None,
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
        };
    }
}

/// Copies what is on screen inside `area`, for the panel's frosted glass.
/// Call it while the Apps window is hidden, or it would copy itself.
pub fn capture(area: Rect) -> Option<Bitmap> {
    let (width, height) = (area.width(), area.height());
    if width <= 0 || height <= 0 {
        return None;
    }
    let info = dib_header(width, height);
    // SAFETY: the DIB section is `width` x `height` 32-bit pixels and is
    // read only within that size, after BitBlt has returned. Every GDI
    // object created here is released before returning.
    unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let mut bits = std::ptr::null_mut();
        let pixels = CreateDIBSection(Some(memory), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            .ok()
            .and_then(|section| {
                let previous = SelectObject(memory, section.into());
                let copied = BitBlt(
                    memory,
                    0,
                    0,
                    width,
                    height,
                    Some(screen),
                    area.left,
                    area.top,
                    SRCCOPY,
                )
                .is_ok();
                let pixels = copied.then(|| {
                    std::slice::from_raw_parts(bits.cast::<u32>(), (width * height) as usize)
                        .to_vec()
                });
                SelectObject(memory, previous);
                let _ = DeleteObject(section.into());
                pixels
            });
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        // Screen pixels carry no alpha; `from_pixels` makes them opaque.
        Bitmap::from_pixels(width as u32, height as u32, pixels?)
    }
}

fn dib_header(width: i32, height: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            // Negative height: rows are top-down, like `Bitmap`.
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn blend(opacity: f32) -> BLENDFUNCTION {
    BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        SourceConstantAlpha: (opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
        AlphaFormat: AC_SRC_ALPHA as u8,
        ..Default::default()
    }
}

unsafe extern "system" fn window_procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let point = || Point::new(lparam.0 as i16 as i32, (lparam.0 >> 16) as i16 as i32);
    let input = match message {
        PAINT_REQUEST => {
            PAINT_PENDING.store(false, Ordering::Relaxed);
            Some(Input::Paint)
        }
        WM_CHAR => char::from_u32(wparam.0 as u32)
            .filter(|c| !c.is_control())
            .map(Input::Char),
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            // SAFETY: reads this thread's keyboard state.
            let down = |key: u16| unsafe { GetKeyState(key as i32) } < 0;
            Some(Input::Key {
                code: wparam.0 as u16,
                control: down(VK_CONTROL.0),
                shift: down(VK_SHIFT.0),
            })
        }
        WM_LBUTTONUP => Some(Input::Click(point())),
        WM_RBUTTONUP => Some(Input::ContextMenu(point())),
        WM_MOUSEWHEEL => Some(Input::Wheel((wparam.0 >> 16) as u16 as i16 as i32)),
        WM_ACTIVATE if wparam.0 & 0xFFFF == 0 => {
            let other = HWND(lparam.0 as *mut core::ffi::c_void);
            let mut process = 0;
            if !other.is_invalid() {
                // SAFETY: reads the owning process of a window handle.
                unsafe { GetWindowThreadProcessId(other, Some(&mut process)) };
            }
            Some(Input::Deactivated {
                to_own_window: process == std::process::id(),
            })
        }
        WM_CLOSE => {
            dispatch(Event::Drawer(Input::CloseRequested));
            // Never destroyed: the window lives as long as the program.
            return LRESULT(0);
        }
        _ => None,
    };
    if let Some(input) = input {
        dispatch(Event::Drawer(input));
    }
    // SAFETY: forwards the message unchanged.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}
