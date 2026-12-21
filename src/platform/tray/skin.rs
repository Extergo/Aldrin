//! Click-through glass above Explorer. Cutouts expose the original live icons,
//! so menus, accessibility, tooltips and input stay with the owning apps.
use super::super::window::update_layered;
use crate::{
    geometry::{Point, Rect, Size},
    glass,
    render::{Bitmap, Color},
};
use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
    UI::{
        Accessibility::{CUIAutomation, IUIAutomation, TreeScope_Descendants},
        WindowsAndMessaging::*,
    },
};
use windows::core::{Result, w};

const OPEN: Duration = Duration::from_millis(180);

pub(super) struct Layer {
    window: HWND,
    area: Rect,
    background: Bitmap,
    glass: Bitmap,
    icons: Vec<Rect>,
    previews: Vec<Preview>,
    start: Instant,
    checked: Option<Instant>,
    hover: Option<usize>,
    finished: bool,
    had_focus: bool,
}

impl Drop for Layer {
    fn drop(&mut self) {
        // SAFETY: this worker owns the overlay for its entire lifetime.
        unsafe {
            // Hide the entire layer before releasing any live icon surfaces.
            let _ = ShowWindow(self.window, SW_HIDE);
            self.previews.clear();
            let _ = DestroyWindow(self.window);
        }
    }
}

impl Layer {
    pub(super) fn create(area: Rect, scale: f32, behind: Option<&Bitmap>) -> Result<Self> {
        let (w, h) = (area.width(), area.height());
        let panel = glass::glass(
            Size {
                width: w,
                height: h,
            },
            Rect::new(0, 0, w, h),
            12.0 * scale,
            scale,
            behind,
        );
        // SAFETY: system class, no borrowed window data. The layered transparent
        // style passes mouse input through even over fully opaque pixels.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                w!("STATIC"),
                w!("Andril Tray Glass"),
                WS_POPUP,
                area.left,
                area.top,
                w,
                h,
                None,
                None,
                None,
                None,
            )?
        };
        let layer = Self {
            window,
            area,
            background: behind.cloned().unwrap_or_else(|| panel.clone()),
            glass: panel,
            icons: Vec::new(),
            previews: Vec::new(),
            start: Instant::now(),
            checked: None,
            hover: None,
            finished: false,
            had_focus: false,
        };
        update_layered(
            window,
            &layer.background,
            Point::new(area.left, area.top),
            1.0,
        )?;
        // SAFETY: show without taking focus from the native popup.
        unsafe {
            SetWindowPos(
                window,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )?
        };
        Ok(layer)
    }

    pub(super) fn lost_focus(&self, panel: HWND) -> bool {
        // SAFETY: only compare the current foreground handle.
        self.had_focus && unsafe { GetForegroundWindow() } != panel
    }

    pub(super) fn snapshot(&self) -> Option<Bitmap> {
        super::super::drawer::capture_screen(self.area, true)
    }

    // Freeze the composed icons before Explorer slides its own contents down.
    // The stationary backdrop masks that animation, including its final white frame.
    pub(super) fn retract(&mut self, panel: HWND, snapshot: Option<Bitmap>) {
        let origin = Point::new(self.area.left, self.area.top);
        let start = Instant::now();
        let Some(image) = snapshot else { return };
        loop {
            let t = (start.elapsed().as_secs_f32() / 0.145).min(1.0);
            let frame = retract_frame(&self.background, &image, t);
            if update_layered(self.window, &frame, origin, 1.0).is_err() {
                return;
            }
            self.previews.clear();
            if t >= 1.0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(8));
        }
        while start.elapsed() < Duration::from_millis(300) && super::overflow() == Some(panel) {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub(super) fn tick(&mut self, panel: HWND) -> bool {
        let mut bounds = RECT::default();
        let mut cursor = POINT::default();
        // SAFETY: valid buffers. Only pump messages for this worker's window.
        unsafe {
            // Explorer keeps its HWND visible during the close animation, but
            // its thumbnail source can already have been cleared to white.
            let focused = GetForegroundWindow() == panel;

            self.had_focus |= focused;
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, Some(self.window), 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
            if GetWindowRect(panel, &mut bounds).is_err() || Rect::from(bounds) != self.area {
                return false;
            }
            let _ = GetCursorPos(&mut cursor);
        }
        let elapsed = self.start.elapsed();
        let mut changed = false;
        if elapsed >= OPEN
            && self
                .checked
                .is_none_or(|t| t.elapsed() >= Duration::from_millis(600))
        {
            self.checked = Some(Instant::now());
            let Ok(icons) = icon_bounds(panel, self.area) else {
                return false;
            };
            if icons.is_empty() {
                return false;
            }
            changed = icons != self.icons;
            if changed {
                self.previews = icons
                    .iter()
                    .filter_map(|&icon| Preview::create(self.window, panel, icon).ok())
                    .collect();
            }
            self.icons = icons;
        }
        let mouse = Point::new(cursor.x - self.area.left, cursor.y - self.area.top);
        let hover = self.icons.iter().position(|r| tile(*r).contains(mouse));
        if self.finished && !changed && hover == self.hover {
            return true;
        }
        self.hover = hover;
        self.finished = elapsed >= OPEN;
        let frame = if !self.finished {
            let progress = elapsed.as_secs_f32() / OPEN.as_secs_f32();
            let offset = -(self.area.height() as f32 * (1.0 - progress).powi(3)).round() as i32;
            let mut frame = self.background.clone();
            frame.draw(&self.glass, 0, offset);
            frame
        } else {
            paint(&self.glass, &self.icons, hover)
        };
        update_layered(
            self.window,
            &frame,
            Point::new(self.area.left, self.area.top),
            1.0,
        )
        .is_ok()
    }
}

