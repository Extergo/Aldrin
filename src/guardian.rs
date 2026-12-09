//! A second process whose only job is to put Explorer back the way it was if
//! the main one dies without doing so (a crash, or being killed from Task
//! Manager): the taskbar shown, and Andril's agent taken out of Explorer, so
//! the Windows key opens Start again.
//!
//! It is this same executable started with the `guardian` command. It waits
//! on the main process and restores when it exits, for any reason. After a
//! clean exit that restore is a harmless repeat.

use std::process::Command;

use crate::platform::{agent, process, taskbar};

/// Starts a guardian for the current process. `auto_hide` is the user's own
/// taskbar setting, which the guardian will put back.
pub fn spawn(auto_hide: bool) {
    let spawned = std::env::current_exe().and_then(|exe| {
        Command::new(exe)
            .args([
                "guardian",
                &std::process::id().to_string(),
                if auto_hide { "1" } else { "0" },
            ])
            .spawn()
    });
    match spawned {
        Ok(child) => log::info!("guardian started (pid {})", child.id()),
        Err(error) => log::error!(
            "no guardian: {error}. If Andril is killed, run `andril restore` to get the taskbar back"
        ),
    }
}

/// The guardian's whole life.
pub fn watch(process_id: u32, auto_hide: bool) {
    process::wait_for_exit(process_id);
    taskbar::restore(auto_hide);
    // After a clean exit the agent is already gone and this does nothing.
    let _ = agent::turn_off();
}
