//! Loading Andril's agent (agent/) into explorer.exe, and taking it out.
//!
//! The agent changes Explorer's own behaviour from inside: for now it stops
//! the Windows key from opening Start. It needs the address of one function
//! in twinui.pcshell.dll, which Andril finds in Microsoft's public symbols
//! for the exact build installed: the PDB is downloaded once into
//! `%LOCALAPPDATA%\Andril\symbols` and read with DbgHelp.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::System::Com::Urlmon::URLDownloadToFileW;
use windows::Win32::System::Diagnostics::Debug::{
    IMAGEHLP_MODULEW64, MAX_SYM_NAME, SYMBOL_INFOW, SYMOPT_DEFERRED_LOADS, SYMOPT_EXACT_SYMBOLS,
    SYMOPT_FAIL_CRITICAL_ERRORS, SYMOPT_NO_PROMPTS, SYMOPT_UNDNAME, SymCleanup, SymFromNameW,
    SymGetModuleInfoW64, SymInitializeW, SymLoadModuleExW, SymSetOptions, WriteProcessMemory,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, TH32CS_SNAPMODULE,
    TH32CS_SNAPMODULE32,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_WRITE, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, MapViewOfFile,
    PAGE_READWRITE, UnmapViewOfFile, VirtualAllocEx, VirtualFreeEx,
};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Threading::{
    CreateEventW, CreateRemoteThread, EVENT_MODIFY_STATE, GetCurrentProcess, GetExitCodeThread,
    LPTHREAD_START_ROUTINE, OpenEventW, OpenProcess, PROCESS_CREATE_THREAD,
    PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE, SetEvent,
    WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};
use windows::core::{PCWSTR, s, w};

#[path = "../../agent/src/config.rs"]
mod config;

use config::AgentConfig;

/// The function the agent replaces.
const LAUNCHER_HOTKEY: &str = "XamlLauncher::OnHotkeyInvoke";

type Result<T> = std::result::Result<T, String>;

/// Keeps the agent in Explorer for as long as Andril runs, and takes it out
/// when Andril exits, leaving Explorer as it was found. (If Andril dies
/// instead, the guardian takes it out.)
pub struct Keeper {
    busy: Arc<AtomicBool>,
}

impl Keeper {
    pub fn start() -> Self {
        let keeper = Self {
            busy: Arc::new(AtomicBool::new(false)),
        };
        keeper.ensure();
        keeper
    }

    /// Loads the agent in the background unless it is already there. Call
    /// again whenever Explorer restarts. A fresh Explorer loads
    /// twinui.pcshell.dll a little after its taskbar, so this keeps trying
    /// for a while; the first run also downloads the symbols.
    pub fn ensure(&self) {
        if self.busy.swap(true, Ordering::AcqRel) {
            return;
        }
        let busy = Arc::clone(&self.busy);
        let spawned = std::thread::Builder::new()
            .name("agent loader".into())
            .spawn(move || {
                let _apartment = super::process::Apartment::enter();
                let mut last_error = String::new();
                for attempt in 0..LOAD_ATTEMPTS {
                    if attempt > 0 {
                        std::thread::sleep(LOAD_RETRY);
                    }
                    match turn_on() {
                        Ok(message) => {
                            log::info!("agent: {message}");
                            last_error.clear();
                            break;
                        }
                        Err(error) => last_error = error,
                    }
                }
                if !last_error.is_empty() {
                    log::warn!("agent: gave up loading it: {last_error}");
                }
                busy.store(false, Ordering::Release);
            });
        if let Err(error) = spawned {
            log::warn!("agent: no loader thread: {error}");
            self.busy.store(false, Ordering::Release);
        }
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        match turn_off() {
            Ok(message) => log::info!("agent: {message}"),
            Err(error) => log::warn!("agent: {error}"),
        }
    }
}

const LOAD_ATTEMPTS: u32 = 15;
const LOAD_RETRY: std::time::Duration = std::time::Duration::from_secs(2);