fn retract_frame(background: &Bitmap, image: &Bitmap, progress: f32) -> Bitmap {
    let mut frame = background.clone();
    let eased = progress * progress * (3.0 - 2.0 * progress);
    frame.draw(image, 0, -(eased * image.height() as f32).round() as i32);
    frame
}

fn tile(icon: Rect) -> Rect {
    let pad = icon.width() / 2;
    Rect::new(
        icon.left - pad,
        icon.top - pad,
        icon.right + pad,
        icon.bottom + pad,
    )
}

fn paint(glass: &Bitmap, icons: &[Rect], hover: Option<usize>) -> Bitmap {
    let mut frame = glass.clone();
    for (i, icon) in icons.iter().enumerate() {
        let r = tile(*icon);
        let alpha = if Some(i) == hover { 60 } else { 18 };
        frame.fill_rounded_rect(
            r.left as f32,
            r.top as f32,
            r.width() as f32,
            r.height() as f32,
            r.width() as f32 * 0.23,
            Color::rgba(255, 255, 255, alpha),
        );
    }
    let mut pixels = frame.pixels().to_vec();
    for icon in icons {
        for y in icon.top..icon.bottom {
            let row = y as usize * frame.width() as usize;
            pixels[row + icon.left as usize..row + icon.right as usize].fill(0);
        }
    }
    Bitmap::from_pixels(frame.width(), frame.height(), pixels).unwrap()
}

fn icon_bounds(panel: HWND, area: Rect) -> Result<Vec<Rect>> {
    // SAFETY: the tray worker holds a COM apartment for this session.
    unsafe {
        let ui: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let root = ui.ElementFromHandle(panel)?;
        let items = root.FindAll(TreeScope_Descendants, &ui.CreateTrueCondition()?)?;
        let mut icons = Vec::new();
        let mut buttons = 0;
        for i in 0..items.Length()? {
            let item = items.GetElement(i)?;
            let class = item.CurrentClassName()?;
            if class == "SystemTray.NormalButton" {
                buttons += 1;
            }
            if class != "Image" {
                continue;
            }
            let r = item.CurrentBoundingRectangle()?;
            if r.left >= area.left
                && r.top >= area.top
                && r.right <= area.right
                && r.bottom <= area.bottom
                && r.right > r.left
                && r.bottom > r.top
            {
                icons.push(Rect::new(
                    r.left - area.left,
                    r.top - area.top,
                    r.right - area.left,
                    r.bottom - area.top,
                ));
            }
        }
        // Leave the entire native panel exposed if Explorer changes its layout.
        if buttons != icons.len() {
            icons.clear()
        }
        Ok(icons)
    }
}

