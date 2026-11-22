//! Paints the dock's native popup menus while Windows handles input and submenus.

use std::cell::RefCell;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreateRoundRectRgn, CreateSolidBrush,
    DEFAULT_CHARSET, DEFAULT_GUI_FONT, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE,
    DT_VCENTER, DeleteObject, DrawTextW, FW_NORMAL, FillRect, GetDC, GetStockObject,
    GetTextExtentPoint32W, HBRUSH, HDC, HGDIOBJ, OUT_DEFAULT_PRECIS, ReleaseDC, SelectObject,
    SetBkMode, SetTextColor, SetWindowRgn, TRANSPARENT,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_SELECTED, ODT_MENU};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, DestroyMenu, EnumThreadWindows, GWL_EXSTYLE, GetWindowLongW, GetWindowRect,
    HMENU, InsertMenuItemW, IsWindowVisible, LWA_ALPHA, MENUINFO, MENUITEMINFOW, MFS_CHECKED,
    MFT_OWNERDRAW, MFT_SEPARATOR, MIIM_DATA, MIIM_FTYPE, MIIM_ID, MIIM_STATE, MIIM_STRING,
    MIIM_SUBMENU, MIM_BACKGROUND, SetForegroundWindow, SetLayeredWindowAttributes, SetMenuInfo,
    SetWindowLongW, TPM_BOTTOMALIGN, TPM_NOANIMATION, TPM_RETURNCMD, TPM_RIGHTBUTTON, TPM_TOPALIGN,
    TrackPopupMenu, WS_EX_LAYERED,
};
use windows::core::{BOOL, PWSTR, Result, w};

use super::{class_name, window::MenuEntry};
use crate::geometry::Point;

const BACKGROUND: u32 = 0x302924;
const TEXT: u32 = 0xfaf6f2;
const ACCENT: u32 = 0xffe4c6;
const OPACITY: u8 = 194;

thread_local! {
    static STYLE: RefCell<Option<Style>> = const { RefCell::new(None) };
}

struct Style {
    dpi: u32,
    font: HGDIOBJ,
    owns_font: bool,
    background: HBRUSH,
    rows: Vec<Row>,
    surfaces: Vec<(HWND, i32, i32)>,
}

struct Row {
    text: Vec<u16>,
    checked: bool,
    separator: bool,
}

impl Style {
    fn new(owner: HWND) -> Self {
        // SAFETY: creates owned GDI objects and queries DPI for the live owner window.
        unsafe {
            let dpi = GetDpiForWindow(owner).max(96);
            let font = CreateFontW(
                -(((14 * dpi + 48) / 96) as i32),
                0,
                0,
                0,
                FW_NORMAL.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                w!("Segoe UI"),
            );
            let owns_font = !font.is_invalid();
            Self {
                dpi,
                font: if owns_font {
                    font.into()
                } else {
                    GetStockObject(DEFAULT_GUI_FONT)
                },
                owns_font,
                background: CreateSolidBrush(COLORREF(BACKGROUND)),
                rows: Vec::new(),
                surfaces: Vec::new(),
            }
        }
    }

    fn px(&self, dip: i32) -> i32 {
        (dip * self.dpi as i32 + 48) / 96
    }

