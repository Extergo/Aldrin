//! The dock's window and the message loop that drives the whole program.
//!
//! One hidden-by-default layered window receives everything: timers, raw
//! mouse input, shell notifications about other apps' windows, and clicks.
//! Each message is translated into an [`Event`] and handed to the single
//! [`Handler`]; nothing above this file sees a window message.

use std::cell::RefCell;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, ReleaseDC,
    SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT};
use windows::Win32::UI::Input::{
    GetRawInputData, HRAWINPUT, MOUSE_MOVE_ABSOLUTE, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER,
    RID_INPUT, RIDEV_INPUTSINK, RIM_TYPEMOUSE, RegisterRawInputDevices,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW,
    FindWindowW, GetCursorPos, GetMessageW, HMENU, HWND_TOPMOST, IDC_ARROW, KillTimer, LoadCursorW,
    MF_CHECKED, MF_POPUP, MF_SEPARATOR, MF_STRING, MSG, MSGF_MENU, PostMessageW, PostQuitMessage,
    RegisterClassExW, RegisterShellHookWindow, RegisterWindowMessageW, SW_HIDE, SWP_NOACTIVATE,
    SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetForegroundWindow, SetTimer, SetWindowPos,
    ShowWindow, TPM_BOTTOMALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage,
    ULW_ALPHA, UpdateLayeredWindow, WM_APP, WM_CLOSE, WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED,
    WM_DRAWITEM, WM_ENDSESSION, WM_ENTERIDLE, WM_INPUT, WM_LBUTTONUP, WM_MEASUREITEM, WM_RBUTTONUP,
    WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};
use windows::core::{Error, HSTRING, PCWSTR, Result, w};

use crate::apps::WindowId;
use crate::geometry::Point;
use crate::hotkeys::Hotkey;
use crate::render::Bitmap;

const CLASS_NAME: PCWSTR = w!("AndrilDock");
const OVERVIEW_SELECTED: u32 = WM_APP + 1;
const BACKGROUND_DONE: u32 = WM_APP + 2;
/// Posted by the keyboard hook; wParam 0 is [`Hotkey::Dock`], 1 is
/// [`Hotkey::Search`].
pub(super) const HOTKEY_PRESSED: u32 = WM_APP + 3;
/// From the press hook while a [`super::press::PressWatch`] reports here.
const PRESSED_OUTSIDE: u32 = WM_APP + 4;

/// HID usage for a mouse: generic desktop page, mouse usage.
const HID_PAGE_GENERIC: u16 = 0x01;
const HID_USAGE_MOUSE: u16 = 0x02;

/// What the outside world can tell the program.
#[derive(Clone, Copy, Debug)]
pub enum Event {
    /// A timer started with [`Window::start_timer`] fired.
    Timer(usize),
    /// The mouse moved, anywhere on the desktop.
    PointerMoved {
        position: Point,
        /// Raw vertical travel in device counts, positive downwards. Unlike
        /// `position`, it keeps growing when the pointer is pinned at an edge.
        dy: i32,
        /// False for absolute devices (pens, remote sessions) where `dy` is
        /// not meaningful.
        relative: bool,
    },
    /// Left click on the dock, in dock-relative pixels.
    Click(Point),
    /// Right click on the dock, in dock-relative pixels.
    ContextMenu(Point),
    /// The user chose an app window in the overview.
    OverviewSelected(WindowId),
    /// Some app's window was created, destroyed, activated or retitled.
    WindowsChanged,
    /// Resolution, DPI or monitor arrangement changed.
    DisplayChanged,
    /// Explorer (re)started and built a new taskbar.
    TaskbarCreated,
    /// The user is signing out or shutting down.
    SessionEnding,
    /// Input to, or a paint request from, the app drawer window.
    Drawer(super::drawer::Input),
    /// A background thread finished some work and left its result in a
    /// channel; see [`Notifier`].
    Background,
    /// The user pressed one of Andril's system-wide shortcuts.
    Hotkey(Hotkey),
    /// A mouse button went down outside Andril while a
    /// [`Window::watch_outside_presses`] watch was held.
    PressedOutside,
    /// Input to the menu bar, or news about the screen space it reserves.
    MenuBar(super::menubar::Input),
    /// Input to a panel dropped down from the menu bar.
    Panel(super::panel::Input),
}