/// Loads the agent into the shell process if it is not there yet.
pub fn turn_on() -> Result<String> {
    let process_id = shell_process()?;
    if agent_loaded(process_id) {
        return Ok(format!(
            "the agent is already running in explorer.exe ({process_id})"
        ));
    }
    let dll = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .with_file_name(config::DLL_NAME);
    if !dll.is_file() {
        return Err(format!("{} is missing", dll.display()));
    }

    let twinui = system_dll("twinui.pcshell.dll")?;
    let image = ImageInfo::read(&twinui)?;
    let pdb = ensure_pdb(&image)?;
    let rva = resolve(&twinui, &image, &pdb, LAUNCHER_HOTKEY)?;
    log::info!("agent: {LAUNCHER_HOTKEY} is twinui.pcshell+{rva:#x}");

    let config = AgentConfig {
        magic: config::MAGIC,
        version: config::VERSION,
        twinui_timestamp: image.timestamp,
        twinui_size: image.size_of_image,
        launcher_hotkey_rva: rva,
        reserved: 0,
    };
    // Both must stay open until the agent has read the config and answered.
    let shared = SharedConfig::publish(&config)?;
    let ready = NamedEvent::create(config::READY_EVENT)?;
    inject(process_id, &dll)?;
    let answered = ready.wait(5000);
    drop(shared);
    if !answered {
        return Err("the agent did not answer; see %LOCALAPPDATA%\\Andril\\agent.log".into());
    }
    if !agent_loaded(process_id) {
        return Err("the agent declined to run; see %LOCALAPPDATA%\\Andril\\agent.log".into());
    }
    Ok(format!(
        "agent running in explorer.exe ({process_id}): the Windows key no longer opens Start \
         ({LAUNCHER_HOTKEY} at twinui.pcshell+{rva:#x})"
    ))
}

/// Everything `turn_on` does except loading the agent: finds the shell,
/// fetches the symbols and resolves the address.
pub fn check() -> Result<String> {
    let process_id = shell_process()?;
    let twinui = system_dll("twinui.pcshell.dll")?;
    let image = ImageInfo::read(&twinui)?;
    let pdb = ensure_pdb(&image)?;
    let rva = resolve(&twinui, &image, &pdb, LAUNCHER_HOTKEY)?;
    Ok(format!(
        "shell: explorer.exe ({process_id}); twinui.pcshell.dll {:#x}/{:#x}; {LAUNCHER_HOTKEY} at +{rva:#x}; symbols: {}",
        image.timestamp,
        image.size_of_image,
        pdb.display()
    ))
}

/// Asks the agent to undo its changes and unload, and waits for it to go.
pub fn turn_off() -> Result<String> {
    let process_id = shell_process()?;
    if !agent_loaded(process_id) {
        return Ok("the agent is not running".into());
    }
    // SAFETY: opens the agent's named event, sets it and closes the handle.
    unsafe {
        let name = config::wide(config::STOP_EVENT);
        let stop = OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(name.as_ptr()))
            .map_err(|e| format!("cannot reach the agent: {e}"))?;
        let _ = SetEvent(stop);
        let _ = CloseHandle(stop);
    }
    for _ in 0..30 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        if !agent_loaded(process_id) {
            return Ok("agent removed; Explorer is back to normal".into());
        }
    }
    Err("the agent was asked to stop but is still loaded".into())
}

pub fn status() -> Result<String> {
    let process_id = shell_process()?;
    Ok(if agent_loaded(process_id) {
        format!("the agent is running in explorer.exe ({process_id})")
    } else {
        format!("the agent is not running (shell: explorer.exe, {process_id})")
    })
}

/// The process that owns the shell window, which must be explorer.exe.
fn shell_process() -> Result<u32> {
    let mut process_id = 0;
    // SAFETY: reads the shell window's owner into a live local.
    unsafe { GetWindowThreadProcessId(GetShellWindow(), Some(&mut process_id)) };
    if process_id == 0 {
        return Err("there is no shell window in this session".into());
    }
    let name = process_modules(process_id)
        .into_iter()
        .next()
        .map(|(name, _)| name)
        .unwrap_or_default();
    if !name.eq_ignore_ascii_case("explorer.exe") {
        return Err(format!("the shell is {name:?}, not explorer.exe"));
    }
    Ok(process_id)
}

fn agent_loaded(process_id: u32) -> bool {
    process_modules(process_id)
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case(config::DLL_NAME))
}

/// The modules loaded in a process, executable first: (file name, path).
fn process_modules(process_id: u32) -> Vec<(String, String)> {
    let mut modules = Vec::new();
    // SAFETY: walks a snapshot we own with a correctly sized entry, then
    // closes it.
    unsafe {
        let Ok(snapshot) =
            CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, process_id)
        else {
            return modules;
        };
        let mut entry = MODULEENTRY32W {
            dwSize: size_of::<MODULEENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Module32FirstW(snapshot, &mut entry).is_ok();
        while more {
            modules.push((utf16(&entry.szModule), utf16(&entry.szExePath)));
            more = Module32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    modules
}

fn utf16(buffer: &[u16]) -> String {
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..len])
}