    fn menu(&mut self, entries: &[MenuEntry]) -> Result<Menu> {
        // SAFETY: creates an owned menu. InsertMenuItemW copies the text and
        // associates the row index with callbacks for the life of the popup.
        unsafe {
            let menu = Menu(CreatePopupMenu()?);
            let _ = SetMenuInfo(
                menu.0,
                &MENUINFO {
                    cbSize: size_of::<MENUINFO>() as u32,
                    fMask: MIM_BACKGROUND,
                    hbrBack: self.background,
                    ..Default::default()
                },
            );
            for (position, entry) in entries.iter().enumerate() {
                let (id, label, checked, separator, children) = match entry {
                    MenuEntry::Item { id, label, checked } => {
                        (*id, label.as_str(), *checked, false, None)
                    }
                    MenuEntry::Separator => (0, "", false, true, None),
                    MenuEntry::Submenu { label, entries } => {
                        (0, label.as_str(), false, false, Some(self.menu(entries)?))
                    }
                };
                let mut text: Vec<_> = label.encode_utf16().chain(Some(0)).collect();
                self.rows.push(Row {
                    text: text[..text.len() - 1].to_vec(),
                    checked,
                    separator,
                });
                let mut info = MENUITEMINFOW {
                    cbSize: size_of::<MENUITEMINFOW>() as u32,
                    fMask: MIIM_FTYPE | MIIM_DATA | MIIM_ID | MIIM_STATE | MIIM_STRING,
                    fType: if separator {
                        MFT_OWNERDRAW | MFT_SEPARATOR
                    } else {
                        MFT_OWNERDRAW
                    },
                    fState: if checked {
                        MFS_CHECKED
                    } else {
                        Default::default()
                    },
                    wID: id,
                    dwItemData: self.rows.len(),
                    dwTypeData: PWSTR(text.as_mut_ptr()),
                    ..Default::default()
                };
                if let Some(submenu) = &children {
                    info.fMask |= MIIM_SUBMENU;
                    info.hSubMenu = submenu.0;
                }
                InsertMenuItemW(menu.0, position as u32, true, &info)?;
                if let Some(submenu) = children {
                    // The parent menu now owns the submenu.
                    std::mem::forget(submenu);
                }
            }
            Ok(menu)
        }
    }

    fn measure(&self, owner: HWND, item: &mut MEASUREITEMSTRUCT, row: &Row) {
        let mut size = SIZE::default();
        // SAFETY: uses the owner's DC only for font measurement, then releases it.
        unsafe {
            let dc = GetDC(Some(owner));
            let previous = SelectObject(dc, self.font);
            let _ = GetTextExtentPoint32W(dc, &row.text, &mut size);
            let _ = SelectObject(dc, previous);
            ReleaseDC(Some(owner), dc);
        }
        item.itemWidth = (size.cx + self.px(49)).clamp(self.px(200), self.px(410)) as u32;
        item.itemHeight = self.px(if row.separator { 8 } else { 28 }) as u32;
    }

    fn draw(&self, item: &DRAWITEMSTRUCT, row: &Row) {
        let rect = item.rcItem;
        let dc = item.hDC;
        let inset = self.px(5);
        fill(dc, rect, BACKGROUND);
        if row.separator {
            let y = (rect.top + rect.bottom) / 2;
            fill(
                dc,
                RECT {
                    left: rect.left + self.px(13),
                    top: y,
                    right: rect.right - self.px(13),
                    bottom: y + 1,
                },
                0x58504a,
            );
            return;
        }
        let selected = item.itemState.0 & ODS_SELECTED.0 != 0;
        if selected {
            fill(
                dc,
                RECT {
                    left: rect.left + inset,
                    top: rect.top + 1,
                    right: rect.right - inset,
                    bottom: rect.bottom - 1,
                },
                0x695341,
            );
            fill(
                dc,
                RECT {
                    left: rect.left + inset,
                    top: rect.top + 1,
                    right: rect.right - inset,
                    bottom: rect.top + 2,
                },
                0x9a8169,
            );
        }
        // SAFETY: Windows supplies a live paint DC for this row. Restore the
        // selected font before handing the DC back.
        unsafe {
            let previous = SelectObject(dc, self.font);
            let _ = SetBkMode(dc, TRANSPARENT);
            if row.checked {
                text(
                    dc,
                    RECT {
                        left: rect.left + self.px(12),
                        right: rect.left + self.px(31),
                        ..rect
                    },
                    &mut [0x2713],
                    ACCENT,
                );
            }
            text(
                dc,
                RECT {
                    left: rect.left + self.px(32),
                    right: rect.right - self.px(19),
                    ..rect
                },
                &mut row.text.clone(),
                TEXT,
            );
            if selected {
                fill(
                    dc,
                    RECT {
                        left: rect.left + inset,
                        top: rect.top + self.px(9),
                        right: rect.left + inset + self.px(2),
                        bottom: rect.bottom - self.px(9),
                    },
                    ACCENT,
                );
            }
            let _ = SelectObject(dc, previous);
        }
    }
}

impl Drop for Style {
    fn drop(&mut self) {
        // SAFETY: the popup is destroyed before its owned GDI resources.
        unsafe {
            if self.owns_font {
                let _ = DeleteObject(self.font);
            }
            let _ = DeleteObject(self.background.into());
        }
    }
}

