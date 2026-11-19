//! Display geometry.

use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

use crate::geometry::Rect;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Monitor {
    /// The full display area, including anything the taskbar used to cover.
    pub bounds: Rect,
    /// 1.0 at 96 DPI.
    pub scale: f32,
}

/// The primary display.
pub fn primary() -> Monitor {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
    // SAFETY: the origin is always on the primary monitor, and every
    // out-pointer refers to a live local of the right type.
    unsafe {
        let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
        let _ = GetMonitorInfoW(monitor, &mut info);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
    }
    Monitor {
        bounds: info.rcMonitor.into(),
        scale: dpi_x as f32 / 96.0,
    }
}
