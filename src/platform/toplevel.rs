//! Facts about, and actions on, other applications' top-level windows.

use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetForegroundWindow, GetWindow,
    GetWindowLongW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
    PostMessageW, SW_MINIMIZE, SW_RESTORE, SW_SHOWNOACTIVATE, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SetForegroundWindow, SetWindowPos, ShowWindow, ShowWindowAsync,
    WM_CLOSE, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_VISIBLE,
};
use windows::core::{BOOL, GUID, HRESULT, IUnknown, IUnknown_Vtbl, PCWSTR, PWSTR, interface, w};

use super::{class_name, hwnd, window_id};
use crate::apps::{AppIdentity, WindowId, WindowTraits};
use crate::geometry::Rect;

/// Every top-level window on the desktop, in z-order, eligible or not.
pub fn enumerate() -> Vec<WindowTraits> {
    let mut windows: Vec<WindowTraits> = Vec::with_capacity(256);
    // SAFETY: `collect` runs only during this call and receives a pointer to
    // `windows`, which outlives it.
    let _ = unsafe { EnumWindows(Some(collect), LPARAM(&raw mut windows as isize)) };
    windows
}

unsafe extern "system" fn collect(window: HWND, context: LPARAM) -> BOOL {
    // SAFETY: `context` is the `&mut Vec` that `enumerate` passed in, and
    // nothing else touches it while EnumWindows is running.
    let windows = unsafe { &mut *(context.0 as *mut Vec<WindowTraits>) };
    windows.push(traits_of(window));
    true.into()
}

fn traits_of(window: HWND) -> WindowTraits {
    let mut process_id = 0;
    // SAFETY: all of these read properties of a window by handle and fail
    // harmlessly if it has just been destroyed.
    let (style, ex_style, owned) = unsafe {
        GetWindowThreadProcessId(window, Some(&mut process_id));
        (
            GetWindowLongW(window, GWL_STYLE) as u32,
            GetWindowLongW(window, GWL_EXSTYLE) as u32,
            GetWindow(window, GW_OWNER).is_ok_and(|owner| !owner.is_invalid()),
        )
    };
    WindowTraits {
        id: window_id(window),
        class: class_name(window),
        visible: style & WS_VISIBLE.0 != 0,
        cloaked: is_cloaked(window),
        owned,
        tool_window: ex_style & WS_EX_TOOLWINDOW.0 != 0,
        app_window: ex_style & WS_EX_APPWINDOW.0 != 0,
        no_activate: ex_style & WS_EX_NOACTIVATE.0 != 0,
        own_process: process_id == std::process::id(),
    }
}

fn is_cloaked(window: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: the out-pointer is a u32 and the size passed matches it.
    let result = unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        )
    };
    result.is_ok() && cloaked != 0
}

/// Works out which app a window belongs to and where its icon comes from.
///
/// The key is the window's AppUserModelID as the taskbar itself works it
/// out, which is also the id the app has in `shell:AppsFolder`, so a running
/// app lands on the dock entry kept for it. Windows considers, in order: an
/// id set on the window, one the process set for itself (as Electron apps
/// such as Discord and VS Code do), the package identity of Store and MSIX
/// apps, and finally the Start menu shortcut that launches the executable,
/// or an id generated from the executable's path.
///
/// If the shell cannot say, the id set on the window or the package's is
/// used, and failing those the app is its executable.
pub fn identify(id: WindowId) -> AppIdentity {
    let window = hwnd(id);
    let process = ProcessInfo::of(app_process_id(window));
    let resolved = resolved_app_id(window);
    let explicit = resolved.as_ref().is_none_or(|resolved| resolved.explicit);
    let model_id = resolved
        .map(|resolved| resolved.id)
        .or_else(|| window_model_id(window))
        .or(process.model_id);

    let key = model_id
        .as_deref()
        .or(process.executable.as_deref())
        .map(str::to_lowercase)
        .unwrap_or_else(|| format!("window:{}", id.raw()));

    // A generated id may have no catalog entry to take an icon from; the
    // executable's own icon is what such an app has always shown.
    let catalog = model_id.map(|id| format!("shell:AppsFolder\\{id}"));
    let icon_sources = if explicit {
        catalog.into_iter().chain(process.executable).collect()
    } else {
        process.executable.into_iter().chain(catalog).collect()
    };

    AppIdentity { key, icon_sources }
}

/// Whether the window is one of Andril's own.
pub fn is_own(id: WindowId) -> bool {
    let mut process_id = 0;
    // SAFETY: reads the owning process of a window handle into a live local.
    unsafe { GetWindowThreadProcessId(hwnd(id), Some(&mut process_id)) };
    process_id == std::process::id()
}