struct Menu(HMENU);

impl Drop for Menu {
    fn drop(&mut self) {
        // SAFETY: this wrapper owns the native menu and its attached submenus.
        let _ = unsafe { DestroyMenu(self.0) };
    }
}

/// Which way a menu opens from its anchor point.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Hang {
    /// Upwards, from the dock.
    Above,
    /// Downwards, from the menu bar.
    Below,
}

pub(super) fn show_at(
    owner: HWND,
    entries: &[MenuEntry],
    anchor: Point,
    hang: Hang,
) -> Result<Option<u32>> {
    let vertical = match hang {
        Hang::Above => TPM_BOTTOMALIGN,
        Hang::Below => TPM_TOPALIGN,
    };
    let mut style = Style::new(owner);
    let menu = style.menu(entries)?;
    STYLE.with(|slot| slot.replace(Some(style)));
    // SAFETY: all menu items and their paint state remain live until tracking returns.
    let chosen = unsafe {
        let _ = SetForegroundWindow(owner);
        TrackPopupMenu(
            menu.0,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | vertical | TPM_NOANIMATION,
            anchor.x,
            anchor.y,
            None,
            owner,
            None,
        )
        .0 as u32
    };
    drop(menu);
    STYLE.with(|slot| slot.take());
    Ok((chosen != 0).then_some(chosen))
}

/// Native menu windows are available once their tracking loop enters idle.
pub(super) fn style_open_windows() {
    if !STYLE.with(|slot| slot.borrow().is_some()) {
        return;
    }
    let mut windows: Vec<HWND> = Vec::new();
    // SAFETY: EnumThreadWindows invokes the callback synchronously with the
    // address of this live local. It only enumerates the dock's own UI thread.
    unsafe {
        let _ = EnumThreadWindows(
            GetCurrentThreadId(),
            Some(collect_menu_window),
            LPARAM(&raw mut windows as isize),
        );
    }
    STYLE.with(|slot| {
        if let Some(style) = slot.borrow_mut().as_mut() {
            style
                .surfaces
                .retain(|(window, _, _)| windows.contains(window));
        }
    });
    for window in windows {
        let mut bounds = RECT::default();
        // SAFETY: the callback supplied a menu handle and bounds is a live output.
        if unsafe { GetWindowRect(window, &mut bounds) }.is_err() {
            continue;
        }
        let (width, height) = (bounds.right - bounds.left, bounds.bottom - bounds.top);
        let surface = (window, width, height);
        let radius = STYLE.with(|slot| {
            let mut slot = slot.borrow_mut();
            let style = slot.as_mut()?;
            if style.surfaces.contains(&surface) {
                return None;
            }
            style.surfaces.retain(|(styled, _, _)| *styled != window);
            style.surfaces.push(surface);
            Some(style.px(18))
        });
        if let Some(diameter) = radius {
            style_surface(window, width, height, diameter);
        }
    }
}

unsafe extern "system" fn collect_menu_window(window: HWND, context: LPARAM) -> BOOL {
    // SAFETY: the handle is from EnumThreadWindows and the callback context
    // points to its live, exclusively borrowed Vec<HWND>.
    unsafe {
        if IsWindowVisible(window).as_bool() && class_name(window) == "#32768" {
            (*(context.0 as *mut Vec<HWND>)).push(window);
        }
    }
    true.into()
}

fn style_surface(window: HWND, width: i32, height: i32, diameter: i32) {
    // SAFETY: this is a native popup HWND on our thread. Windows owns the
    // region after SetWindowRgn succeeds, otherwise we release it here.
    unsafe {
        let region = CreateRoundRectRgn(0, 0, width, height, diameter, diameter);
        if !region.is_invalid() && SetWindowRgn(window, Some(region), true) == 0 {
            let _ = DeleteObject(region.into());
        }
        let style = GetWindowLongW(window, GWL_EXSTYLE);
        SetWindowLongW(window, GWL_EXSTYLE, style | WS_EX_LAYERED.0 as i32);
        if let Err(error) = SetLayeredWindowAttributes(window, COLORREF(0), OPACITY, LWA_ALPHA) {
            log::debug!("could not set context menu opacity: {error}");
        }
    }
}

