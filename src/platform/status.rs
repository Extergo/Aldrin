//! Readings for the menu bar that are cheap enough for the UI thread: the
//! clock and calendar, and names of people and programs. Network, sound and
//! the rest are read in the background by `system`.

use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::Globalization::{
    GetDateFormatEx, GetLocaleInfoEx, GetTimeFormatEx, LOCALE_IFIRSTDAYOFWEEK, LOCALE_SLONGDATE,
    TIME_NOSECONDS,
};
use windows::Win32::Security::Authentication::Identity::{GetUserNameExW, NameDisplay};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use crate::menubar::calendar::Today;

/// The clock as macOS shows it, in the user's language and with their
/// 12- or 24-hour preference: "Sun 22 Nov  14:05".
pub fn clock() -> String {
    let date = format_with(|buffer| {
        let pattern = HSTRING::from(date_pattern());
        // SAFETY: null locale and date mean the user's locale and now; the
        // buffer is a live slice the call writes within.
        unsafe {
            GetDateFormatEx(
                PCWSTR::null(),
                Default::default(),
                None,
                &pattern,
                buffer,
                PCWSTR::null(),
            )
        }
    });
    let time = format_with(|buffer| {
        // SAFETY: as above, with the user's own time format.
        unsafe { GetTimeFormatEx(PCWSTR::null(), TIME_NOSECONDS, None, PCWSTR::null(), buffer) }
    });
    format!("{date}  {time}")
}

fn date_pattern() -> &'static str {
    let long_date = format_with(|buffer| {
        // SAFETY: null locale means the user's; the buffer is live.
        unsafe { GetLocaleInfoEx(PCWSTR::null(), LOCALE_SLONGDATE, buffer) }
    });
    crate::menubar::layout::clock_date_pattern(&long_date)
}

/// Today's date, with month and weekday names in the user's language and
/// their first day of the week, for the calendar under the clock.
pub fn today() -> Today {
    // SAFETY: takes no arguments.
    let now = unsafe { GetLocalTime() };
    let format = |date: &SYSTEMTIME, pattern: &str| {
        let pattern = HSTRING::from(pattern);
        format_with(|buffer| {
            // SAFETY: a null locale means the user's; the date, pattern and
            // buffer are live for the call.
            unsafe {
                GetDateFormatEx(
                    PCWSTR::null(),
                    Default::default(),
                    Some(date),
                    &pattern,
                    buffer,
                    PCWSTR::null(),
                )
            }
        })
    };
    // 1 January 2023 was a Sunday.
    let weekday_letters = std::array::from_fn(|offset| {
        let date = SYSTEMTIME {
            wYear: 2023,
            wMonth: 1,
            wDay: 1 + offset as u16,
            ..Default::default()
        };
        format(&date, "ddd")
            .chars()
            .next()
            .map(String::from)
            .unwrap_or_default()
    });
    let first = format_with(|buffer| {
        // SAFETY: a null locale means the user's; the buffer is live.
        unsafe { GetLocaleInfoEx(PCWSTR::null(), LOCALE_IFIRSTDAYOFWEEK, buffer) }
    });
    // Windows counts from Monday (0) to Sunday (6).
    let first_weekday = first.trim().parse::<u32>().map_or(0, |day| (day + 1) % 7);
    Today {
        year: i32::from(now.wYear),
        month: u32::from(now.wMonth),
        day: u32::from(now.wDay),
        month_name: format(&now, "MMMM"),
        weekday_letters,
        first_weekday,
    }
}

/// Calls a Windows formatter that fills a UTF-16 buffer and returns the
/// count written including the terminator, or 0 on failure.
fn format_with(call: impl FnOnce(Option<&mut [u16]>) -> i32) -> String {
    let mut buffer = [0u16; 128];
    let written = call(Some(&mut buffer));
    let len = (written.max(1) as usize - 1).min(buffer.len());
    String::from_utf16_lossy(&buffer[..len])
}

/// The signed-in person's name as Windows displays it, or their account
/// name if it has none.
pub fn user_name() -> String {
    let mut buffer = [0u16; 256];
    let mut size = buffer.len() as u32;
    // SAFETY: the buffer and its size are live; on success `size` is the
    // count written without the terminator.
    let ok = unsafe { GetUserNameExW(NameDisplay, Some(PWSTR(buffer.as_mut_ptr())), &mut size) };
    let display = ok
        .then(|| String::from_utf16_lossy(&buffer[..(size as usize).min(buffer.len())]))
        .filter(|name| !name.trim().is_empty());
    display
        .or_else(|| std::env::var("USERNAME").ok())
        .unwrap_or_else(|| "User".into())
}

/// A program's own description of itself (the "File description" in its
/// properties), such as "Google Chrome" for chrome.exe.
pub fn describe_executable(path: &str) -> Option<String> {
    let path = HSTRING::from(path);
    // SAFETY: the version block is allocated at the size Windows asks for
    // and only read through VerQueryValue, whose pointers point into it and
    // are used before it is dropped.
    unsafe {
        let size = GetFileVersionInfoSizeW(&path, None);
        if size == 0 {
            return None;
        }
        let mut block = vec![0u8; size as usize];
        GetFileVersionInfoW(&path, None, size, block.as_mut_ptr().cast()).ok()?;

        let mut pointer = std::ptr::null_mut();
        let mut len = 0;
        let translations: &[u16] = if VerQueryValueW(
            block.as_ptr().cast(),
            w!("\\VarFileInfo\\Translation"),
            &mut pointer,
            &mut len,
        )
        .as_bool()
            && len >= 4
        {
            std::slice::from_raw_parts(pointer.cast::<u16>(), len as usize / 2)
        } else {
            // US English, Unicode: the most common.
            &[0x0409, 0x04B0]
        };
        translations.as_chunks::<2>().0.iter().find_map(|pair| {
            let query = HSTRING::from(format!(
                "\\StringFileInfo\\{:04x}{:04x}\\FileDescription",
                pair[0], pair[1]
            ));
            let mut pointer = std::ptr::null_mut();
            let mut len = 0;
            if !VerQueryValueW(block.as_ptr().cast(), &query, &mut pointer, &mut len).as_bool()
                || len == 0
            {
                return None;
            }
            let text = std::slice::from_raw_parts(pointer.cast::<u16>(), len as usize);
            let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
            let name = String::from_utf16_lossy(&text[..end]).trim().to_string();
            (!name.is_empty()).then_some(name)
        })
    }
}