/// Explorer's in-process resolver of AppUserModelIDs, the one its taskbar
/// groups and pins windows by. Undocumented, but stable since Windows 8; the
/// methods after the ones declared here are left out.
#[interface("de25675a-72de-44b4-9373-05170450c140")]
unsafe trait IApplicationResolver: IUnknown {
    fn get_app_id_for_shortcut(&self, item: *mut core::ffi::c_void, id: *mut PWSTR) -> HRESULT;
    fn get_app_id_for_shortcut_object(
        &self,
        link: *mut core::ffi::c_void,
        item: *mut core::ffi::c_void,
        id: *mut PWSTR,
    ) -> HRESULT;
    fn get_app_id_for_window(
        &self,
        window: HWND,
        id: *mut PWSTR,
        pinning_prevented: *mut BOOL,
        explicit: *mut BOOL,
        embedded_shortcut_valid: *mut BOOL,
    ) -> HRESULT;
}

/// CLSID_StartMenuCacheAndAppResolver.
const APP_RESOLVER: GUID = GUID::from_u128(0x660b90c8_73a9_4b58_8cae_355b7f55341b);

thread_local! {
    /// Created on first use; `None` if this Windows does not provide it.
    static RESOLVER: Option<IApplicationResolver> = {
        // SAFETY: COM is initialised on the threads that identify windows
        // (`process::init`).
        let resolver = unsafe { CoCreateInstance(&APP_RESOLVER, None, CLSCTX_INPROC_SERVER) };
        resolver
            .inspect_err(|error| log::warn!("no application resolver: {error}"))
            .ok()
    };
}

struct ResolvedAppId {
    id: String,
    /// Set by the app, its package or its shortcut, rather than generated
    /// from the executable's path.
    explicit: bool,
}

fn resolved_app_id(window: HWND) -> Option<ResolvedAppId> {
    RESOLVER.with(|resolver| {
        let resolver = resolver.as_ref()?;
        let mut id = PWSTR::null();
        let (mut pinning_prevented, mut explicit, mut embedded) = (BOOL(0), BOOL(0), BOOL(0));
        // SAFETY: every out-pointer is a live local. On success the id is a
        // COM task string, owned by us and freed exactly once below.
        unsafe {
            resolver
                .get_app_id_for_window(
                    window,
                    &mut id,
                    &mut pinning_prevented,
                    &mut explicit,
                    &mut embedded,
                )
                .ok()
                .ok()?;
            let text = id.to_string().ok();
            CoTaskMemFree(Some(id.0.cast()));
            Some(ResolvedAppId {
                id: text.filter(|id| !id.is_empty())?,
                explicit: explicit.as_bool(),
            })
        }
    })
}

/// The process that is really behind a window. Classic Store apps are shown
/// inside a frame owned by a shared host process; the app itself owns the
/// content window inside that frame.
fn app_process_id(window: HWND) -> u32 {
    let mut process_id = 0;
    // SAFETY: looks up a child window by a constant class name, then reads
    // the owning process of a window handle into a live local.
    unsafe {
        let content = (class_name(window) == "ApplicationFrameWindow")
            .then(|| {
                FindWindowExW(
                    Some(window),
                    None,
                    w!("Windows.UI.Core.CoreWindow"),
                    PCWSTR::null(),
                )
                .ok()
            })
            .flatten();
        GetWindowThreadProcessId(content.unwrap_or(window), Some(&mut process_id));
    }
    process_id
}

/// An AppUserModelID set explicitly on the window.
fn window_model_id(window: HWND) -> Option<String> {
    // SAFETY: COM is initialised on this thread (`process::init`). The
    // returned string is owned by us and freed exactly once below.
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(window).ok()?;
        let value = store.GetValue(&PKEY_AppUserModel_ID).ok()?;
        let text = PropVariantToStringAlloc(&value).ok()?;
        let id = text.to_string().ok();
        CoTaskMemFree(Some(text.0.cast()));
        id.filter(|id| !id.is_empty())
    }
}

#[derive(Default)]
struct ProcessInfo {
    /// The package identity, for Store and MSIX apps.
    model_id: Option<String>,
    executable: Option<String>,
}

impl ProcessInfo {
    fn of(process_id: u32) -> Self {
        // SAFETY: the handle is opened here, used only by the two queries,
        // and closed before returning.
        unsafe {
            let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id)
            else {
                return Self::default();
            };
            let info = Self {
                model_id: package_model_id(process),
                executable: executable_path(process),
            };
            let _ = CloseHandle(process);
            info
        }
    }
}