pub(super) fn measure(owner: HWND, item: &mut MEASUREITEMSTRUCT) -> bool {
    STYLE.with(|slot| {
        let style = slot.borrow();
        let Some(style) = style.as_ref() else {
            return false;
        };
        let Some(row) = item
            .itemData
            .checked_sub(1)
            .and_then(|index| style.rows.get(index))
        else {
            return false;
        };
        if item.CtlType != ODT_MENU {
            return false;
        }
        style.measure(owner, item, row);
        true
    })
}

pub(super) fn draw(item: &DRAWITEMSTRUCT) -> bool {
    STYLE.with(|slot| {
        let style = slot.borrow();
        let Some(style) = style.as_ref() else {
            return false;
        };
        let Some(row) = item
            .itemData
            .checked_sub(1)
            .and_then(|index| style.rows.get(index))
        else {
            return false;
        };
        if item.CtlType != ODT_MENU {
            return false;
        }
        style.draw(item, row);
        true
    })
}

fn text(dc: HDC, mut rect: RECT, text: &mut [u16], color: u32) {
    // SAFETY: the paint DC and text slice remain valid through drawing.
    unsafe {
        let _ = SetTextColor(dc, COLORREF(color));
        DrawTextW(
            dc,
            text,
            &mut rect,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
    }
}

fn fill(dc: HDC, rect: RECT, color: u32) {
    // SAFETY: the brush is only used by FillRect and is deleted afterwards.
    unsafe {
        let brush = CreateSolidBrush(COLORREF(color));
        let _ = FillRect(dc, &rect, brush);
        let _ = DeleteObject(brush.into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Gdi::{CreateRectRgn, GetWindowRgn, PtInRegion};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GetLayeredWindowAttributes, GetMenuItemInfoW, GetSubMenu,
        WINDOW_EX_STYLE, WS_POPUP,
    };
    use windows::core::PCWSTR;

    #[test]
    fn menu_surface_has_rounded_corners_and_translucency() {
        // SAFETY: creates a hidden popup owned by the test, then queries its
        // region and opacity and releases both test handles.
        unsafe {
            let window = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                220,
                120,
                None,
                None,
                None,
                None,
            )
            .expect("create test popup");
            style_surface(window, 220, 120, 18);
            let mut opacity = 255;
            let opacity_result = GetLayeredWindowAttributes(window, None, Some(&mut opacity), None);
            let region = CreateRectRgn(0, 0, 0, 0);
            let _ = GetWindowRgn(window, region);
            let corner = PtInRegion(region, 0, 0).as_bool();
            let center = PtInRegion(region, 110, 60).as_bool();
            let _ = DeleteObject(region.into());
            let _ = DestroyWindow(window);

            opacity_result.expect("read popup opacity");
            assert_eq!(opacity, OPACITY);
            assert!(center && !corner);
        }
    }

    #[test]
    fn themed_menu_preserves_command_ids_and_nested_items() {
        let mut style = Style::new(HWND::default());
        let menu = style
            .menu(&[
                MenuEntry::Item {
                    id: 5,
                    label: "Open".into(),
                    checked: false,
                },
                MenuEntry::Separator,
                MenuEntry::Submenu {
                    label: "Options".into(),
                    entries: vec![MenuEntry::Item {
                        id: 9,
                        label: "Keep in Dock".into(),
                        checked: true,
                    }],
                },
            ])
            .expect("create owner-drawn menu");
        let mut info = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_FTYPE | MIIM_DATA | MIIM_ID | MIIM_STATE,
            ..Default::default()
        };
        // SAFETY: queries live test menus and writes only to the local info struct.
        unsafe {
            GetMenuItemInfoW(menu.0, 0, true, &mut info).unwrap();
            assert_eq!(info.wID, 5);
            assert_eq!(info.fType, MFT_OWNERDRAW);
            GetMenuItemInfoW(menu.0, 1, true, &mut info).unwrap();
            assert_eq!(info.fType, MFT_OWNERDRAW | MFT_SEPARATOR);
            let submenu = GetSubMenu(menu.0, 2);
            assert!(!submenu.is_invalid());
            GetMenuItemInfoW(submenu, 0, true, &mut info).unwrap();
        }
        assert_eq!(info.wID, 9);
        assert!(style.rows[info.dwItemData - 1].checked);
    }
}
