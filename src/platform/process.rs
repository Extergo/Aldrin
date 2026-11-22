//! Process-level setup and coordination.

use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Threading::{
    CreateMutexW, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::core::w;

/// One-time setup for the UI thread. Call before creating any window.
pub fn init() {
    // SAFETY: both calls configure the current process/thread and are made
    // once, before any window or COM object exists.
    unsafe {
        if let Err(error) =
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
        {
            log::warn!("could not enable per-monitor DPI awareness: {error}");
        }
        if let Err(error) = CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok() {
            log::warn!("could not initialise COM: {error}");
        }
    }
}

/// COM, initialised on the current thread for as long as this lives. For
/// worker threads; the UI thread is set up once by [`init`].
pub struct Apartment(());

impl Apartment {
    pub fn enter() -> windows::core::Result<Self> {
        // SAFETY: initialises COM on this thread. Every success, including
        // S_FALSE for an already-initialised thread, is balanced on drop.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok()?;
        Ok(Self(()))
    }

    /// For a worker thread that waits on Windows Runtime operations, which
    /// a single-threaded apartment without a message loop must not do.
    pub fn enter_multithreaded() -> windows::core::Result<Self> {
        // SAFETY: as above, for the multithreaded apartment.
        unsafe { CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) }.ok()?;
        Ok(Self(()))
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: balances this thread's successful initialisation.
        unsafe { windows::Win32::System::Com::CoUninitialize() };
    }
}

/// Proof that this is the only running Andril in the session.
pub struct SingleInstance(HANDLE);

impl SingleInstance {
    /// `None` if another instance already holds the lock.
    pub fn acquire() -> Option<Self> {
        // SAFETY: the name is a constant; the handle is owned by the returned
        // value and closed on drop.
        unsafe {
            let handle = CreateMutexW(None, false, w!("Local\\Andril.SingleInstance")).ok()?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(handle);
                return None;
            }
            Some(Self(handle))
        }
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by `acquire` and is closed only here.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Blocks until the process with this id has exited. Returns immediately if
/// it is already gone.
pub fn wait_for_exit(process_id: u32) {
    // SAFETY: the handle is used only for the wait and closed afterwards.
    unsafe {
        if let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, process_id) {
            WaitForSingleObject(process, INFINITE);
            let _ = CloseHandle(process);
        }
    }
}