/// Lets another thread wake the UI thread with [`Event::Background`].
#[derive(Clone, Copy)]
pub struct Notifier(isize);

impl Notifier {
    pub fn notify(self) {
        // SAFETY: posts a message with no pointers in it. A stale handle
        // (the program is exiting) makes the call fail harmlessly.
        let _ = unsafe {
            PostMessageW(
                Some(HWND(self.0 as *mut core::ffi::c_void)),
                BACKGROUND_DONE,
                WPARAM(0),
                LPARAM(0),
            )
        };
    }
}

/// One row of a popup menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuEntry {
    Item {
        /// Returned by [`Window::popup_menu`] when chosen. Must not be 0.
        id: u32,
        label: String,
        checked: bool,
    },
    Separator,
    Submenu {
        label: String,
        entries: Vec<MenuEntry>,
    },
}

pub trait Handler {
    fn handle(&mut self, event: Event);
}

thread_local! {
    static HANDLER: RefCell<Option<Box<dyn Handler>>> = const { RefCell::new(None) };
}

static SHELL_HOOK_MESSAGE: AtomicU32 = AtomicU32::new(0);
static TASKBAR_CREATED_MESSAGE: AtomicU32 = AtomicU32::new(0);

/// A handle to the dock window. Cheap to copy; valid until the message loop
/// ends.
#[derive(Clone, Copy)]
pub struct Window(HWND);

impl Window {
    #[cfg(test)]
    pub(super) fn test_placeholder() -> Self {
        Self(HWND::default())
    }

    pub(super) fn select_from_overview(self, window: WindowId) {
        // SAFETY: posts the selected handle as an integer to our dock window.
        let _ = unsafe {
            PostMessageW(
                Some(self.0),
                OVERVIEW_SELECTED,
                WPARAM(0),
                LPARAM(window.raw()),
            )
        };
    }

    pub(super) fn from_hwnd(window: HWND) -> Self {
        Self(window)
    }

    pub(super) fn raw(&self) -> isize {
        self.0.0 as isize
    }

    /// A handle other threads can use to wake this one.
    pub fn notifier(&self) -> Notifier {
        Notifier(self.0.0 as isize)
    }

    /// Replaces the window's contents and puts its top-left at `origin`.
    pub fn present(&self, bitmap: &Bitmap, origin: Point) -> Result<()> {
        update_layered(self.0, bitmap, origin, 1.0)
    }

