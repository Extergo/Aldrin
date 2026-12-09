//! Andril's agent: a small DLL that Andril loads into explorer.exe to change
//! Explorer's own behaviour from inside it.
//!
//! Why inside: Task View, virtual desktops and Snap only run in a process
//! signed as part of Windows (see target/shell-research/FINDINGS.md, section
//! 8). Explorer has to stay the host; Andril changes what it does instead of
//! racing it from outside.
//!
//! What it does now: the Windows key and Ctrl+Esc reach Start through
//! `XamlLauncher::OnHotkeyInvoke` in twinui.pcshell.dll. The agent replaces
//! that function's entry with a jump to [`on_launcher_hotkey`], which does
//! nothing, so Start no longer opens; Andril's own keyboard hook opens the
//! Apps window on that key as before. Andril finds the function's address in
//! Microsoft's public symbols for the exact build loaded and passes it in
//! (see [`config`]).
//!
//! Lifecycle: on load, one thread reads the config, checks the build, patches
//! the function, signals ready and waits for the stop event; then it restores
//! the original bytes and unloads the DLL. If anything does not match, it
//! patches nothing and unloads.

mod config;

use std::ffi::c_void;
use std::io::Write;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HINSTANCE, HMODULE,
};
use windows::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows::Win32::System::LibraryLoader::{
    DisableThreadLibraryCalls, FreeLibraryAndExitThread, GetModuleHandleW,
};
use windows::Win32::System::Memory::{
    FILE_MAP_READ, MapViewOfFile, OpenFileMappingW, PAGE_EXECUTE_READWRITE, PAGE_PROTECTION_FLAGS,
    UnmapViewOfFile, VirtualProtect,
};
use windows::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
use windows::Win32::System::Threading::{
    CreateEventW, CreateThread, EVENT_MODIFY_STATE, GetCurrentProcess, INFINITE, OpenEventW,
    SetEvent, THREAD_CREATION_FLAGS, WaitForSingleObject,
};
use windows::core::{BOOL, PCWSTR, w};

use config::AgentConfig;

/// This DLL's own module handle, to unload it when done.
static MODULE: AtomicUsize = AtomicUsize::new(0);
/// How many times Start was kept from opening.
static SUPPRESSED: AtomicU32 = AtomicU32::new(0);

/// `jmp qword ptr [rip+0]` followed by the 8-byte target: 14 bytes, reaching
/// anywhere in the address space, touching no register.
const PATCH_LEN: usize = 14;

/// Replaces `long XamlLauncher::OnHotkeyInvoke(XamlLauncher*,
/// IMMERSIVELAUNCHERSHOWFLAGS)`. Returning S_OK without showing anything
/// keeps Start closed.
unsafe extern "system" fn on_launcher_hotkey(_launcher: *mut c_void, _flags: u32) -> i32 {
    SUPPRESSED.fetch_add(1, Ordering::Relaxed);
    0
}

#[unsafe(no_mangle)]
extern "system" fn DllMain(module: HINSTANCE, reason: u32, _reserved: *mut c_void) -> BOOL {
    if reason == DLL_PROCESS_ATTACH {
        MODULE.store(module.0 as usize, Ordering::Relaxed);
        // SAFETY: called under the loader lock with our own module handle;
        // the new thread starts only after DllMain returns, and nothing here
        // waits for it.
        unsafe {
            let _ = DisableThreadLibraryCalls(HMODULE(module.0));
            if let Ok(thread) = CreateThread(
                None,
                0,
                Some(agent_thread),
                None,
                THREAD_CREATION_FLAGS(0),
                None,
            ) {
                let _ = CloseHandle(thread);
            }
        }
    }
    true.into()
}

unsafe extern "system" fn agent_thread(_parameter: *mut c_void) -> u32 {
    run();
    log("unloading");
    let module = HMODULE(MODULE.load(Ordering::Relaxed) as *mut c_void);
    // SAFETY: unloads this DLL and ends this thread in one step, so no code
    // of ours runs after the unload. The hook has been removed by then.
    unsafe { FreeLibraryAndExitThread(module, 0) }
}

fn run() {
    log(&format!("loaded into process {}", std::process::id()));
    // SAFETY: creates a named event for this session; the handle is ours.
    let stop = unsafe {
        CreateEventW(
            None,
            true,
            false,
            PCWSTR(config::wide(config::STOP_EVENT).as_ptr()),
        )
    };
    let stop = match stop {
        // SAFETY: reads this thread's last error right after the call.
        Ok(handle) if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS => {
            log("another agent is already running here; doing nothing");
            // SAFETY: closes the handle we were just given.
            let _ = unsafe { CloseHandle(handle) };
            signal_ready();
            return;
        }
        Ok(handle) => handle,
        Err(error) => {
            log(&format!("could not create the stop event: {error}"));
            signal_ready();
            return;
        }
    };

    let patch = read_config().and_then(|config| install(&config));
    signal_ready();
    match patch {
        Ok(patch) => {
            log("Start's Windows-key path is now Andril's");
            // SAFETY: waits on our own event handle.
            unsafe { WaitForSingleObject(stop, INFINITE) };
            patch.remove();
            // Let any call that was already inside the replacement return
            // before the DLL goes away.
            std::thread::sleep(std::time::Duration::from_millis(200));
            log(&format!(
                "hook removed; Start was kept closed {} time(s)",
                SUPPRESSED.load(Ordering::Relaxed)
            ));
        }
        Err(reason) => log(&format!("not patching: {reason}")),
    }
    // SAFETY: closes our own handle.
    let _ = unsafe { CloseHandle(stop) };
}

