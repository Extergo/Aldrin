//! The app drawer's window: full screen, keyboard-focused, faded in and out
//! as a whole by the compositor.
//!
//! Like the dock window, it reports input as [`Event`]s through the one
//! handler and draws whatever finished bitmap it is given. It decides
//! nothing.

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, DIB_RGB_COLORS, EndPaint, GetDC,
    InvalidateRect, PAINTSTRUCT, ReleaseDC, SetDIBitsToDevice,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetWindowThreadProcessId, HWND_TOPMOST, IDC_ARROW, LWA_ALPHA,
    LoadCursorW, RegisterClassExW, SW_HIDE, SWP_SHOWWINDOW, SetForegroundWindow,
    SetLayeredWindowAttributes, SetWindowPos, ShowWindow, WM_ACTIVATE, WM_CHAR, WM_CLOSE,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONUP, WM_SYSKEYDOWN,
    WNDCLASSEXW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{Error, Result, w};

use super::window::{Event, dispatch};
use crate::geometry::{Point, Rect};
use crate::render::Bitmap;

const CLASS_NAME: windows::core::PCWSTR = w!("AndrilDrawer");

/// What happened in the drawer window.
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
    /// The window needs its contents; reply with [`Drawer::present`].
    Paint,
}

/// A handle to the drawer window. Cheap to copy.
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
            // Layered for whole-window fades. Tool window: no Alt+Tab entry.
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
            SetLayeredWindowAttributes(window, COLORREF(0), 0, LWA_ALPHA)?;
            Ok(Self(window))
        }
    }

    /// Covers `bounds`, fully transparent, and takes the keyboard.
    pub fn show(&self, bounds: Rect) {
        self.set_opacity(0.0);
        // SAFETY: places, shows and activates our own window. The process
        // has just received the user's click, so it may take the foreground.
        unsafe {
            let _ = SetWindowPos(
                self.0,
                Some(HWND_TOPMOST),
                bounds.left,
                bounds.top,
                bounds.width(),
                bounds.height(),
                SWP_SHOWWINDOW,
            );
            let _ = SetForegroundWindow(self.0);
        }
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

    /// 0.0 is invisible, 1.0 opaque.
    pub fn set_opacity(&self, opacity: f32) {
        let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
        // SAFETY: sets an attribute of our own layered window.
        let _ = unsafe { SetLayeredWindowAttributes(self.0, COLORREF(0), alpha, LWA_ALPHA) };
    }

    /// Asks for a [`Input::Paint`] once pending input has been handled.
    pub fn invalidate(&self) {
        // SAFETY: invalidates our own window's client area.
        let _ = unsafe { InvalidateRect(Some(self.0), None, false) };
    }

    /// Draws `bitmap` at the window's top-left. Its alpha is ignored; the
    /// drawer is opaque apart from its fades.
    pub fn present(&self, bitmap: &Bitmap) {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: bitmap.width() as i32,
                biHeight: -(bitmap.height() as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: the header describes exactly the bitmap's pixel buffer,
        // which outlives the call; the DC is released afterwards.
        unsafe {
            let dc = GetDC(Some(self.0));
            SetDIBitsToDevice(
                dc,
                0,
                0,
                bitmap.width(),
                bitmap.height(),
                0,
                0,
                0,
                bitmap.height(),
                bitmap.pixels().as_ptr().cast(),
                &info,
                DIB_RGB_COLORS,
            );
            ReleaseDC(Some(self.0), dc);
        }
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
        WM_PAINT => {
            dispatch(Event::Drawer(Input::Paint));
            let mut paint = PAINTSTRUCT::default();
            // SAFETY: validates the update region; drawing already happened
            // in `present`.
            unsafe {
                BeginPaint(window, &mut paint);
                let _ = EndPaint(window, &paint);
            }
            return LRESULT(0);
        }
        WM_ERASEBKGND => return LRESULT(1),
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
            // Never destroyed: the drawer lives as long as the program.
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
