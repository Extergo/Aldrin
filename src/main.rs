//! Andril: a macOS-style dock that replaces the Windows taskbar.
//!
//! See README.md for the architecture. In short: `platform` is the only code
//! that talks to Windows, `apps` and `dock` hold the logic, and `app` wires
//! them together.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod apps;
mod cli;
mod dock;
mod geometry;
mod guardian;
mod logging;
mod menu;
mod pins;
#[allow(unsafe_code)]
mod platform;
mod render;
mod shelf;

use std::process::ExitCode;

use cli::Command;
use platform::process::SingleInstance;
use platform::{taskbar, window};

fn main() -> ExitCode {
    match cli::parse(std::env::args().skip(1)) {
        Ok(Command::Run) => run(),
        Ok(Command::Quit) => {
            window::close_running_instance();
            ExitCode::SUCCESS
        }
        Ok(Command::Restore) => {
            // A running instance restores the user's real setting as it
            // exits. With none running that setting is unknown, so fall back
            // to the Windows default: taskbar always visible.
            if !window::close_running_instance() {
                taskbar::restore(false);
            }
            ExitCode::SUCCESS
        }
        Ok(Command::Autostart(enabled)) => match set_autostart(enabled) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("could not change autostart: {error}");
                ExitCode::FAILURE
            }
        },
        Ok(Command::Guardian {
            process_id,
            auto_hide,
        }) => {
            guardian::watch(process_id, auto_hide);
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("{message}\n\n{}", cli::USAGE);
            ExitCode::from(2)
        }
    }
}

/// Registers this executable, wherever it currently lives, to start at
/// sign-in. Moving the executable afterwards means running this again.
fn set_autostart(enabled: bool) -> Result<(), Box<dyn std::error::Error>> {
    if enabled {
        let exe = std::env::current_exe()?;
        platform::autostart::enable(&format!("\"{}\"", exe.display()))?;
    } else {
        platform::autostart::disable()?;
    }
    Ok(())
}

fn run() -> ExitCode {
    logging::init();
    let Some(_instance) = SingleInstance::acquire() else {
        log::warn!("another instance is already running");
        return ExitCode::FAILURE;
    };
    platform::process::init();

    // A panic must never strand the user without a taskbar.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        taskbar::emergency_restore();
        log::error!("{info}");
        log::logger().flush();
        default_hook(info);
    }));

    log::info!("andril {} starting", env!("CARGO_PKG_VERSION"));
    match window::run(app::App::new) {
        Ok(()) => {
            log::info!("exiting");
            ExitCode::SUCCESS
        }
        Err(error) => {
            log::error!("startup failed: {error}");
            ExitCode::FAILURE
        }
    }
}
