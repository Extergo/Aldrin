//! Noticing mouse presses outside Andril, for things that close when the
//! user clicks elsewhere (the Apps window, the dock brought up from the
//! keyboard).
//!
//! Deactivation alone cannot tell: such a window may never have had the
//! foreground, and the dock and menu bar never take it. A low-level mouse
//! hook sees every press, on a thread of its own so a busy UI thread never
//! delays anyone's clicks; it only exists while a [`PressWatch`] does.

use std::cell::Cell;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GA_ROOT, GetAncestor, GetMessageW, GetWindowThreadProcessId,
    HC_ACTION, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, PeekMessageW, PostMessageW, PostThreadMessageW,
    SetWindowsHookExW, UnhookWindowsHookEx, WH_MOUSE_LL, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_QUIT,
    WM_RBUTTONDOWN, WM_XBUTTONDOWN, WindowFromPoint,
};

thread_local! {
    /// The window and message this hook thread reports to.
    static TARGET: Cell<(isize, u32)> = const { Cell::new((0, 0)) };
}

/// Watches for presses outside Andril's windows; stops when dropped.
pub struct PressWatch {
    thread: u32,
}

impl Drop for PressWatch {
    fn drop(&mut self) {
        // SAFETY: posts a message with no pointers to the hook's thread,
        // which then removes the hook and ends.
        let _ = unsafe { PostThreadMessageW(self.thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
    }
}

/// Posts `message` to `target` whenever a mouse button goes down over a
/// window of another program or the desktop, until the watch is dropped.
/// Presses on Andril's own windows are left to their owners.
pub(super) fn watch(target: HWND, message: u32) -> Option<PressWatch> {
    let target = target.0 as isize;
    let (sender, receiver) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("outside press hook".into())
        .spawn(move || {
            TARGET.with(|t| t.set((target, message)));
            // SAFETY: installs a low-level hook owned by this thread and
            // pumps this thread's messages, which is how Windows delivers the
            // hook calls, until the watch posts WM_QUIT. The queue is created
            // before the thread id is handed out, so that post cannot be lost.
            unsafe {
                let mut msg = MSG::default();
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                let instance = GetModuleHandleW(None).ok().map(Into::into);
                let hook = match SetWindowsHookExW(WH_MOUSE_LL, Some(press_hook), instance, 0) {
                    Ok(hook) => hook,
                    Err(error) => {
                        log::warn!("could not watch for presses outside Andril: {error}");
                        let _ = sender.send(None);
                        return;
                    }
                };
                let _ = sender.send(Some(GetCurrentThreadId()));
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    DispatchMessageW(&msg);
                }
                let _ = UnhookWindowsHookEx(hook);
            }
        });
    if let Err(error) = spawned {
        log::warn!("could not start the outside press hook: {error}");
        return None;
    }
    receiver
        .recv()
        .ok()
        .flatten()
        .map(|thread| PressWatch { thread })
}

unsafe extern "system" fn press_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let press = matches!(
        wparam.0 as u32,
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
    );
    if code == HC_ACTION as i32 && press {
        // SAFETY: for HC_ACTION, lParam points at an MSLLHOOKSTRUCT that is
        // valid for the duration of this call.
        let event = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        let mut process = 0;
        // SAFETY: looks up the window under a point and its owning process.
        unsafe {
            let under = WindowFromPoint(event.pt);
            if !under.is_invalid() {
                GetWindowThreadProcessId(GetAncestor(under, GA_ROOT), Some(&mut process));
            }
        }
        if process != std::process::id() {
            let (target, message) = TARGET.with(Cell::get);
            let target = HWND(target as *mut core::ffi::c_void);
            // SAFETY: posts a message with no pointers to our own window.
            let _ = unsafe { PostMessageW(Some(target), message, WPARAM(0), LPARAM(0)) };
        }
    }
    // SAFETY: passes the event on unchanged.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}