#[cfg(test)]
pub(super) fn visible() -> bool {
    // SAFETY: constant class and title strings.
    unsafe {
        FindWindowW(w!("STATIC"), w!("Andril Tray Glass"))
            .is_ok_and(|w| IsWindowVisible(w).as_bool())
    }
}

#[cfg(test)]
pub(super) fn verify_hit_targets(panel: HWND, area: Rect) {
    let icons = icon_bounds(panel, area).unwrap();
    assert!(!icons.is_empty());
    for icon in icons {
        let center = POINT {
            x: area.left + (icon.left + icon.right) / 2,
            y: area.top + (icon.top + icon.bottom) / 2,
        };
        // SAFETY: read-only hit testing, without actually launching an app.
        unsafe {
            assert_eq!(GetAncestor(WindowFromPoint(center), GA_ROOT), panel);
        }
    }
}

#[test]
fn glass_leaves_only_live_icon_pixels_clear() {
    let mut bg = Bitmap::new(50, 50);
    bg.fill_rounded_rect(0., 0., 50., 50., 0., Color::rgba(15, 15, 15, 255));
    let icon = Rect::new(15, 15, 35, 35);
    let normal = paint(&bg, &[icon], None);
    let hover = paint(&bg, &[icon], Some(0));
    for y in 0..50 {
        for x in 0..50 {
            let i = (y * 50 + x) as usize;
            let clear = icon.contains(Point::new(x, y));
            assert_eq!(normal.pixels()[i] == 0, clear);
            assert_eq!(hover.pixels()[i] == 0, clear);
        }
    }
    assert_ne!(normal.pixels()[25 * 50 + 12], hover.pixels()[25 * 50 + 12]);
}

use windows::Win32::Graphics::Dwm::{
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_RECTDESTINATION, DWM_TNP_RECTSOURCE, DWM_TNP_VISIBLE,
    DwmRegisterThumbnail, DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
};
struct Preview(isize);

impl Preview {
    fn create(window: HWND, panel: HWND, icon: Rect) -> Result<Self> {
        // Grow each live icon by 20% around the centre of its native button.
        let pad = 2 + (icon.width() + 5) / 10;
        // SAFETY: the worker owns the destination and releases each thumbnail before destruction.
        unsafe {
            let preview = Self(DwmRegisterThumbnail(window, panel)?);
            DwmUpdateThumbnailProperties(
                preview.0,
                &DWM_THUMBNAIL_PROPERTIES {
                    dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_RECTSOURCE | DWM_TNP_VISIBLE,
                    rcSource: RECT {
                        left: icon.left - 2,
                        top: icon.top - 2,
                        right: icon.right + 2,
                        bottom: icon.bottom + 2,
                    },
                    rcDestination: RECT {
                        left: icon.left - pad,
                        top: icon.top - pad,
                        right: icon.right + pad,
                        bottom: icon.bottom + pad,
                    },
                    fVisible: true.into(),
                    ..Default::default()
                },
            )?;
            Ok(preview)
        }
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        // SAFETY: owned registration, released once.
        unsafe {
            let _ = DwmUnregisterThumbnail(self.0);
        }
    }
}

#[test]
fn retract_moves_icons_up_and_restores_the_backdrop() {
    let background = Bitmap::new(4, 8);
    let mut image = background.clone();
    image.fill_rounded_rect(0., 4., 4., 4., 0., Color::rgba(255, 255, 255, 255));
    assert_eq!(
        retract_frame(&background, &image, 0.).pixels(),
        image.pixels()
    );
    let half = retract_frame(&background, &image, 0.5);
    assert_eq!(&half.pixels()[..16], &image.pixels()[16..]);
    assert_eq!(&half.pixels()[16..], &background.pixels()[16..]);
    assert_eq!(
        retract_frame(&background, &image, 1.).pixels(),
        background.pixels()
    );
}
