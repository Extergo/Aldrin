//! Sleep, restart, shut down, lock and log out, as on the macOS system
//! menu, including its "Are you sure?" dialog that goes ahead by itself
//! after a minute.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LUID, S_FALSE, S_OK, WPARAM};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
    SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::{
    EWX_LOGOFF, EWX_POWEROFF, EWX_REBOOT, EWX_SHUTDOWN, ExitWindowsEx, LockWorkStation,
    SHTDN_REASON_FLAG_PLANNED, SHTDN_REASON_MAJOR_OTHER,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Controls::{
    TASKDIALOG_BUTTON, TASKDIALOG_NOTIFICATIONS, TASKDIALOGCONFIG, TDCBF_CANCEL_BUTTON,
    TDE_CONTENT, TDF_ALLOW_DIALOG_CANCELLATION, TDF_CALLBACK_TIMER, TDM_CLICK_BUTTON,
    TDM_UPDATE_ELEMENT_TEXT, TDN_TIMER, TaskDialogIndirect,
};
use windows::Win32::UI::WindowsAndMessaging::SendMessageW;
use windows::core::{HRESULT, HSTRING, PCWSTR};

use crate::menubar::power::Power;

/// The id of the dialog's action button ("Shut Down" and so on).
const GO: i32 = 100;
/// How long the dialog waits before going ahead, as on macOS.
const COUNTDOWN: Duration = Duration::from_secs(60);

/// Asks first if `power` is one macOS asks about, then carries it out.
/// `owner` is the window the dialog belongs to.
pub fn perform(power: Power, owner: super::window::Window) {
    if let Some(question) = power.question()
        && !confirm(owner, power, question)
    {
        log::info!("{power:?}: cancelled");
        return;
    }
    log::info!("{power:?}");
    let result = match power {
        Power::Lock => {
            // SAFETY: takes no arguments.
            unsafe { LockWorkStation() }
        }
        Power::Sleep => {
            enable_shutdown_privilege();
            // SAFETY: plain flags. Sleep, not hibernate; wake events allowed.
            if unsafe { SetSuspendState(false, false, false) } {
                Ok(())
            } else {
                Err(windows::core::Error::from_thread())
            }
        }
        Power::LogOut => exit(EWX_LOGOFF),
        Power::Restart => {
            enable_shutdown_privilege();
            exit(EWX_REBOOT)
        }
        Power::ShutDown => {
            enable_shutdown_privilege();
            exit(EWX_SHUTDOWN | EWX_POWEROFF)
        }
    };
    if let Err(error) = result {
        log::error!("{power:?} failed: {error}");
    }
}

fn exit(flags: windows::Win32::System::Shutdown::EXIT_WINDOWS_FLAGS) -> windows::core::Result<()> {
    // SAFETY: plain flags. Apps are asked to close, not forced.
    unsafe { ExitWindowsEx(flags, SHTDN_REASON_MAJOR_OTHER | SHTDN_REASON_FLAG_PLANNED) }
}

/// Restarting, shutting down and sleeping need the shutdown privilege,
/// which every interactive user holds but has switched off by default.
fn enable_shutdown_privilege() {
    // SAFETY: opens this process's own token, adjusts one privilege on it
    // with structures that live across the calls, and closes it.
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        )
        .is_err()
        {
            return;
        }
        let mut luid = LUID::default();
        if LookupPrivilegeValueW(PCWSTR::null(), SE_SHUTDOWN_NAME, &mut luid).is_ok() {
            let privileges = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES {
                    Luid: luid,
                    Attributes: SE_PRIVILEGE_ENABLED,
                }],
            };
            if let Err(error) =
                AdjustTokenPrivileges(token, false, Some(&privileges), 0, None, None)
            {
                log::warn!("could not enable the shutdown privilege: {error}");
            }
        }
        let _ = CloseHandle(token);
    }
}

/// What the countdown needs while the dialog is up.
struct Countdown {
    power: Power,
    started: Instant,
    shown: u64,
}

fn confirm(owner: super::window::Window, power: Power, question: &str) -> bool {
    let question = HSTRING::from(question);
    let action = HSTRING::from(power.action());
    let content = HSTRING::from(power.countdown(COUNTDOWN.as_secs()));
    let buttons = [TASKDIALOG_BUTTON {
        nButtonID: GO,
        pszButtonText: PCWSTR(action.as_ptr()),
    }];
    let mut countdown = Countdown {
        power,
        started: Instant::now(),
        shown: COUNTDOWN.as_secs(),
    };
    let config = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        hwndParent: HWND(owner.raw() as *mut core::ffi::c_void),
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION | TDF_CALLBACK_TIMER,
        dwCommonButtons: TDCBF_CANCEL_BUTTON,
        pszWindowTitle: PCWSTR(action.as_ptr()),
        pszMainInstruction: PCWSTR(question.as_ptr()),
        pszContent: PCWSTR(content.as_ptr()),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: GO,
        pfCallback: Some(on_dialog),
        lpCallbackData: (&raw mut countdown) as isize,
        ..Default::default()
    };
    let mut chosen = 0;
    // SAFETY: the config, its strings, its buttons and the countdown all
    // outlive the call, which runs the dialog to completion.
    match unsafe { TaskDialogIndirect(&config, Some(&mut chosen), None, None) } {
        Ok(()) => chosen == GO,
        Err(error) => {
            log::error!("could not ask before {power:?}: {error}");
            false
        }
    }
}

unsafe extern "system" fn on_dialog(
    dialog: HWND,
    notification: TASKDIALOG_NOTIFICATIONS,
    _wparam: WPARAM,
    _lparam: LPARAM,
    data: isize,
) -> HRESULT {
    if notification != TDN_TIMER {
        return S_OK;
    }
    // SAFETY: `data` is the Countdown that `confirm` keeps alive while the
    // dialog runs; it is only touched on this, the dialog's, thread.
    let countdown = unsafe { &mut *(data as *mut Countdown) };
    let left = COUNTDOWN
        .saturating_sub(countdown.started.elapsed())
        .as_secs_f32()
        .ceil() as u64;
    if left == 0 {
        // SAFETY: presses the dialog's own action button.
        unsafe {
            SendMessageW(
                dialog,
                TDM_CLICK_BUTTON.0 as u32,
                Some(WPARAM(GO as usize)),
                None,
            )
        };
        return S_FALSE;
    }
    if left != countdown.shown {
        countdown.shown = left;
        let text = HSTRING::from(countdown.power.countdown(left));
        // SAFETY: the text outlives the synchronous message.
        unsafe {
            SendMessageW(
                dialog,
                TDM_UPDATE_ELEMENT_TEXT.0 as u32,
                Some(WPARAM(TDE_CONTENT.0 as usize)),
                Some(LPARAM(text.as_ptr() as isize)),
            )
        };
    }
    S_OK
}
