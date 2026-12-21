//! Everything that talks to Windows.
//!
//! This is the only module tree where `unsafe` is permitted (it is denied
//! crate-wide in Cargo.toml and re-allowed on this module in main.rs). The
//! rule that keeps the rest of the code base simple:
//!
//! * functions exported from here are safe to call and take/return plain
//!   Rust types, never raw handles;
//! * decisions live outside. This layer reports facts and carries out
//!   requests; which windows count as apps, when the dock shows, and where
//!   things go are decided in `apps` and `dock`.

pub mod agent;
pub mod autostart;
pub mod catalog;
pub mod drawer;
pub mod icon;
pub mod keyboard;
pub mod menubar;
pub mod monitor;
pub mod overview;
pub mod panel;
pub mod peek;
mod popup;
pub mod press;
pub mod process;
pub mod session;
pub mod shell;
pub mod status;
pub mod system;
pub mod taskbar;
pub mod text;
pub mod toplevel;
pub mod tray;
pub mod window;

use windows::Win32::Foundation::{HWND, RECT};

use crate::apps::WindowId;
use crate::geometry::Rect;

impl From<RECT> for Rect {
    fn from(r: RECT) -> Self {
        Rect::new(r.left, r.top, r.right, r.bottom)
    }
}

fn hwnd(id: WindowId) -> HWND {
    HWND(id.raw() as *mut core::ffi::c_void)
}

fn window_id(hwnd: HWND) -> WindowId {
    WindowId::from_raw(hwnd.0 as isize)
}

/// The window class name, or an empty string if the window is gone.
fn class_name(hwnd: HWND) -> String {
    let mut buffer = [0u16; 256];
    // SAFETY: the buffer is valid for its whole length; a stale handle just
    // makes the call return 0.
    let len = unsafe { windows::Win32::UI::WindowsAndMessaging::GetClassNameW(hwnd, &mut buffer) };
    String::from_utf16_lossy(&buffer[..len.max(0) as usize])
}