fn signal_ready() {
    // SAFETY: opens Andril's named event, sets it and closes the handle.
    unsafe {
        if let Ok(ready) = OpenEventW(
            EVENT_MODIFY_STATE,
            false,
            PCWSTR(config::wide(config::READY_EVENT).as_ptr()),
        ) {
            let _ = SetEvent(ready);
            let _ = CloseHandle(ready);
        }
    }
}

fn read_config() -> Result<AgentConfig, String> {
    // SAFETY: maps Andril's shared block read-only, copies one
    // `AgentConfig` out of it and unmaps it. The block is at least that
    // large because Andril created it with that size.
    unsafe {
        let mapping = OpenFileMappingW(
            FILE_MAP_READ.0,
            false,
            PCWSTR(config::wide(config::CONFIG_NAME).as_ptr()),
        )
        .map_err(|e| format!("no configuration from Andril ({e})"))?;
        let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, size_of::<AgentConfig>());
        let result = if view.Value.is_null() {
            Err("could not read the configuration".to_string())
        } else {
            let config = std::ptr::read_unaligned(view.Value as *const AgentConfig);
            let _ = UnmapViewOfFile(view);
            Ok(config)
        };
        let _ = CloseHandle(mapping);
        let config = result?;
        if config.magic != config::MAGIC || config.version != config::VERSION {
            return Err(format!(
                "configuration version {} does not match this agent ({})",
                config.version,
                config::VERSION
            ));
        }
        Ok(config)
    }
}

/// A function entry overwritten with a jump, and what was there before.
struct Patch {
    target: *mut u8,
    original: [u8; PATCH_LEN],
}

impl Patch {
    fn remove(&self) {
        // SAFETY: `target` is the start of a function in a loaded module
        // that we patched ourselves; the same 14 bytes are written back.
        unsafe { write_code(self.target, &self.original) };
    }
}

fn install(config: &AgentConfig) -> Result<Patch, String> {
    // SAFETY: twinui.pcshell.dll stays loaded for the life of explorer.exe.
    // Its PE headers are read at their documented offsets, and the target is
    // checked to lie inside the image before anything is written.
    unsafe {
        let module = GetModuleHandleW(w!("twinui.pcshell.dll"))
            .map_err(|_| "twinui.pcshell.dll is not loaded".to_string())?;
        let base = module.0 as *const u8;
        let nt = base.add(read_u32(base, 0x3C) as usize);
        let timestamp = read_u32(nt, 8);
        let size = read_u32(nt, 24 + 56);
        if timestamp != config.twinui_timestamp || size != config.twinui_size {
            return Err(format!(
                "twinui.pcshell.dll is a different build ({timestamp:#x}/{size:#x}, \
                 expected {:#x}/{:#x})",
                config.twinui_timestamp, config.twinui_size
            ));
        }
        let rva = config.launcher_hotkey_rva as usize;
        if rva == 0 || rva + PATCH_LEN > size as usize {
            return Err(format!("address {rva:#x} is outside twinui.pcshell.dll"));
        }
        let target = base.add(rva) as *mut u8;
        let mut original = [0u8; PATCH_LEN];
        std::ptr::copy_nonoverlapping(target, original.as_mut_ptr(), PATCH_LEN);
        if original.starts_with(&[0xFF, 0x25, 0, 0, 0, 0]) {
            return Err("XamlLauncher::OnHotkeyInvoke is already patched".into());
        }

        let [a0, a1, a2, a3, a4, a5, a6, a7] =
            (on_launcher_hotkey as *const () as usize as u64).to_le_bytes();
        let jump: [u8; PATCH_LEN] = [0xFF, 0x25, 0, 0, 0, 0, a0, a1, a2, a3, a4, a5, a6, a7];
        write_code(target, &jump);
        log(&format!(
            "patched XamlLauncher::OnHotkeyInvoke at twinui.pcshell+{rva:#x} (was {})",
            hex(&original)
        ));
        Ok(Patch { target, original })
    }
}

/// Writes `bytes` over code at `target`.
///
/// # Safety
/// `target` must point at `bytes.len()` bytes of code in a loaded module,
/// and replacing them must leave valid code.
unsafe fn write_code(target: *mut u8, bytes: &[u8]) {
    let mut old = PAGE_PROTECTION_FLAGS(0);
    // SAFETY: per this function's contract.
    unsafe {
        if VirtualProtect(
            target as *const c_void,
            bytes.len(),
            PAGE_EXECUTE_READWRITE,
            &mut old,
        )
        .is_err()
        {
            log("VirtualProtect failed; code left unchanged");
            return;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), target, bytes.len());
        let mut ignored = PAGE_PROTECTION_FLAGS(0);
        let _ = VirtualProtect(target as *const c_void, bytes.len(), old, &mut ignored);
        let _ = FlushInstructionCache(
            GetCurrentProcess(),
            Some(target as *const c_void),
            bytes.len(),
        );
    }
}

/// # Safety
/// `base + offset` must be readable for four bytes.
unsafe fn read_u32(base: *const u8, offset: usize) -> u32 {
    // SAFETY: per this function's contract.
    unsafe { std::ptr::read_unaligned(base.add(offset) as *const u32) }
}

fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Appends a line to %LOCALAPPDATA%\Andril\agent.log. Never fails loudly.
fn log(text: &str) {
    let Some(root) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let path = std::path::PathBuf::from(root)
        .join("Andril")
        .join("agent.log");
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let _ = writeln!(file, "{seconds}  {text}");
    }
}