/// # Safety
/// `process` must be an open handle with query-limited access.
unsafe fn package_model_id(process: HANDLE) -> Option<String> {
    let mut buffer = [0u16; 256];
    let mut len = buffer.len() as u32;
    // SAFETY: the buffer pointer and `len` describe the same array. Fails
    // with an error code for a process that has no package identity.
    let result =
        unsafe { GetApplicationUserModelId(process, &mut len, Some(PWSTR(buffer.as_mut_ptr()))) };
    if result != ERROR_SUCCESS {
        return None;
    }
    // `len` counts the terminating null.
    let id = String::from_utf16_lossy(&buffer[..(len as usize).saturating_sub(1)]);
    (!id.is_empty()).then_some(id)
}

/// # Safety
/// `process` must be an open handle with query-limited access.
unsafe fn executable_path(process: HANDLE) -> Option<String> {
    let mut buffer = [0u16; 1024];
    let mut len = buffer.len() as u32;
    // SAFETY: the buffer pointer and `len` describe the same array.
    unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut len,
        )
        .ok()?;
    }
    Some(String::from_utf16_lossy(&buffer[..len as usize]))
}

pub fn foreground() -> Option<WindowId> {
    // SAFETY: takes no arguments.
    let window = unsafe { GetForegroundWindow() };
    (!window.is_invalid()).then(|| window_id(window))
}

/// Brings a window to the front, un-minimising it if needed.
pub fn activate(id: WindowId) {
    let window = hwnd(id);
    // SAFETY: plain calls on a window handle; a stale one is ignored.
    unsafe {
        if IsIconic(window).as_bool() {
            let _ = ShowWindow(window, SW_RESTORE);
        }
        let _ = SetForegroundWindow(window);
    }
}

/// Brings several windows to the front as a group, in the order given: the
/// first ends up on top with focus, the rest stacked directly beneath it.
pub fn raise(windows: &[WindowId]) {
    let Some((&top, rest)) = windows.split_first() else {
        return;
    };
    activate(top);
    let mut above = hwnd(top);
    for &id in rest {
        let window = hwnd(id);
        // SAFETY: restacks a window by handle without moving, resizing or
        // focusing it. Asynchronous, so a hung app cannot stall the dock.
        let _ = unsafe {
            SetWindowPos(
                window,
                Some(above),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
            )
        };
        above = window;
    }
}

pub fn is_minimized(id: WindowId) -> bool {
    // SAFETY: reads a window's state by handle.
    unsafe { IsIconic(hwnd(id)) }.as_bool()
}

/// The window's title bar text.
pub fn title(id: WindowId) -> String {
    let mut buffer = [0u16; 512];
    // SAFETY: the buffer is valid for its whole length. For a window in
    // another process this reads the cached caption and cannot block.
    let len = unsafe { GetWindowTextW(hwnd(id), &mut buffer) };
    String::from_utf16_lossy(&buffer[..len.max(0) as usize])
}

/// Asks a window to close, as its own close button would. The app may
/// prompt to save, or refuse.
pub fn close(id: WindowId) {
    // SAFETY: posts a message with no pointers in it to a window handle.
    let _ = unsafe { PostMessageW(Some(hwnd(id)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
}

/// Minimises a window, handing focus to whatever is behind it.
pub fn minimize(id: WindowId) {
    // SAFETY: queues the request using only the window handle and command.
    if !unsafe { ShowWindowAsync(hwnd(id), SW_MINIMIZE) }.as_bool() {
        log::warn!("could not minimise window {id:?}");
    }
}

/// Un-minimises a window without bringing it forward or focusing it.
pub fn restore_quietly(id: WindowId) {
    // SAFETY: queues the request using only the window handle and command.
    let _ = unsafe { ShowWindowAsync(hwnd(id), SW_SHOWNOACTIVATE) };
}

/// Whether the foreground window is a true fullscreen surface on `screen`: a
/// game, a video, a browser in F11 mode.
///
/// A fullscreen window sits exactly on the monitor. A maximised one does not
/// (its frame overhangs the edges), and the desktop is excluded by class.
pub fn foreground_is_fullscreen(screen: Rect) -> bool {
    // SAFETY: takes no arguments.
    let window = unsafe { GetForegroundWindow() };
    if window.is_invalid() || matches!(class_name(window).as_str(), "Progman" | "WorkerW") {
        return false;
    }
    let mut rect = RECT::default();
    // SAFETY: `rect` is a valid out-pointer for the duration of the call.
    let ok = unsafe { GetWindowRect(window, &mut rect) }.is_ok();
    ok && Rect::from(rect) == screen
}
