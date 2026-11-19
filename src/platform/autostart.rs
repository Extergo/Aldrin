//! Starting Andril when the user signs in.
//!
//! This is the standard per-user mechanism: a value under
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`. It needs no admin
//! rights, shows up in Task Manager's "Startup apps" where the user can
//! switch it off, and is the only thing Andril ever writes to the registry.

use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW,
};
use windows::core::{HSTRING, PCWSTR, Result, w};

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const VALUE_NAME: PCWSTR = w!("Andril");

/// Registers `command` to run at sign-in, replacing any earlier registration.
pub fn enable(command: &str) -> Result<()> {
    let command = HSTRING::from(command);
    // REG_SZ data is UTF-16 including the terminating null, sized in bytes.
    let bytes = (command.len() + 1) * size_of::<u16>();
    // SAFETY: an HSTRING's buffer is null-terminated, so `bytes` bytes are
    // readable from its pointer; the key and value names are constants.
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            VALUE_NAME,
            REG_SZ.0,
            Some(command.as_ptr().cast()),
            bytes as u32,
        )
        .ok()
    }
}

/// Removes the registration. Succeeds if there was none.
pub fn disable() -> Result<()> {
    // SAFETY: the key and value names are constants.
    let result = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE_NAME) };
    if result == windows::Win32::Foundation::ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    result.ok()
}