    /// Moves the window without touching its contents.
    pub fn move_to(&self, origin: Point) {
        // SAFETY: repositions our own window.
        let _ = unsafe {
            SetWindowPos(
                self.0,
                None,
                origin.x,
                origin.y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
    }

    /// Shows the window above everything else, without taking focus.
    pub fn show(&self) {
        // SAFETY: restacks and shows our own window.
        let _ = unsafe {
            SetWindowPos(
                self.0,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOSIZE
                    | SWP_NOACTIVATE
                    | SWP_SHOWWINDOW
                    | windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE,
            )
        };
    }

    pub fn hide(&self) {
        // SAFETY: hides our own window.
        let _ = unsafe { ShowWindow(self.0, SW_HIDE) };
    }

    /// Starts (or restarts) a repeating timer delivering [`Event::Timer`].
    /// Reports [`Event::PressedOutside`] until the returned watch is
    /// dropped.
    pub fn watch_outside_presses(&self) -> Option<super::press::PressWatch> {
        super::press::watch(self.0, PRESSED_OUTSIDE)
    }

    pub fn start_timer(&self, id: usize, interval: Duration) {
        // SAFETY: a window timer with no callback; ticks arrive as WM_TIMER.
        unsafe { SetTimer(Some(self.0), id, interval.as_millis() as u32, None) };
    }

    pub fn stop_timer(&self, id: usize) {
        // SAFETY: stopping a timer that is not running is a harmless failure.
        let _ = unsafe { KillTimer(Some(self.0), id) };
    }

    /// Shows a menu at the pointer and waits for a choice. Returns the id of
    /// the chosen item. Events that arrive while the menu is open are dropped.
    pub fn popup_menu(&self, entries: &[MenuEntry]) -> Option<u32> {
        let mut pointer = POINT::default();
        // SAFETY: pointer is a live output parameter for the cursor position.
        unsafe { GetCursorPos(&mut pointer) }.ok()?;
        let anchor = Point::new(pointer.x, pointer.y);
        match super::popup::show_at(self.0, entries, anchor, super::popup::Hang::Above) {
            Ok(choice) => choice,
            Err(error) => {
                log::warn!("could not style popup menu: {error}");
                self.native_popup_menu(entries, anchor)
            }
        }
    }

    /// Shows a menu hanging from `anchor` (its top-left corner, in screen
    /// pixels), as menus drop from the menu bar, and waits for a choice.
    pub fn popup_menu_below(&self, entries: &[MenuEntry], anchor: Point) -> Option<u32> {
        match super::popup::show_at(self.0, entries, anchor, super::popup::Hang::Below) {
            Ok(choice) => choice,
            Err(error) => {
                log::warn!("could not style popup menu: {error}");
                self.native_popup_menu(entries, anchor)
            }
        }
    }

    fn native_popup_menu(&self, entries: &[MenuEntry], anchor: Point) -> Option<u32> {
        // SAFETY: the menu is created, used and destroyed within this block.
        // Destroying it also destroys the submenus attached to it.
        unsafe {
            let menu = build_menu(entries)?;
            // Without this the menu does not close when the user clicks away.
            let _ = SetForegroundWindow(self.0);
            let chosen = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
                anchor.x,
                anchor.y,
                None,
                self.0,
                None,
            );
            let _ = DestroyMenu(menu);
            (chosen.0 != 0).then_some(chosen.0 as u32)
        }
    }

    /// Asks the message loop to end. [`run`] then returns.
    pub fn close(&self) {
        // SAFETY: posts a message to our own window.
        let _ = unsafe { PostMessageW(Some(self.0), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }
}

/// Replaces a layered window's contents (premultiplied alpha), puts its
/// top-left at `origin`, and sets its overall opacity (0.0 to 1.0).
pub(super) fn update_layered(
    window: HWND,
    bitmap: &Bitmap,
    origin: Point,
    opacity: f32,
) -> Result<()> {
    let (width, height) = (bitmap.width() as i32, bitmap.height() as i32);
    let info = BITMAPINFO {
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
    };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        SourceConstantAlpha: (opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
        AlphaFormat: AC_SRC_ALPHA as u8,
        ..Default::default()
    };

    // SAFETY: the DIB section is created with exactly the bitmap's
    // dimensions, so copying `pixels().len()` u32s fits. Every GDI object
    // created here is released before returning, on both paths.
    unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let mut bits = std::ptr::null_mut();
        let result = CreateDIBSection(Some(memory), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            .and_then(|section| {
                std::ptr::copy_nonoverlapping(
                    bitmap.pixels().as_ptr(),
                    bits.cast::<u32>(),
                    bitmap.pixels().len(),
                );
                let previous = SelectObject(memory, section.into());
                let result = UpdateLayeredWindow(
                    window,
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
                );
                SelectObject(memory, previous);
                let _ = DeleteObject(section.into());
                result
            });
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        result
    }
}

/// Creates the dock window, builds the handler with it, and pumps messages
/// until the window is closed. The handler is dropped before returning.
pub fn run<H: Handler + 'static>(build: impl FnOnce(Window) -> H) -> Result<()> {
    let window = create_window()?;
    HANDLER.set(Some(Box::new(build(window))));

    let mut message = MSG::default();
    // SAFETY: `message` is a valid MSG for both calls. GetMessageW returns 0
    // on WM_QUIT and -1 on error; either ends the loop.
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
        deliver(&message);
    }

    drop(HANDLER.take());
    Ok(())
}

/// Hands one message to its window. Key presses are translated first, which
/// is what turns them into the `WM_CHAR` messages typing depends on.
fn deliver(message: &MSG) {
    // SAFETY: `message` was just filled in by GetMessage or PeekMessage.
    unsafe {
        let _ = TranslateMessage(message);
        DispatchMessageW(message);
    }
}

/// Asks an already-running Andril to exit and waits for it to do so. Returns
/// false if none was running.
pub fn close_running_instance() -> bool {
    // SAFETY: looks a window up by our constant class name.
    let find = || unsafe { FindWindowW(CLASS_NAME, PCWSTR::null()) }.ok();
    let Some(running) = find() else {
        return false;
    };
    // SAFETY: posts a close request to that window.
    let _ = unsafe { PostMessageW(Some(running), WM_CLOSE, WPARAM(0), LPARAM(0)) };

    let deadline = Instant::now() + Duration::from_secs(5);
    while find().is_some() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

/// Builds a popup menu, submenus included.
///
/// # Safety
/// Must be called on the UI thread. The caller owns the returned menu and
/// must destroy it.
unsafe fn build_menu(entries: &[MenuEntry]) -> Option<HMENU> {
    // SAFETY: every handle used here was created in this call or a nested
    // one; a submenu's ownership passes to its parent when it is appended.
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        for entry in entries {
            let _ = match entry {
                MenuEntry::Item { id, label, checked } => {
                    let flags = if *checked {
                        MF_STRING | MF_CHECKED
                    } else {
                        MF_STRING
                    };
                    AppendMenuW(menu, flags, *id as usize, &menu_text(label))
                }
                MenuEntry::Separator => AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()),
                MenuEntry::Submenu { label, entries } => match build_menu(entries) {
                    Some(submenu) => {
                        AppendMenuW(menu, MF_POPUP, submenu.0 as usize, &menu_text(label))
                    }
                    None => Ok(()),
                },
            };
        }
        Some(menu)
    }
}

