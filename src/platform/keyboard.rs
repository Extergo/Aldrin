//! A system-wide keyboard hook for Andril's shortcuts (see `hotkeys.rs`).
//!
//! The hook runs on its own thread with its own message loop, so a busy UI
//! thread can never delay anyone's typing; Windows calls it for every key
//! press on the desktop. It looks only at which key moved, never stores or
//! logs keys, and hands every event on unless it is one of the shortcuts.

use std::cell::RefCell;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG,
    PostMessageW, SetWindowsHookExW, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN,
    WM_SYSKEYUP,
};

use super::window::{HOTKEY_PRESSED, Window};
use crate::hotkeys::{Hotkey, Tracker};

/// A virtual-key code with no meaning to Windows or to applications. Sent
/// while the Windows key is held, so that Windows sees a combination rather
/// than a lone press and does not open Start.
const MASK_KEY: u16 = 0xE8;

/// The window that receives the shortcuts (the dock).
static TARGET: AtomicIsize = AtomicIsize::new(0);

thread_local! {
    static TRACKER: RefCell<Tracker> = RefCell::new(Tracker::default());
}

/// Starts listening for the shortcuts, which arrive at `target` as
/// [`Event::Hotkey`](super::window::Event::Hotkey).
pub fn start(target: Window) {
    TARGET.store(target.raw(), Ordering::Relaxed);
    let spawned = std::thread::Builder::new()
        .name("keyboard hook".into())
        .spawn(|| {
            // SAFETY: installs a low-level hook owned by this thread, then
            // pumps this thread's messages, which is how Windows delivers
            // the hook calls. The hook lives until the process exits.
            unsafe {
                let instance = GetModuleHandleW(None).ok();
                match SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), instance.map(Into::into), 0) {
                    Ok(_) => {
                        log::info!("keyboard shortcuts on: Win shows the dock, Win+Space searches")
                    }
                    Err(error) => {
                        log::error!("could not install the keyboard hook: {error}");
                        return;
                    }
                }
                let mut message = MSG::default();
                while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                    DispatchMessageW(&message);
                }
            }
        });
    if let Err(error) = spawned {
        log::error!("could not start the keyboard hook thread: {error}");
    }
}

/// Sends the mask key, press and release. Also useful just before taking
/// the foreground: Windows lets the process that sent the latest input
/// activate its windows.
pub fn send_mask() {
    let key = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(MASK_KEY),
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    let inputs = [key(Default::default()), key(KEYEVENTF_KEYUP)];
    // SAFETY: the array of fully initialised INPUTs outlives the call and
    // its element size is passed.
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
}

/// Presses `keys` in order and releases them in reverse, as one shortcut.
/// Used to open Windows' own panels, such as Win+A for Quick Settings. The
/// hook ignores these, like every key a program sends.
pub fn send_shortcut(keys: &[u16]) {
    let key = |code: u16, flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(code),
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    let inputs: Vec<INPUT> = keys
        .iter()
        .map(|&code| key(code, Default::default()))
        .chain(keys.iter().rev().map(|&code| key(code, KEYEVENTF_KEYUP)))
        .collect();
    // SAFETY: the vector of fully initialised INPUTs outlives the call and
    // its element size is passed.
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
}

unsafe extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for HC_ACTION, lParam points at a KBDLLHOOKSTRUCT that is
        // valid for the duration of this call.
        let event = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let down = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        let up = matches!(wparam.0 as u32, WM_KEYUP | WM_SYSKEYUP);
        // Keys sent by programs, our mask key included, are not the user's.
        let injected = event.flags.0 & LLKHF_INJECTED.0 != 0;
        if (down || up) && !injected {
            let decision = TRACKER.with(|tracker| tracker.borrow_mut().key(event.vkCode, down));
            if decision.mask {
                send_mask();
            }
            if let Some(hotkey) = decision.fire {
                post(hotkey);
            }
            if decision.swallow {
                return LRESULT(1);
            }
        }
    }
    // SAFETY: passes the event on unchanged.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

fn post(hotkey: Hotkey) {
    let target = HWND(TARGET.load(Ordering::Relaxed) as *mut core::ffi::c_void);
    let id = match hotkey {
        Hotkey::Dock => 0,
        Hotkey::Search => 1,
    };
    // SAFETY: posts a message with no pointers in it. Posting never blocks,
    // so the hook returns at once.
    let _ = unsafe { PostMessageW(Some(target), HOTKEY_PRESSED, WPARAM(id), LPARAM(0)) };
}
