//! Loading app icons through the shell.
//!
//! `IShellItemImageFactory` is used rather than `HICON` extraction because it
//! returns an image at exactly the size asked for, and it works the same for
//! an executable path and for a packaged app (`shell:AppsFolder\<AUMID>`).

use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits,
    GetObjectW, HBITMAP, ReleaseDC,
};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_ICONONLY,
};
use windows::core::HSTRING;

use crate::render::Bitmap;

/// Loads the icon for a shell parsing name as a `size`-pixel square bitmap.
pub fn load(source: &str, size: u32) -> Option<Bitmap> {
    let side = size as i32;
    // SAFETY: COM is initialised on this thread (`process::init`), and the
    // HBITMAP we are handed is deleted after its pixels are copied out.
    unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(&HSTRING::from(source), None).ok()?;
        let image = factory
            .GetImage(SIZE { cx: side, cy: side }, SIIGBF_ICONONLY)
            .ok()?;
        let bitmap = read_pixels(image);
        let _ = DeleteObject(image.into());
        bitmap
    }
}

/// Copies a GDI bitmap into a top-down 32-bit pixel buffer.
///
/// # Safety
/// `image` must be a valid bitmap handle.
unsafe fn read_pixels(image: HBITMAP) -> Option<Bitmap> {
    let mut info = BITMAP::default();
    // SAFETY: `info` is a BITMAP and the size passed matches it.
    let copied = unsafe {
        GetObjectW(
            image.into(),
            size_of::<BITMAP>() as i32,
            Some((&raw mut info).cast()),
        )
    };
    if copied == 0 || info.bmWidth <= 0 || info.bmHeight <= 0 {
        return None;
    }
    let (width, height) = (info.bmWidth as u32, info.bmHeight as u32);

    let mut header = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: info.bmWidth,
            // Negative height asks for rows top-down.
            biHeight: -info.bmHeight,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pixels = vec![0u32; (width * height) as usize];

    // SAFETY: `pixels` has room for `height` rows of `width` 32-bit pixels,
    // which is what the header requests; the screen DC is released after.
    let rows = unsafe {
        let screen = GetDC(None);
        let rows = GetDIBits(
            screen,
            image,
            0,
            height,
            Some(pixels.as_mut_ptr().cast()),
            &mut header,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, screen);
        rows
    };
    if rows == 0 {
        return None;
    }
    Bitmap::from_pixels(width, height, pixels)
}
