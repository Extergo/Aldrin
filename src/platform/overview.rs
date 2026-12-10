//! App Exposé-style window selection using the Windows compositor.

use std::cell::RefCell;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_RECTDESTINATION, DWM_TNP_VISIBLE,
    DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmUnregisterThumbnail,
    DwmUpdateThumbnailProperties,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DEFAULT_GUI_FONT, DT_CENTER, DT_END_ELLIPSIS, DT_NOPREFIX,
    DT_SINGLELINE, DT_VCENTER, DeleteObject, DrawTextW, EndPaint, FillRect, GetStockObject, HDC,
    InvalidateRect, PAINTSTRUCT, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, IDC_ARROW, LoadCursorW, RegisterClassW,
    SW_SHOW, SetForegroundWindow, ShowWindow, WM_ACTIVATE, WM_CLOSE, WM_DESTROY, WM_KEYDOWN,
    WM_LBUTTONUP, WM_PAINT, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{Error, Result, w};

use super::{hwnd, monitor::Monitor, window::Window};
use crate::apps::WindowId;
use crate::geometry::{Point, Rect};
use crate::menu::{AppWindow, label};

thread_local! {
    static OVERVIEW: RefCell<Option<Overview>> = const { RefCell::new(None) };
}

/// A live view of another window, drawn by the compositor into ours.
pub(super) struct Thumbnail(isize);

impl Thumbnail {
    pub(super) fn new(destination: HWND, source: WindowId, bounds: Rect) -> Option<Self> {
        // SAFETY: both handles identify top-level windows. This wrapper owns
        // the registration and unregisters it even if the size query fails.
        unsafe {
            let thumbnail = Self(DwmRegisterThumbnail(destination, hwnd(source)).ok()?);
            let size = DwmQueryThumbnailSourceSize(thumbnail.0).ok()?;
            if size.cx <= 0 || size.cy <= 0 {
                return None;
            }
            let scale = (bounds.width() as f64 / size.cx as f64)
                .min(bounds.height() as f64 / size.cy as f64);
            let width = (size.cx as f64 * scale).round() as i32;
            let height = (size.cy as f64 * scale).round() as i32;
            let x = bounds.left + (bounds.width() - width) / 2;
            let y = bounds.top + (bounds.height() - height) / 2;
            DwmUpdateThumbnailProperties(
                thumbnail.0,
                &DWM_THUMBNAIL_PROPERTIES {
                    dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE,
                    rcDestination: RECT {
                        left: x,
                        top: y,
                        right: x + width,
                        bottom: y + height,
                    },
                    fVisible: true.into(),
                    ..Default::default()
                },
            )
            .ok()?;
            Some(thumbnail)
        }
    }
}

impl Thumbnail {
    /// The size of what the compositor has for the source window. For a
    /// minimised window this is its last picture before minimising, or
    /// just its small minimised title bar if it has none.
    pub(super) fn source_size(&self) -> Option<(i32, i32)> {
        // SAFETY: queries a registration this object owns.
        let size = unsafe { DwmQueryThumbnailSourceSize(self.0) }.ok()?;
        Some((size.cx, size.cy))
    }
}

impl Drop for Thumbnail {
    fn drop(&mut self) {
        // SAFETY: this object owns the registration and drops it once.
        let _ = unsafe { DwmUnregisterThumbnail(self.0) };
    }
}

struct Card {
    bounds: Rect,
    thumbnail: Option<Thumbnail>,
}

struct Overview {
    dock: Window,
    windows: Vec<AppWindow>,
    cards: Vec<Card>,
    bounds: Rect,
    columns: usize,
    page_size: usize,
    selected: usize,
    choice: Option<WindowId>,
}

impl Overview {
    fn new(mut windows: Vec<AppWindow>, monitor: Monitor, dock: Window) -> Self {
        // Keep most recently active windows first within each group.
        windows.sort_by_key(|window| window.minimized);
        let width = monitor.bounds.width();
        let height = monitor.bounds.height();
        let columns = ((width as f32 / (280.0 * monitor.scale)) as usize).clamp(1, 5);
        let rows = ((height as f32 / (225.0 * monitor.scale)) as usize).clamp(1, 3);
        Self {
            dock,
            windows,
            cards: Vec::new(),
            bounds: Rect::new(0, 0, width, height),
            columns,
            page_size: columns * rows,
            selected: 0,
            choice: None,
        }
    }

