//! The window the menu bar's panels drop down in: Control Center, Sound,
//! Wi-Fi, Battery and the calendar.
//!
//! It takes the keyboard while open, so that clicking anywhere else (which
//! moves the keyboard elsewhere) closes it, as menus close on macOS. The
//! pointer is captured while a button is held, so a slider keeps following
//! a drag that strays outside the panel. Input is reported as [`Event`]s.

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetWindowThreadProcessId, HWND_TOPMOST, IDC_ARROW,
    LoadCursorW, RegisterClassExW, SW_HIDE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    SetForegroundWindow, SetWindowPos, ShowWindow, WM_ACTIVATE, WM_CLOSE, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{Error, Result, w};

use super::window::{Event, dispatch, update_layered};
use crate::geometry::Point;
use crate::render::Bitmap;

const CLASS_NAME: windows::core::PCWSTR = w!("AndrilPanel");
/// Sent once the pointer leaves, after asking with TrackMouseEvent.
const WM_MOUSELEAVE: u32 = 0x02A3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    /// The left button went down, in window pixels.
    Press(Point),
    /// The pointer moved over the window, or anywhere while pressed.
    Move(Point),
    Release(Point),
    /// The pointer left the window.
    Leave,
    /// A key went down: its virtual-key code.
    Key(u16),
    /// The keyboard went elsewhere. `to_own_window` is true when it went
    /// to another Andril window, such as a menu it opened.
    Deactivated {
        to_own_window: bool,
    },
}

pub struct PanelWindow(HWND);

impl PanelWindow {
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
            let window = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                CLASS_NAME,
                w!("Control Center"),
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

    pub fn present(&self, bitmap: &Bitmap, origin: Point) {
        if let Err(error) = update_layered(self.0, bitmap, origin, 1.0) {
            log::warn!("could not draw the panel: {error}");
        }
    }

    /// Shows the window above everything and gives it the keyboard.
    pub fn show(&self) {
        // SAFETY: restacks and shows our own window.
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
        // Windows lets the process that sent the latest input take the
        // foreground; see `Drawer::show`.
        super::keyboard::send_mask();
        // SAFETY: activates our own window.
        let _ = unsafe { SetForegroundWindow(self.0) };
    }

    pub fn hide(&self) {
        // SAFETY: hides our own window.
        let _ = unsafe { ShowWindow(self.0, SW_HIDE) };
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
        WM_LBUTTONDOWN => {
            // SAFETY: captures the pointer for our own window until release.
            unsafe { SetCapture(window) };
            Some(Input::Press(point()))
        }
        WM_LBUTTONUP => {
            // SAFETY: releases this thread's capture.
            let _ = unsafe { ReleaseCapture() };
            Some(Input::Release(point()))
        }
        WM_MOUSEMOVE => {
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: window,
                dwHoverTime: 0,
            };
            // SAFETY: asks for one WM_MOUSELEAVE on our own window.
            let _ = unsafe { TrackMouseEvent(&mut track) };
            Some(Input::Move(point()))
        }
        WM_MOUSELEAVE => Some(Input::Leave),
        WM_KEYDOWN => Some(Input::Key(wparam.0 as u16)),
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
            dispatch(Event::Panel(Input::Key(0x1B)));
            // Never destroyed: the window lives as long as the program.
            return LRESULT(0);
        }
        _ => None,
    };
    if let Some(input) = input {
        dispatch(Event::Panel(input));
    }
    // SAFETY: forwards the message unchanged.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}