fn system_dll(name: &str) -> Result<PathBuf> {
    let mut buffer = [0u16; 260];
    // SAFETY: the buffer is valid for its whole length.
    let len = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
    if len == 0 || len > buffer.len() {
        return Err("cannot find the system directory".into());
    }
    Ok(PathBuf::from(String::from_utf16_lossy(&buffer[..len])).join(name))
}

/// Identity of a PE image: what the agent checks, and which PDB matches it.
struct ImageInfo {
    timestamp: u32,
    size_of_image: u32,
    pdb_name: String,
    /// GUID and age as the symbol server spells them.
    pdb_key: String,
}

impl ImageInfo {
    fn read(path: &Path) -> Result<Self> {
        let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let bad = || format!("{} is not a valid 64-bit PE image", path.display());
        let u16_at = |o: usize| -> Option<u16> {
            Some(u16::from_le_bytes(data.get(o..o + 2)?.try_into().ok()?))
        };
        let u32_at = |o: usize| -> Option<u32> {
            Some(u32::from_le_bytes(data.get(o..o + 4)?.try_into().ok()?))
        };
        let nt = u32_at(0x3C).ok_or_else(bad)? as usize;
        if u32_at(nt) != Some(0x4550) || u16_at(nt + 24) != Some(0x20B) {
            return Err(bad());
        }
        let sections = u16_at(nt + 6).ok_or_else(bad)? as usize;
        let optional_size = u16_at(nt + 20).ok_or_else(bad)? as usize;
        let optional = nt + 24;
        let timestamp = u32_at(nt + 8).ok_or_else(bad)?;
        let size_of_image = u32_at(optional + 56).ok_or_else(bad)?;
        // Data directory 6: debug.
        let debug_rva = u32_at(optional + 112 + 6 * 8).ok_or_else(bad)?;
        let debug_size = u32_at(optional + 112 + 6 * 8 + 4).ok_or_else(bad)?;
        let section_table = optional + optional_size;
        let file_offset = |rva: u32| -> Option<usize> {
            (0..sections).find_map(|i| {
                let s = section_table + i * 40;
                let virtual_size = u32_at(s + 8)?;
                let virtual_address = u32_at(s + 12)?;
                let raw_size = u32_at(s + 16)?;
                let raw_pointer = u32_at(s + 20)?;
                let span = virtual_size.max(raw_size);
                (virtual_address <= rva && rva < virtual_address + span)
                    .then(|| (raw_pointer + rva - virtual_address) as usize)
            })
        };
        let debug = file_offset(debug_rva).ok_or_else(bad)?;
        for entry in (0..debug_size as usize / 28).map(|i| debug + i * 28) {
            // IMAGE_DEBUG_TYPE_CODEVIEW with an "RSDS" record.
            if u32_at(entry + 12) != Some(2) {
                continue;
            }
            let record = u32_at(entry + 24).ok_or_else(bad)? as usize;
            if data.get(record..record + 4) != Some(b"RSDS") {
                continue;
            }
            let guid = data.get(record + 4..record + 20).ok_or_else(bad)?;
            let age = u32_at(record + 20).ok_or_else(bad)?;
            let name_bytes = data.get(record + 24..).ok_or_else(bad)?;
            let name_len = name_bytes.iter().position(|&b| b == 0).ok_or_else(bad)?;
            let pdb_name = String::from_utf8_lossy(&name_bytes[..name_len]).into_owned();
            let d1 = u32::from_le_bytes(guid[0..4].try_into().map_err(|_| bad())?);
            let d2 = u16::from_le_bytes(guid[4..6].try_into().map_err(|_| bad())?);
            let d3 = u16::from_le_bytes(guid[6..8].try_into().map_err(|_| bad())?);
            let d4: String = guid[8..16].iter().map(|b| format!("{b:02X}")).collect();
            return Ok(Self {
                timestamp,
                size_of_image,
                pdb_key: format!("{d1:08X}{d2:04X}{d3:04X}{d4}{age:X}"),
                pdb_name: Path::new(&pdb_name)
                    .file_name()
                    .map_or(pdb_name.clone(), |n| n.to_string_lossy().into_owned()),
            });
        }
        Err(format!("{} names no PDB", path.display()))
    }
}

