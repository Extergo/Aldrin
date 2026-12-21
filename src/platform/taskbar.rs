//! Keeping Explorer's taskbar off the screen, and putting it back.
//!
//! Explorer keeps running: it still owns the desktop, the Start menu and the
//! Win-key shortcuts. We only do two reversible things to its taskbar:
//!
//! 1. switch it to auto-hide, so it stops reserving screen space and
//!    maximised windows use the whole display;
//! 2. hide its windows, and hide them again whenever Explorer re-shows them
//!    (a WinEvent hook catches that the moment it happens).
//!
//! Nothing is patched, injected or written to the registry. Restoring is
//! "show the windows, put the auto-hide setting back", and it is reachable
//! from four places: normal exit, the panic hook, the guardian process, and
//! the `andril restore` command.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Shell::{
    ABM_GETSTATE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EVENT_OBJECT_SHOW, FindWindowExW, FindWindowW, IsWindowVisible, OBJID_WINDOW, SW_HIDE,
    SW_SHOWNOACTIVATE, ShowWindow, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
};
use windows::core::{PCWSTR, w};

use super::{class_name, monitor};
use crate::geometry::Rect;
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

const PRIMARY_CLASS: &str = "Shell_TrayWnd";
const SECONDARY_CLASS: &str = "Shell_SecondaryTrayWnd";

/// Whether the WinEvent hook should currently hide taskbars it sees.
static ARMED: AtomicBool = AtomicBool::new(false);

/// The auto-hide setting found at engage time, for [`emergency_restore`].
static ORIGINAL_AUTO_HIDE: AtomicU8 = AtomicU8::new(UNKNOWN);
const UNKNOWN: u8 = 0;
const WAS_OFF: u8 = 1;
const WAS_ON: u8 = 2;

/// Holds the taskbar suppressed for as long as it lives; restores on drop.
pub struct Suppressor {
    original_auto_hide: bool,
    hook: HWINEVENTHOOK,
    released: bool,
}

