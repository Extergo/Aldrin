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
mod glass;
mod guardian;
mod hotkeys;
mod launcher;
mod logging;
mod menu;
mod menubar;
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
        Ok(Command::Catalog(query)) => catalog_command(&query),
        Ok(Command::LaunchApp(target)) => launch_catalog_entry(&target),
        Ok(Command::PreviewDrawer {
            path,
            query,
            tab,
            list,
        }) => preview_drawer(&path, &query, tab, list),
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
        Ok(Command::Agent(action)) => {
            use platform::agent;
            let result = match action {
                cli::AgentAction::On => agent::turn_on(),
                cli::AgentAction::Off => agent::turn_off(),
                cli::AgentAction::Status => agent::status(),
                cli::AgentAction::Check => agent::check(),
            };
            match result {
                Ok(message) => {
                    println!("{message}");
                    ExitCode::SUCCESS
                }
                Err(message) => {
                    eprintln!("{message}");
                    ExitCode::FAILURE
                }
            }
        }
        Ok(Command::MenuBar(visibility)) => match menubar::settings::save(visibility) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("could not change the menu bar setting: {error}");
                ExitCode::FAILURE
            }
        },
        Ok(Command::PreviewMenuBar {
            path,
            app_name,
            open,
        }) => preview_menu_bar(&path, &app_name, open),
        Ok(Command::PreviewPanel { path, kind }) => {
            platform::process::init();
            match menubar::preview_panel(kind) {
                Some(frame) => match std::fs::write(&path, frame.to_bmp()) {
                    Ok(()) => ExitCode::SUCCESS,
                    Err(error) => {
                        eprintln!("could not write {path}: {error}");
                        ExitCode::FAILURE
                    }
                },
                None => {
                    eprintln!("could not render the panel");
                    ExitCode::FAILURE
                }
            }
        }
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

fn catalog_command(query: &str) -> ExitCode {
    use std::io::Write;
    let entries = match launcher::installed_apps() {
        Ok(entries) => entries,
        Err(error) => {
            eprintln!("could not load app catalog: {error}");
            return ExitCode::FAILURE;
        }
    };
    let query = query.to_lowercase();
    let terms: Vec<_> = query.split_whitespace().collect();
    let mut output = std::io::stdout().lock();
    for entry in entries {
        let name = entry.name.to_lowercase();
        if terms.iter().all(|term| name.contains(term)) {
            let name = entry.name.replace(['\t', '\r', '\n'], " ");
            if let Err(error) = writeln!(output, "{name}\t{}\t{}", entry.id, entry.target) {
                return if error.kind() == std::io::ErrorKind::BrokenPipe {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                };
            }
        }
    }
    ExitCode::SUCCESS
}

fn preview_drawer(path: &str, query: &str, tab: usize, list: bool) -> ExitCode {
    platform::process::init();
    let selected = (!query.is_empty()).then_some(0);
    let view = list.then_some("list");
    let result = launcher::preview(query, tab, view, selected)
        .map_err(|error| error.to_string())
        .and_then(|frame| std::fs::write(path, frame.to_bmp()).map_err(|e| e.to_string()));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("could not render the drawer: {error}");
            ExitCode::FAILURE
        }
    }
}

fn preview_menu_bar(path: &str, app_name: &str, open: bool) -> ExitCode {
    platform::process::init();
    let open = open.then_some(menubar::Item::System);
    let result = menubar::preview(app_name, open)
        .ok_or_else(|| "no fonts".to_string())
        .and_then(|frame| std::fs::write(path, frame.to_bmp()).map_err(|e| e.to_string()));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("could not render the menu bar: {error}");
            ExitCode::FAILURE
        }
    }
}

fn launch_catalog_entry(app_id: &str) -> ExitCode {
    let result = platform::catalog::load().and_then(|entries| {
        let entry = entries
            .iter()
            .find(|entry| entry.id == app_id)
            .ok_or_else(|| {
                windows::core::Error::new(
                    windows::core::HRESULT(0x80070057u32 as i32),
                    "App ID is absent from the app catalog",
                )
            })?;
        platform::catalog::launch(entry)
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("could not launch app: {error}");
            ExitCode::FAILURE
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