/// The matching PDB in the local cache, downloaded from Microsoft's public
/// symbol server the first time.
fn ensure_pdb(image: &ImageInfo) -> Result<PathBuf> {
    let root = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not set")?;
    let dir = PathBuf::from(root)
        .join("Andril")
        .join("symbols")
        .join(&image.pdb_name)
        .join(&image.pdb_key);
    let path = dir.join(&image.pdb_name);
    if is_pdb(&path) {
        return Ok(path);
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let url = format!(
        "https://msdl.microsoft.com/download/symbols/{0}/{1}/{0}",
        image.pdb_name, image.pdb_key
    );
    log::info!("agent: downloading {url}");
    let url_wide = config::wide(&url);
    let path_wide = config::wide(&path.to_string_lossy());
    // SAFETY: both strings are null-terminated and outlive the call, which
    // blocks until the file is written.
    unsafe {
        URLDownloadToFileW(
            None,
            PCWSTR(url_wide.as_ptr()),
            PCWSTR(path_wide.as_ptr()),
            0,
            None,
        )
    }
    .map_err(|e| format!("could not download {url}: {e}"))?;
    if !is_pdb(&path) {
        let _ = std::fs::remove_file(&path);
        return Err(format!("{url} did not return a PDB"));
    }
    Ok(path)
}

fn is_pdb(path: &Path) -> bool {
    use std::io::Read;
    let mut header = [0u8; 24];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut header))
        .is_ok_and(|()| header.starts_with(b"Microsoft C/C++ MSF 7.00"))
}

/// The RVA of `symbol` in `image`, from the PDB next to it in the cache.
fn resolve(image_path: &Path, image: &ImageInfo, pdb: &Path, symbol: &str) -> Result<u32> {
    const BASE: u64 = 0x1_0000_0000;
    let search = config::wide(&pdb.parent().map(Path::to_string_lossy).unwrap_or_default());
    let image_wide = config::wide(&image_path.to_string_lossy());
    let name = config::wide(symbol);
    // SAFETY: DbgHelp is used single-threaded with our own pseudo process
    // handle; every buffer outlives the call that reads or fills it, and the
    // session is cleaned up on every path.
    unsafe {
        let process = GetCurrentProcess();
        SymSetOptions(
            SYMOPT_UNDNAME
                | SYMOPT_DEFERRED_LOADS
                | SYMOPT_EXACT_SYMBOLS
                | SYMOPT_FAIL_CRITICAL_ERRORS
                | SYMOPT_NO_PROMPTS,
        );
        SymInitializeW(process, PCWSTR(search.as_ptr()), false)
            .map_err(|e| format!("DbgHelp: {e}"))?;
        let result = (|| {
            let base = SymLoadModuleExW(
                process,
                None,
                PCWSTR(image_wide.as_ptr()),
                PCWSTR::null(),
                BASE,
                image.size_of_image,
                None,
                Default::default(),
            );
            if base == 0 {
                return Err("DbgHelp could not load twinui.pcshell.dll".to_string());
            }
            // Room for the name after the fixed part of SYMBOL_INFOW.
            let mut buffer =
                vec![0u64; (size_of::<SYMBOL_INFOW>() + MAX_SYM_NAME as usize * 2) / 8 + 1];
            let info = buffer.as_mut_ptr() as *mut SYMBOL_INFOW;
            (*info).SizeOfStruct = size_of::<SYMBOL_INFOW>() as u32;
            (*info).MaxNameLen = MAX_SYM_NAME;
            SymFromNameW(process, PCWSTR(name.as_ptr()), info)
                .map_err(|e| format!("{symbol} not found in the symbols: {e}"))?;
            let mut module = IMAGEHLP_MODULEW64 {
                SizeOfStruct: size_of::<IMAGEHLP_MODULEW64>() as u32,
                ..Default::default()
            };
            if SymGetModuleInfoW64(process, base, &mut module).is_err()
                || module.PdbUnmatched.as_bool()
            {
                return Err("the PDB does not match this twinui.pcshell.dll".to_string());
            }
            let rva = (*info).Address.wrapping_sub(base);
            u32::try_from(rva).map_err(|_| format!("{symbol} resolved outside the image"))
        })();
        let _ = SymCleanup(process);
        result
    }
}

/// The agent's configuration, shared under its well-known name.
struct SharedConfig(HANDLE);