    fn page_start(&self) -> usize {
        self.selected / self.page_size * self.page_size
    }

    fn update_cards(&mut self, window: HWND) {
        self.cards.clear();
        let start = self.page_start();
        let end = (start + self.page_size).min(self.windows.len());
        let count = end - start;
        let columns = self.columns.min(count);
        let visible = self.windows[start..end]
            .iter()
            .take_while(|window| !window.minimized)
            .count();
        let visible_rows = visible.div_ceil(columns);
        let minimized_rows = (count - visible).div_ceil(columns);
        let rows = visible_rows + minimized_rows;
        let cell_width = (self.bounds.width() * 9 / 10 / columns as i32).min(620);
        let cell_height = (self.bounds.height() * 4 / 5 / rows as i32).min(390);
        let minimized_height = if visible_rows > 0 {
            cell_height * 3 / 4
        } else {
            cell_height
        };
        let total_height =
            visible_rows as i32 * cell_height + minimized_rows as i32 * minimized_height;
        let grid_top = (self.bounds.height() - total_height) / 2;

        for (index, source) in self.windows[start..end].iter().enumerate() {
            let (group_index, group_count, top, height) = if source.minimized {
                (
                    index - visible,
                    count - visible,
                    grid_top + visible_rows as i32 * cell_height,
                    minimized_height,
                )
            } else {
                (index, visible, grid_top, cell_height)
            };
            let row = group_index / columns;
            let row_count = (group_count - row * columns).min(columns);
            let grid_left = (self.bounds.width() - row_count as i32 * cell_width) / 2;
            let x = grid_left + (group_index % columns) as i32 * cell_width;
            let y = top + row as i32 * height;
            let bounds = Rect::new(x + 8, y + 8, x + cell_width - 8, y + height - 8);
            let preview = Rect::new(
                bounds.left + 10,
                bounds.top + 10,
                bounds.right - 10,
                bounds.bottom - 42,
            );
            self.cards.push(Card {
                bounds,
                thumbnail: (preview.width() > 0 && preview.height() > 0)
                    .then(|| Thumbnail::new(window, source.id, preview))
                    .flatten(),
            });
        }
    }

    fn select(&mut self, window: HWND, step: isize) {
        let previous = self.page_start();
        self.selected =
            (self.selected as isize + step).rem_euclid(self.windows.len() as isize) as usize;
        if self.page_start() != previous {
            self.update_cards(window);
        }
        // SAFETY: invalidates the client area of the overview window.
        let _ = unsafe { InvalidateRect(Some(window), None, false) };
    }

    fn turn_page(&mut self, window: HWND, step: isize) {
        let page = self.page_start() / self.page_size;
        let pages = self.windows.len().div_ceil(self.page_size);
        let next = (page as isize + step).rem_euclid(pages as isize) as usize;
        self.select(
            window,
            (next * self.page_size) as isize - self.selected as isize,
        );
    }

    fn paint(&self, dc: HDC) {
        fill(dc, self.bounds, 0x201b19);
        let start = self.page_start();
        for (index, card) in self.cards.iter().enumerate() {
            let window = &self.windows[start + index];
            let rect = card.bounds;
            fill(
                dc,
                rect,
                if start + index == self.selected {
                    0xa16b3c
                } else {
                    0x38322f
                },
            );
            fill(
                dc,
                Rect::new(rect.left + 3, rect.top + 3, rect.right - 3, rect.bottom - 3),
                0x302a27,
            );
            let mut title = label(&window.title);
            if window.minimized {
                title.push_str(" (Minimized)");
            }
            caption(
                dc,
                Rect::new(
                    rect.left + 8,
                    rect.bottom - 36,
                    rect.right - 8,
                    rect.bottom - 3,
                ),
                &title,
            );
            if card.thumbnail.is_none() {
                caption(
                    dc,
                    Rect::new(rect.left + 8, rect.top, rect.right - 8, rect.bottom - 36),
                    "Preview unavailable",
                );
            }
        }
        if self.windows.len() > self.page_size {
            let page = start / self.page_size + 1;
            let pages = self.windows.len().div_ceil(self.page_size);
            caption(
                dc,
                Rect::new(
                    0,
                    self.bounds.bottom - 42,
                    self.bounds.right,
                    self.bounds.bottom,
                ),
                &format!("Page {page} of {pages}  ·  Page Up / Page Down"),
            );
        }
    }
}