/// Menu text with `&` escaped; a lone one would mark a keyboard shortcut.
fn menu_text(label: &str) -> HSTRING {
    HSTRING::from(label.replace('&', "&&"))
}

fn create_window() -> Result<Window> {
    // SAFETY: standard window-class registration and creation. The class
    // struct and every string it points at outlive the calls that read them.
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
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
        // No-activate: clicking the dock never steals focus from the app.
        let window = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            CLASS_NAME,
            w!("Andril"),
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

        SHELL_HOOK_MESSAGE.store(RegisterWindowMessageW(w!("SHELLHOOK")), Ordering::Relaxed);
        TASKBAR_CREATED_MESSAGE.store(
            RegisterWindowMessageW(w!("TaskbarCreated")),
            Ordering::Relaxed,
        );
        if !RegisterShellHookWindow(window).as_bool() {
            log::warn!("shell hook unavailable; window changes will be picked up by polling only");
        }

        // INPUTSINK delivers mouse motion even while another app has focus.
        let mouse = RAWINPUTDEVICE {
            usUsagePage: HID_PAGE_GENERIC,
            usUsage: HID_USAGE_MOUSE,
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: window,
        };
        RegisterRawInputDevices(&[mouse], size_of::<RAWINPUTDEVICE>() as u32)?;

        Ok(Window(window))
    }
}

pub(super) fn dispatch(event: Event) {
    HANDLER.with(|handler| match handler.try_borrow_mut() {
        Ok(mut handler) => {
            if let Some(handler) = handler.as_mut() {
                handler.handle(event);
            }
        }
        // The handler is already running further up the stack (it opened a
        // menu or made a call that pumps messages). Dropping the event is
        // safe: all state is re-derived on the next one.
        Err(_) => log::debug!("dropped re-entrant event: {event:?}"),
    });
}

unsafe extern "system" fn window_procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_ENTERIDLE && wparam.0 == MSGF_MENU as usize {
        super::popup::style_open_windows();
    }
    if wparam.0 == 0 && lparam.0 != 0 {
        // SAFETY: Windows supplies the matching live owner-draw struct in lParam.
        let handled = unsafe {
            match message {
                WM_MEASUREITEM => {
                    super::popup::measure(window, &mut *(lparam.0 as *mut MEASUREITEMSTRUCT))
                }
                WM_DRAWITEM => super::popup::draw(&*(lparam.0 as *const DRAWITEMSTRUCT)),
                _ => false,
            }
        };
        if handled {
            return LRESULT(1);
        }
    }
    if let Some(event) = translate(message, wparam, lparam) {
        dispatch(event);
    }
    if message == WM_DESTROY {
        // SAFETY: ends this thread's message loop.
        unsafe { PostQuitMessage(0) };
    }
    // SAFETY: forwards the message we were given, unchanged. WM_INPUT in
    // particular requires this for cleanup.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

