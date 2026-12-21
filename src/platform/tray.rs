//! Ask Explorer to open its own overflow so apps retain native menus.
mod skin;
use super::{monitor, process::Apartment, shell};
use crate::geometry::Point;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationInvokePattern, TreeScope_Descendants,
    UIA_InvokePatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GetWindowRect, IsWindowVisible, SWP_NOACTIVATE, SWP_NOSIZE,
    SWP_NOZORDER, SetWindowPos,
};
use windows::core::{PCWSTR, Result, w};

// Includes the delay between clicking the chevron and Explorer showing the panel.
static ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn is_active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

static DISMISS: AtomicBool = AtomicBool::new(false);

pub fn toggle(anchor: Point) {
    if ACTIVE.swap(true, Ordering::Relaxed) {
        DISMISS.store(true, Ordering::Relaxed);
        return;
    }
    // UI Automation can wait on Explorer. Keep the bar responsive.
    std::thread::spawn(move || {
        let session =
            Apartment::enter_multithreaded().and_then(|com| show(anchor).map(|shown| (com, shown)));
        if let Ok((_com, Some((panel, mut skin)))) = session {
            while overflow() == Some(panel) {
                let click = DISMISS.swap(false, Ordering::Relaxed);
                let lost = skin.as_ref().is_some_and(|layer| layer.lost_focus(panel));
                if click || lost {
                    let snapshot = skin.as_ref().and_then(skin::Layer::snapshot);
                    if lost || matches!(invoke_chevron(true), Ok(true)) {
                        if let Some(mut layer) = skin.take() {
                            layer.retract(panel, snapshot);
                        }
                    }
                }
                if let Some(layer) = &mut skin
                    && !layer.tick(panel)
                {
                    skin = None;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        } else {
            log::warn!("Native tray overflow unavailable");
            shell::open_location("ms-settings:taskbar");
        }
        DISMISS.store(false, Ordering::Relaxed);
        ACTIVE.store(false, Ordering::Relaxed);
    });
}

fn overflow() -> Option<HWND> {
    // SAFETY: constant class name and no title filter.
    unsafe {
        FindWindowW(w!("TopLevelWindowForOverflowXamlIsland"), PCWSTR::null())
            .ok()
            .filter(|&h| IsWindowVisible(h).as_bool())
    }
}

fn show(anchor: Point) -> Result<Option<(HWND, Option<skin::Layer>)>> {
    if overflow().is_none() && !invoke_chevron(false)? {
        return Ok(None);
    }
    let screen = monitor::primary();
    // Move the popup as soon as Explorer exposes it, ideally before the first frame.
    let start = std::time::Instant::now();
    let mut first = true;
    while start.elapsed() < Duration::from_millis(800) {
        if !first {
            std::thread::sleep(Duration::from_millis(1));
        }
        first = false;
        if let Some(panel) = overflow() {
            let mut rect = RECT::default();
            // SAFETY: live output buffer, Explorer retains ownership of the window.
            unsafe { GetWindowRect(panel, &mut rect)? };
            let width = rect.right - rect.left;
            let height = rect.bottom - rect.top;
            if width <= 0 || height <= 0 {
                continue;
            }
            let gap = (4.0 * screen.scale).round() as i32;
            let x = (anchor.x - width / 2)
                .min(screen.bounds.right - width)
                .max(screen.bounds.left);
            let y = (anchor.y + gap)
                .min(screen.bounds.bottom - height)
                .max(screen.bounds.top);
            let area = crate::geometry::Rect::new(x, y, x + width, y + height);
            let behind = super::drawer::capture(area);
            // SAFETY: only reposition the visible panel, preserving focus and z-order.
            unsafe {
                SetWindowPos(
                    panel,
                    None,
                    x,
                    y,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSIZE,
                )?
            };
            let layer = skin::Layer::create(area, screen.scale, behind.as_ref()).ok();
            return Ok(Some((panel, layer)));
        }
    }
    Ok(None)
}

fn invoke_chevron(closing: bool) -> Result<bool> {
    // SAFETY: this worker owns its COM apartment and all automation objects.
    // Start at the XAML bridge because the hidden taskbar has no UIA children.
    unsafe {
        let taskbar = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null())?;
        let bridge = FindWindowExW(
            Some(taskbar),
            None,
            w!("Windows.UI.Composition.DesktopWindowContentBridge"),
            PCWSTR::null(),
        )?;
        let ui: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let root = ui.ElementFromHandle(bridge)?;
        let items = root.FindAll(TreeScope_Descendants, &ui.CreateTrueCondition()?)?;
        for index in 0..items.Length()? {
            let item = items.GetElement(index)?;
            // Pinned apps can share the same class. Never invoke by position.
            if item
                .CurrentClassName()
                .is_ok_and(|c| c == "SystemTray.NormalButton")
                && item.CurrentName().is_ok_and(|n| {
                    n.to_string()
                        .trim()
                        .eq_ignore_ascii_case("Show hidden icons")
                        || (closing
                            && n.to_string()
                                .trim()
                                .eq_ignore_ascii_case("Show hidden icons Hide"))
                })
            {
                let action: IUIAutomationInvokePattern =
                    item.GetCurrentPatternAs(UIA_InvokePatternId)?;
                if closing && overflow().is_none() {
                    return Ok(false);
                }
                action.Invoke()?;
                return Ok(true);
            }
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "opens the live Windows 11 tray"]
    fn native_tray_opens_below_bar_and_closes_on_second_click() {
        std::thread::spawn(|| {
            crate::platform::process::init();
            let anchor = Point::new(1200, 36);
            if overflow().is_some() {
                let _com = Apartment::enter_multithreaded().unwrap();
                invoke_chevron(true).unwrap();
                std::thread::sleep(Duration::from_millis(450));
            }
            assert!(overflow().is_none());
            toggle(anchor);
            std::thread::sleep(Duration::from_millis(400));
            let mut rect = RECT::default();
            // SAFETY: valid output buffer.
            unsafe { GetWindowRect(overflow().unwrap(), &mut rect).unwrap() };
            assert!(
                (anchor.y..anchor.y + 20).contains(&rect.top),
                "top {}",
                rect.top
            );
            assert!(skin::visible());
            skin::verify_hit_targets(overflow().unwrap(), rect.into());
            toggle(anchor);
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while is_active() && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(overflow().is_none() && !is_active() && !skin::visible());
        })
        .join()
        .unwrap();
    }
}