pub fn show(windows: Vec<AppWindow>, monitor: Monitor, dock: Window) {
    if windows.is_empty() || monitor.bounds.width() < 100 || monitor.bounds.height() < 100 {
        return;
    }
    let window = match create(monitor.bounds) {
        Ok(window) => window,
        Err(error) => {
            log::warn!("could not open window overview: {error}");
            return;
        }
    };
    let mut state = Overview::new(windows, monitor, dock);
    state.update_cards(window);
    OVERVIEW.with(|overview| overview.replace(Some(state)));

    // SAFETY: shows and activates the overview on the dock thread.
    unsafe {
        let _ = ShowWindow(window, SW_SHOW);
        let _ = SetForegroundWindow(window);
    }
}

fn create(bounds: Rect) -> Result<HWND> {
    let class = w!("AndrilWindowOverview");
    // SAFETY: this registers a process-local window class and creates a
    // top-level window on the dock thread. All pointers outlive their calls.
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        let registration = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: class,
            ..Default::default()
        };
        if RegisterClassW(&registration) == 0 {
            let error = Error::from_thread();
            if error.code() != windows::Win32::Foundation::ERROR_CLASS_ALREADY_EXISTS.to_hresult() {
                return Err(error);
            }
        }
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class,
            w!("Andril Window Overview"),
            WS_POPUP,
            bounds.left,
            bounds.top,
            bounds.width(),
            bounds.height(),
            None,
            None,
            Some(instance),
            None,
        )
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // WM_ACTIVATE can arrive while handling another message. Close outside
    // the state borrow so WM_DESTROY can release the thumbnails.
    let close = OVERVIEW.with(|overview| {
        let Ok(mut overview) = overview.try_borrow_mut() else {
            return false;
        };
        let Some(state) = overview.as_mut() else {
            return false;
        };
        match message {
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                // SAFETY: paints this window using its client DC and pairs
                // BeginPaint with EndPaint before returning.
                unsafe {
                    state.paint(BeginPaint(window, &mut paint));
                    let _ = EndPaint(window, &paint);
                }
            }
            WM_ACTIVATE if wparam.0 & 0xffff == 0 => return true,
            WM_DESTROY => {
                if let Some(state) = overview.take()
                    && let Some(choice) = state.choice
                {
                    state.dock.select_from_overview(choice);
                }
            }
            WM_LBUTTONUP => {
                let point = Point::new(lparam.0 as i16 as i32, (lparam.0 >> 16) as i16 as i32);
                state.choice = state
                    .cards
                    .iter()
                    .position(|card| card.bounds.contains(point))
                    .map(|index| state.windows[state.page_start() + index].id);
                return true;
            }
            WM_KEYDOWN => match wparam.0 {
                0x1b => return true, // Escape
                0x0d => {
                    // Enter
                    state.choice = Some(state.windows[state.selected].id);
                    return true;
                }
                0x09 | 0x27 => state.select(window, 1), // Tab / Right
                0x25 => state.select(window, -1),       // Left
                0x26 => state.select(window, -(state.columns as isize)), // Up
                0x28 => state.select(window, state.columns as isize), // Down
                0x21 => state.turn_page(window, -1),    // Page Up
                0x22 => state.turn_page(window, 1),     // Page Down
                _ => {}
            },
            _ => {}
        }
        false
    });
    // SAFETY: destroys our own window or forwards the arguments unchanged.
    unsafe {
        if close || message == WM_CLOSE {
            let _ = DestroyWindow(window);
            return LRESULT(0);
        }
        DefWindowProcW(window, message, wparam, lparam)
    }
}