impl Suppressor {
    pub fn engage() -> Self {
        let original_auto_hide = auto_hide_enabled();
        ORIGINAL_AUTO_HIDE.store(
            if original_auto_hide { WAS_ON } else { WAS_OFF },
            Ordering::SeqCst,
        );

        // SAFETY: `on_window_shown` is a plain function that lives for the
        // whole process, and an out-of-context hook needs no module handle.
        // Its callbacks arrive on this thread's message loop.
        let hook = unsafe {
            SetWinEventHook(
                EVENT_OBJECT_SHOW,
                EVENT_OBJECT_SHOW,
                None,
                Some(on_window_shown),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        if hook.is_invalid() {
            log::warn!("WinEvent hook unavailable; relying on periodic enforcement");
        }

        ARMED.store(true, Ordering::SeqCst);
        let suppressor = Self {
            original_auto_hide,
            hook,
            released: false,
        };
        suppressor.enforce();
        log::info!("taskbar suppressed (auto-hide was {original_auto_hide})");
        suppressor
    }

    /// The user's own auto-hide setting, to hand to the guardian.
    pub fn original_auto_hide(&self) -> bool {
        self.original_auto_hide
    }

    /// Re-applies suppression. Cheap; call it periodically and whenever
    /// Explorer may have rebuilt its taskbar (restart, display change).
    pub fn enforce(&self) {
        if self.released {
            return;
        }
        let top = top_taskbar();
        if top.is_none() && !auto_hide_enabled() {
            set_auto_hide(true);
        }
        for taskbar in taskbar_windows() {
            hide(taskbar);
        }
    }

    /// Restores the taskbar now. Idempotent; also runs on drop.
    pub fn release(&mut self) {
        if self.released {
            return;
        }
        self.released = true;
        ARMED.store(false, Ordering::SeqCst);
        if !self.hook.is_invalid() {
            // SAFETY: the hook was created by `engage` and not yet removed.
            let _ = unsafe { UnhookWinEvent(self.hook) };
        }
        restore(self.original_auto_hide);
        ORIGINAL_AUTO_HIDE.store(UNKNOWN, Ordering::SeqCst);
        log::info!("taskbar restored");
    }
}

impl Drop for Suppressor {
    fn drop(&mut self) {
        self.release();
    }
}

/// Shows every taskbar window and sets auto-hide to `auto_hide`. Safe to
/// call from any process at any time, whether or not anything is suppressed.
pub fn restore(auto_hide: bool) {
    if top_taskbar().is_none() {
        set_auto_hide(auto_hide);
    }
    for taskbar in taskbar_windows() {
        // SAFETY: showing a window by handle; a stale handle is ignored.
        let _ = unsafe { ShowWindow(taskbar, SW_SHOWNOACTIVATE) };
    }
}

/// Restores from wherever we are, without access to the [`Suppressor`]. For
/// the panic hook.
pub fn emergency_restore() {
    ARMED.store(false, Ordering::SeqCst);
    match ORIGINAL_AUTO_HIDE.swap(UNKNOWN, Ordering::SeqCst) {
        WAS_ON => restore(true),
        WAS_OFF => restore(false),
        _ => {}
    }
}

fn taskbar_windows() -> Vec<HWND> {
    let mut found = Vec::new();
    // SAFETY: both calls only read their constant, null-terminated arguments.
    unsafe {
        if let Ok(primary) = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) {
            found.push(primary);
        }
        let mut previous = None;
        while let Ok(secondary) =
            FindWindowExW(None, previous, w!("Shell_SecondaryTrayWnd"), PCWSTR::null())
        {
            if secondary.is_invalid() {
                break;
            }
            found.push(secondary);
            previous = Some(secondary);
        }
    }
    found
}

fn hide(taskbar: HWND) {
    // SAFETY: both calls take a window handle by value and tolerate one that
    // has since been destroyed.
    unsafe {
        if IsWindowVisible(taskbar).as_bool() {
            let _ = ShowWindow(taskbar, SW_HIDE);
        }
    }
}

fn appbar_state() -> u32 {
    let mut data = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        ..Default::default()
    };
    // SAFETY: `data` is a correctly sized APPBARDATA that outlives the call.
    unsafe { SHAppBarMessage(ABM_GETSTATE, &mut data) as u32 }
}

fn auto_hide_enabled() -> bool {
    appbar_state() & ABS_AUTOHIDE != 0
}

fn set_auto_hide(enabled: bool) {
    // SAFETY: reads a constant class name.
    let Ok(primary) = (unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }) else {
        return;
    };
    let state = appbar_state();
    let state = if enabled {
        state | ABS_AUTOHIDE
    } else {
        state & !ABS_AUTOHIDE
    };
    let mut data = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: primary,
        lParam: LPARAM(state as isize),
        ..Default::default()
    };
    // SAFETY: `data` is a correctly sized APPBARDATA that outlives the call.
    unsafe { SHAppBarMessage(ABM_SETSTATE, &mut data) };
}

/// Runs on our message loop whenever any window in another process is shown.
unsafe extern "system" fn on_window_shown(
    _hook: HWINEVENTHOOK,
    _event: u32,
    window: HWND,
    object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    if object != OBJID_WINDOW.0 || !ARMED.load(Ordering::SeqCst) {
        return;
    }
    let class = class_name(window);
    if class == PRIMARY_CLASS || class == SECONDARY_CLASS {
        hide(window);
    }
}

// Windows disables native auto-hide for a top-aligned taskbar. Skip the
// auto-hide request for a full-width primary taskbar at the actual top edge.
fn top_taskbar() -> Option<Rect> {
    let mut rect = RECT::default();
    // SAFETY: constant class name and valid output buffer.
    unsafe {
        let hwnd = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok()?;
        GetWindowRect(hwnd, &mut rect).ok()?;
    }
    let bar = Rect::from(rect);
    let screen = monitor::primary().bounds;
    (bar.left == screen.left
        && bar.right == screen.right
        && bar.top == screen.top
        && bar.height() > 0
        && bar.bottom < screen.bottom)
        .then_some(bar)
}