impl SharedConfig {
    fn publish(config: &AgentConfig) -> Result<Self> {
        let name = config::wide(config::CONFIG_NAME);
        // SAFETY: creates a page-file-backed mapping of exactly one
        // AgentConfig, writes it through a view and unmaps the view; the
        // mapping lives until this value is dropped.
        unsafe {
            let mapping = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                size_of::<AgentConfig>() as u32,
                PCWSTR(name.as_ptr()),
            )
            .map_err(|e| format!("cannot share the configuration: {e}"))?;
            let view = MapViewOfFile(mapping, FILE_MAP_WRITE, 0, 0, size_of::<AgentConfig>());
            if view.Value.is_null() {
                let _ = CloseHandle(mapping);
                return Err("cannot write the configuration".into());
            }
            std::ptr::write_unaligned(view.Value as *mut AgentConfig, *config);
            let _ = UnmapViewOfFile(view);
            Ok(Self(mapping))
        }
    }
}

impl Drop for SharedConfig {
    fn drop(&mut self) {
        // SAFETY: closes the mapping handle we own.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

struct NamedEvent(HANDLE);

impl NamedEvent {
    fn create(name: &str) -> Result<Self> {
        let name = config::wide(name);
        // SAFETY: creates (or opens) a named auto-reset event we then own.
        unsafe { CreateEventW(None, false, false, PCWSTR(name.as_ptr())) }
            .map(Self)
            .map_err(|e| format!("cannot create an event: {e}"))
    }

    fn wait(&self, milliseconds: u32) -> bool {
        // SAFETY: waits on our own handle.
        unsafe { WaitForSingleObject(self.0, milliseconds) }.0 == 0
    }
}

impl Drop for NamedEvent {
    fn drop(&mut self) {
        // SAFETY: closes the handle we own.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Loads `dll` into the process: `LoadLibraryW(path)` on a new thread there.
/// kernel32 is mapped at the same address in every process of a session, so
/// our own `LoadLibraryW` address is valid in Explorer too.
fn inject(process_id: u32, dll: &Path) -> Result<()> {
    let path = config::wide(&dll.to_string_lossy());
    let bytes = path.len() * 2;
    // SAFETY: the remote buffer is allocated, written, used by the remote
    // thread and freed only after that thread has finished; every handle is
    // closed.
    unsafe {
        let load_library = GetProcAddress(
            GetModuleHandleW(w!("kernel32.dll")).map_err(|e| e.to_string())?,
            s!("LoadLibraryW"),
        )
        .ok_or("LoadLibraryW not found")?;
        let process = OpenProcess(
            PROCESS_CREATE_THREAD
                | PROCESS_VM_OPERATION
                | PROCESS_VM_WRITE
                | PROCESS_VM_READ
                | PROCESS_QUERY_INFORMATION,
            false,
            process_id,
        )
        .map_err(|e| format!("cannot open explorer.exe: {e}"))?;
        let result = (|| {
            let remote = VirtualAllocEx(
                process,
                None,
                bytes,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_READWRITE,
            );
            if remote.is_null() {
                return Err("cannot allocate memory in explorer.exe".to_string());
            }
            let outcome = (|| {
                WriteProcessMemory(process, remote, path.as_ptr() as *const c_void, bytes, None)
                    .map_err(|e| format!("cannot write to explorer.exe: {e}"))?;
                let start: LPTHREAD_START_ROUTINE = Some(std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    unsafe extern "system" fn(*mut c_void) -> u32,
                >(load_library));
                let thread = CreateRemoteThread(process, None, 0, start, Some(remote), 0, None)
                    .map_err(|e| format!("cannot start a thread in explorer.exe: {e}"))?;
                WaitForSingleObject(thread, 10_000);
                let mut code = 0;
                let _ = GetExitCodeThread(thread, &mut code);
                let _ = CloseHandle(thread);
                // The exit code is the low half of the module handle: zero
                // means LoadLibraryW failed.
                if code == 0 {
                    return Err("explorer.exe could not load the agent".to_string());
                }
                Ok(())
            })();
            let _ = VirtualFreeEx(process, remote, 0, MEM_RELEASE);
            outcome
        })();
        let _ = CloseHandle(process);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_pdb_identity_of_a_system_dll() {
        let info = ImageInfo::read(&system_dll("twinui.pcshell.dll").unwrap()).unwrap();
        assert_eq!(info.pdb_name, "twinui.pcshell.pdb");
        assert_eq!(info.pdb_key.len(), 33);
        assert!(info.size_of_image > 0);
    }

    #[test]
    fn config_layout_is_stable() {
        assert_eq!(size_of::<AgentConfig>(), 24);
    }
}