fn fill(dc: HDC, bounds: Rect, color: u32) {
    let rect = RECT {
        left: bounds.left,
        top: bounds.top,
        right: bounds.right,
        bottom: bounds.bottom,
    };
    // SAFETY: the paint DC and rectangle are valid for this call. The brush
    // is deleted after use and is never selected into the DC.
    unsafe {
        let brush = CreateSolidBrush(COLORREF(color));
        let _ = FillRect(dc, &rect, brush);
        let _ = DeleteObject(brush.into());
    }
}

fn caption(dc: HDC, bounds: Rect, text: &str) {
    let mut rect = RECT {
        left: bounds.left,
        top: bounds.top,
        right: bounds.right,
        bottom: bounds.bottom,
    };
    let mut text: Vec<_> = text.encode_utf16().collect();
    // SAFETY: the paint DC, string and rectangle are valid for this call.
    // The stock font is shared and the previous font is restored afterwards.
    unsafe {
        let previous = SelectObject(dc, GetStockObject(DEFAULT_GUI_FONT));
        let _ = SetBkMode(dc, TRANSPARENT);
        let _ = SetTextColor(dc, COLORREF(0xf4f4f4));
        DrawTextW(
            dc,
            &mut text,
            &mut rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        let _ = SelectObject(dc, previous);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, SendMessageW};
    use windows::core::PCWSTR;

    #[test]
    fn overview_window_accepts_keyboard_input_and_dismisses() {
        let windows = [1, 2]
            .into_iter()
            .map(|id| AppWindow {
                id: WindowId::from_raw(id),
                title: format!("Window {id}"),
                minimized: false,
            })
            .collect();
        let monitor = Monitor {
            bounds: Rect::new(0, 0, 800, 600),
            scale: 1.0,
        };
        let window = create(monitor.bounds).expect("create overview window");
        let mut state = Overview::new(windows, monitor, Window::test_placeholder());
        state.update_cards(window);
        OVERVIEW.with(|overview| overview.replace(Some(state)));

        // SAFETY: sends keyboard messages to the test's own overview window.
        unsafe {
            SendMessageW(window, WM_KEYDOWN, Some(WPARAM(0x27)), None);
            OVERVIEW.with(|overview| assert_eq!(overview.borrow().as_ref().unwrap().selected, 1));
            SendMessageW(window, WM_KEYDOWN, Some(WPARAM(0x1b)), None);
            assert!(FindWindowW(w!("AndrilWindowOverview"), PCWSTR::null()).is_err());
        }
        OVERVIEW.with(|overview| assert!(overview.borrow().is_none()));
    }

    #[test]
    fn mixed_window_overview_centers_visible_and_minimized_rows() {
        let monitor = Monitor {
            bounds: Rect::new(0, 0, 1600, 900),
            scale: 1.0,
        };
        let windows = [true, false, false]
            .into_iter()
            .enumerate()
            .map(|(index, minimized)| AppWindow {
                id: WindowId::from_raw(index as isize + 1),
                title: format!("Window {index}"),
                minimized,
            })
            .collect();
        let mut overview = Overview::new(windows, monitor, Window::test_placeholder());
        // Null handles make DWM registration fail, exercising the title-only fallback.
        overview.update_cards(HWND::default());
        let [first, second, minimized] = overview.cards.as_slice() else {
            panic!("expected three cards")
        };
        assert_eq!(overview.windows[0].id, WindowId::from_raw(2));
        assert_eq!(overview.windows[2].id, WindowId::from_raw(1));
        assert_eq!(first.bounds.top, second.bounds.top);
        assert!(minimized.bounds.top >= first.bounds.bottom);
        assert_eq!(
            minimized.bounds.left + minimized.bounds.right,
            monitor.bounds.width()
        );
        assert!(minimized.bounds.height() < first.bounds.height());
        assert!(first.thumbnail.is_none());
    }
}
