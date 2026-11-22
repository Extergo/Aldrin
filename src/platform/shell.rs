//! Asking Explorer to do things on our behalf.

use std::path::Path;

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, PostMessageW, SC_TASKLIST, SW_SHOWNORMAL, WM_SYSCOMMAND,
};
use windows::core::{HSTRING, PCWSTR, w};

/// Opens the Start menu, or closes it if it is open.
///
/// This is the request the Win key and Ctrl+Esc make of the taskbar. The
/// taskbar window still handles it while we keep it hidden.
pub fn toggle_start_menu() {
    // SAFETY: looks up a window by a constant class name and posts it a
    // message with no pointers in it.
    unsafe {
        match FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) {
            Ok(taskbar) => {
                let command = WPARAM(SC_TASKLIST as usize);
                if let Err(error) = PostMessageW(Some(taskbar), WM_SYSCOMMAND, command, LPARAM(0)) {
                    log::warn!("could not ask Explorer to open Start: {error}");
                }
            }
            Err(_) => log::warn!("cannot open Start: Explorer's taskbar is not running"),
        }
    }
}

/// Opens an Explorer window on the folder containing `path`, with the file
/// selected.
pub fn reveal(path: &str) {
    let arguments = HSTRING::from(format!("/select,\"{path}\""));
    // SAFETY: both strings are null-terminated and outlive the call.
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            w!("explorer.exe"),
            &arguments,
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if result.0 as usize <= 32 {
        log::warn!("could not show {path} in Explorer");
    }
}

/// Starts an app from the first of these shell names that works. They are
/// the same names its icon is loaded from: an executable path, or
/// `shell:AppsFolder\<AUMID>` for a packaged app.
pub fn launch(sources: &[String]) {
    if !sources.iter().any(|source| open(source, None)) {
        log::warn!("could not launch any of {sources:?}");
    }
}

/// Opens a program, a document, or a link such as `ms-settings:` with
/// whatever Windows has registered for it.
pub fn open_location(location: &str) -> bool {
    let opened = open(location, None);
    if !opened {
        log::warn!("could not open {location}");
    }
    opened
}

/// Apps with an explicit command for opening a new window.
pub fn new_window_executable(sources: &[String]) -> Option<&str> {
    sources.iter().find_map(|source| {
        let path = Path::new(source);
        let name = path.file_name()?.to_str()?.to_ascii_lowercase();
        (path.is_absolute() && matches!(name.as_str(), "chrome.exe" | "msedge.exe" | "firefox.exe"))
            .then_some(source.as_str())
    })
}

pub fn open_new_window(executable: &str) {
    if !open(executable, Some("--new-window about:blank")) {
        log::warn!("could not open a new window for {executable}");
    }
}

fn open(source: &str, arguments: Option<&str>) -> bool {
    let arguments = arguments.map(HSTRING::from);
    // SAFETY: every string argument is null-terminated and outlives the
    // call. ShellExecute reports success as a value greater than 32.
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(source),
            arguments
                .as_ref()
                .map_or(PCWSTR::null(), |args| PCWSTR(args.as_ptr())),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    result.0 as usize > 32
}