fn translate(message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<Event> {
    match message {
        WM_TIMER => Some(Event::Timer(wparam.0)),
        WM_INPUT => pointer_moved(lparam),
        WM_LBUTTONUP => Some(Event::Click(client_point(lparam))),
        WM_RBUTTONUP => Some(Event::ContextMenu(client_point(lparam))),
        OVERVIEW_SELECTED => Some(Event::OverviewSelected(WindowId::from_raw(lparam.0))),
        BACKGROUND_DONE => Some(Event::Background),
        PRESSED_OUTSIDE => Some(Event::PressedOutside),
        HOTKEY_PRESSED => Some(Event::Hotkey(if wparam.0 == 0 {
            Hotkey::Dock
        } else {
            Hotkey::Search
        })),
        WM_DISPLAYCHANGE | WM_DPICHANGED => Some(Event::DisplayChanged),
        WM_ENDSESSION if wparam.0 != 0 => Some(Event::SessionEnding),
        _ if message == SHELL_HOOK_MESSAGE.load(Ordering::Relaxed) => Some(Event::WindowsChanged),
        _ if message == TASKBAR_CREATED_MESSAGE.load(Ordering::Relaxed) => {
            Some(Event::TaskbarCreated)
        }
        _ => None,
    }
}

/// Unpacks a mouse message's position: client coordinates as two signed
/// 16-bit values.
fn client_point(lparam: LPARAM) -> Point {
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    Point::new(x, y)
}

fn pointer_moved(lparam: LPARAM) -> Option<Event> {
    let mut input = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    let mut position = POINT::default();
    // SAFETY: `input` is a RAWINPUT and `size` is its size, so the call
    // cannot write past it; the handle comes straight from WM_INPUT.
    let mouse = unsafe {
        let copied = GetRawInputData(
            HRAWINPUT(lparam.0 as *mut core::ffi::c_void),
            RID_INPUT,
            Some((&raw mut input).cast()),
            &mut size,
            size_of::<RAWINPUTHEADER>() as u32,
        );
        if copied == u32::MAX || input.header.dwType != RIM_TYPEMOUSE.0 {
            return None;
        }
        GetCursorPos(&mut position).ok()?;
        // The union's `mouse` member is the active one for RIM_TYPEMOUSE.
        input.data.mouse
    };
    Some(Event::PointerMoved {
        position: Point::new(position.x, position.y),
        dy: mouse.lLastY,
        relative: mouse.usFlags.0 & MOUSE_MOVE_ABSOLUTE.0 == 0,
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, MSG, PM_REMOVE, PeekMessageW, PostMessageW,
        RegisterClassW, WINDOW_EX_STYLE, WM_CHAR, WM_KEYDOWN, WNDCLASSW, WS_POPUP,
    };
    use windows::core::w;

    use super::deliver;

    thread_local! {
        static TYPED: RefCell<String> = const { RefCell::new(String::new()) };
    }

    unsafe extern "system" fn record(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if message == WM_CHAR
            && let Some(c) = char::from_u32(wparam.0 as u32)
        {
            TYPED.with(|typed| typed.borrow_mut().push(c));
        }
        // SAFETY: forwards the arguments unchanged.
        unsafe { DefWindowProcW(window, message, wparam, lparam) }
    }

    /// Key presses must arrive as characters, or nothing can be typed.
    #[test]
    fn the_message_loop_turns_key_presses_into_characters() {
        // SAFETY: registers a test-only class, creates a hidden window on
        // this thread, posts key presses to it, pumps them through the same
        // `deliver` the program uses, and destroys the window.
        unsafe {
            let instance = GetModuleHandleW(None).unwrap().into();
            let class = WNDCLASSW {
                lpfnWndProc: Some(record),
                hInstance: instance,
                lpszClassName: w!("AndrilTypingTest"),
                ..Default::default()
            };
            RegisterClassW(&class);
            let window = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("AndrilTypingTest"),
                w!(""),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            )
            .unwrap();
            // Virtual keys and scan codes for C, O, D, E.
            for (key, scan) in [(0x43, 0x2E), (0x4F, 0x18), (0x44, 0x20), (0x45, 0x12)] {
                let lparam = LPARAM(1 | (scan << 16));
                PostMessageW(Some(window), WM_KEYDOWN, WPARAM(key), lparam).unwrap();
            }
            let mut message = MSG::default();
            while PeekMessageW(&mut message, Some(window), 0, 0, PM_REMOVE).as_bool() {
                deliver(&message);
            }
            let _ = DestroyWindow(window);
        }
        TYPED.with(|typed| assert_eq!(typed.borrow().to_lowercase(), "code"));
    }
}
