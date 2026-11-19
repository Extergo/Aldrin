//! The desktop picture, for the app drawer's backdrop.

use std::path::PathBuf;

use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand, WICRect,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETDESKWALLPAPER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};
use windows::core::HSTRING;

use super::process::Apartment;
use crate::render::Bitmap;

/// The current wallpaper's file, or `None` for a solid colour.
pub fn path() -> Option<PathBuf> {
    let mut buffer = [0u16; 1024];
    // SAFETY: the buffer is valid for the length passed.
    unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buffer.len() as u32,
            Some(buffer.as_mut_ptr().cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .ok()?;
    }
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    let path = String::from_utf16_lossy(&buffer[..len]);
    (!path.is_empty()).then(|| PathBuf::from(path))
}

/// Decodes `path` scaled to cover `width` x `height`, cropped to the middle,
/// as Windows' "Fill" placement does. Any thread.
pub fn load(path: &std::path::Path, width: u32, height: u32) -> Option<Bitmap> {
    if width == 0 || height == 0 {
        return None;
    }
    let _apartment = Apartment::enter().ok()?;
    // SAFETY: COM is initialised for this scope. Every interface is a
    // reference-counted local dropped before the apartment; the pixel buffer
    // has exactly `width * height` 32-bit pixels, matching the stride and
    // rectangle passed to CopyPixels.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let decoder = factory
            .CreateDecoderFromFilename(
                &HSTRING::from(path.as_os_str()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let (mut source_width, mut source_height) = (0, 0);
        frame.GetSize(&mut source_width, &mut source_height).ok()?;
        if source_width == 0 || source_height == 0 {
            return None;
        }
        let scale = (width as f64 / source_width as f64).max(height as f64 / source_height as f64);
        let scaled_width = ((source_width as f64 * scale).ceil() as u32).max(width);
        let scaled_height = ((source_height as f64 * scale).ceil() as u32).max(height);

        let scaler = factory.CreateBitmapScaler().ok()?;
        scaler
            .Initialize(
                &frame,
                scaled_width,
                scaled_height,
                WICBitmapInterpolationModeFant,
            )
            .ok()?;
        let converter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &scaler,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
        let crop = WICRect {
            X: ((scaled_width - width) / 2) as i32,
            Y: ((scaled_height - height) / 2) as i32,
            Width: width as i32,
            Height: height as i32,
        };
        let mut pixels = vec![0u32; width as usize * height as usize];
        let bytes =
            std::slice::from_raw_parts_mut(pixels.as_mut_ptr().cast::<u8>(), pixels.len() * 4);
        converter.CopyPixels(&crop, width * 4, bytes).ok()?;
        Bitmap::from_pixels(width, height, pixels)
    }
}
