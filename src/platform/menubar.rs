//! The menu bar's window: a strip across the top of the screen.
//!
//! When it is always shown it registers as an *app bar*, the documented
//! way for a desktop toolbar to reserve screen space, so maximised windows
//! stop below it as they do below the macOS menu bar. Windows then also
//! says when a full-screen app takes over, so the bar can get out of the
//! way. Like the other windows here, it reports input as [`Event`]s and
//! shows whatever finished bitmap it is given.

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, ABN_FULLSCREENAPP, ABN_POSCHANGED,
    APPBARDATA, SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, HWND_TOPMOST, IDC_ARROW, LoadCursorW, RegisterClassExW,
    SW_HIDE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetWindowPos,
    ShowWindow, WM_APP, WM_LBUTTONDOWN, WM_RBUTTONDOWN, WNDCLASSEXW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{Error, Result, w};

use super::window::{Event, dispatch, update_layered};
use crate::geometry::{Point, Rect};
use crate::render::Bitmap;

const CLASS_NAME: windows::core::PCWSTR = w!("AndrilMenuBar");
/// How Windows reports app bar changes to us.
const APPBAR_NOTIFICATION: u32 = WM_APP + 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    /// A mouse button went down, in window pixels. Menus open on press,
    /// as on macOS.
    Press(Point),
    /// A full-screen app took over the screen, or gave it back.
    Fullscreen(bool),
    /// Another app bar moved, so the space reserved may need redoing.
    AppBarsChanged,
}

pub struct MenuBarWindow {
    window: HWND,
    /// The space reserved as an app bar, if any.
    reserved: Option<Rect>,
}

impl MenuBarWindow {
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
            // No-activate: clicking the bar never takes focus from the app
            // whose name it shows.
            let window = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                CLASS_NAME,
                w!("Menu Bar"),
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
            Ok(Self {
                window,
                reserved: None,
            })
        }
    }

    /// For anchoring dialogs.
    pub fn handle(&self) -> super::window::Window {
        super::window::Window::from_hwnd(self.window)
    }

    pub fn present(&self, bitmap: &Bitmap, origin: Point) {
        if let Err(error) = update_layered(self.window, bitmap, origin, 1.0) {
            log::warn!("could not draw the menu bar: {error}");
        }
    }

    pub fn move_to(&self, origin: Point) {
        // SAFETY: repositions our own window.
        let _ = unsafe {
            SetWindowPos(
                self.window,
                None,
                origin.x,
                origin.y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
    }

    /// Shows the window above other windows, without taking focus.
    pub fn show(&self) {
        // SAFETY: restacks and shows our own window.
        let _ = unsafe {
            SetWindowPos(
                self.window,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
        };
    }

    pub fn hide(&self) {
        // SAFETY: hides our own window.
        let _ = unsafe { ShowWindow(self.window, SW_HIDE) };
    }

    /// Reserves `area` (a strip along the top of the screen) so that
    /// maximised windows stop below it. Returns the strip Windows agreed
    /// to, which can be lower if another app bar is already at the top.
    pub fn reserve(&mut self, area: Rect) -> Rect {
        let mut data = self.appbar_data();
        if self.reserved.is_none() {
            data.uCallbackMessage = APPBAR_NOTIFICATION;
            // SAFETY: `data` is a live, fully initialised APPBARDATA.
            if unsafe { SHAppBarMessage(ABM_NEW, &mut data) } == 0 {
                log::warn!("could not reserve space for the menu bar");
                return area;
            }
        }
        let height = area.height();
        data.uEdge = ABE_TOP;
        data.rc = RECT {
            left: area.left,
            top: area.top,
            right: area.right,
            bottom: area.bottom,
        };
        // SAFETY: as above. QUERYPOS adjusts `rc` around other app bars;
        // SETPOS then claims it.
        unsafe {
            SHAppBarMessage(ABM_QUERYPOS, &mut data);
            data.rc.bottom = data.rc.top + height;
            SHAppBarMessage(ABM_SETPOS, &mut data);
        }
        let granted = Rect::from(data.rc);
        self.reserved = Some(granted);
        granted
    }

    /// Gives the reserved space back.
    pub fn release(&mut self) {
        if self.reserved.take().is_some() {
            let mut data = self.appbar_data();
            // SAFETY: `data` is a live APPBARDATA naming our window.
            unsafe { SHAppBarMessage(ABM_REMOVE, &mut data) };
        }
    }

    fn appbar_data(&self) -> APPBARDATA {
        APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: self.window,
            ..Default::default()
        }
    }
}

impl Drop for MenuBarWindow {
    fn drop(&mut self) {
        self.release();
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
        WM_LBUTTONDOWN | WM_RBUTTONDOWN => Some(Input::Press(point())),
        APPBAR_NOTIFICATION => match wparam.0 as u32 {
            ABN_FULLSCREENAPP => Some(Input::Fullscreen(lparam.0 != 0)),
            ABN_POSCHANGED => Some(Input::AppBarsChanged),
            _ => None,
        },
        _ => None,
    };
    if let Some(input) = input {
        dispatch(Event::MenuBar(input));
    }
    // SAFETY: forwards the message unchanged.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}
