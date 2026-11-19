//! The menu shown when an app's dock icon is right-clicked.
//!
//! Lists the app's windows by title, pinning options, and app commands.

use crate::apps::WindowId;
use crate::platform::window::MenuEntry;

/// Longest window title shown before it is cut short.
const MAX_LABEL_CHARS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Bring this window to the front.
    Show(WindowId),
    /// Open the app's visual window overview.
    ShowAll,
    /// Pin the app to the dock, or unpin it.
    ToggleKeep,
    /// Minimise all of the app's windows.
    MinimizeAll,
    /// Close all of the app's windows.
    Quit,
    /// Start the app.
    Open,
    /// Request another launch of a running app.
    OpenAnother,
    NewWindow,
}

pub struct AppWindow {
    pub id: WindowId,
    pub title: String,
    pub minimized: bool,
}

/// What the menu needs to know about the app.
pub struct AppState<'a> {
    /// Its windows and their titles; empty if it is not running.
    pub windows: &'a [AppWindow],
    /// The window with focus, which gets a tick if it is one of these.
    pub focused: Option<WindowId>,
    pub pinned: bool,
    pub can_launch: bool,
    pub can_open_window: bool,
}

pub struct AppMenu {
    entries: Vec<MenuEntry>,
    /// The command behind each item; an item's id is its index here plus one.
    commands: Vec<Command>,
}

impl AppMenu {
    pub fn new(app: AppState) -> Self {
        let mut menu = Self {
            entries: Vec::new(),
            commands: Vec::new(),
        };

        // Alphabetical, so the list does not reshuffle as windows are used.
        let mut windows: Vec<_> = app.windows.iter().collect();
        windows.sort_by_key(|window| (window.minimized, window.title.to_lowercase()));
        for window in windows {
            let mut title = label(&window.title);
            if window.minimized {
                title.push_str(" (Minimized)");
            }
            let entry = menu.item(
                title,
                Some(window.id) == app.focused,
                Command::Show(window.id),
            );
            menu.entries.push(entry);
        }
        if !menu.entries.is_empty() {
            menu.entries.push(MenuEntry::Separator);
        }

        let keep = menu.item("Keep in Dock".into(), app.pinned, Command::ToggleKeep);
        menu.entries.push(MenuEntry::Submenu {
            label: "Options".into(),
            entries: vec![keep],
        });
        menu.entries.push(MenuEntry::Separator);

        if app.windows.is_empty() {
            let open = menu.item("Open".into(), false, Command::Open);
            menu.entries.push(open);
        } else {
            let overview = menu.item("Show All Windows".into(), false, Command::ShowAll);
            menu.entries.push(overview);
            if app.can_open_window {
                let new = menu.item("New Window".into(), false, Command::NewWindow);
                menu.entries.push(new);
            } else if app.can_launch {
                let open = menu.item("Open Another".into(), false, Command::OpenAnother);
                menu.entries.push(open);
            }
            let minimize = menu.item("Minimize All Windows".into(), false, Command::MinimizeAll);
            let quit = menu.item("Quit".into(), false, Command::Quit);
            menu.entries.extend([minimize, quit]);
        }
        menu
    }

    pub fn entries(&self) -> &[MenuEntry] {
        &self.entries
    }

    /// The command for an item id returned by the menu.
    pub fn command(&self, id: u32) -> Option<Command> {
        self.commands.get((id as usize).checked_sub(1)?).copied()
    }

    /// Registers a command and returns the menu item that triggers it.
    fn item(&mut self, label: String, checked: bool, command: Command) -> MenuEntry {
        self.commands.push(command);
        MenuEntry::Item {
            id: self.commands.len() as u32,
            label,
            checked,
        }
    }
}

pub fn label(title: &str) -> String {
    let title = title.trim();
    if title.is_empty() {
        return "(untitled)".into();
    }
    if title.chars().count() <= MAX_LABEL_CHARS {
        return title.into();
    }
    let mut short: String = title.chars().take(MAX_LABEL_CHARS - 1).collect();
    short.push('\u{2026}');
    short
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(raw: isize) -> WindowId {
        WindowId::from_raw(raw)
    }

    fn two_windows() -> [AppWindow; 2] {
        [
            AppWindow {
                id: id(1),
                title: "zebra".into(),
                minimized: false,
            },
            AppWindow {
                id: id(2),
                title: "Apple".into(),
                minimized: true,
            },
        ]
    }

    /// Flattens a menu to text: `*` marks a tick, `>` a submenu's contents.
    fn describe(entries: &[MenuEntry]) -> Vec<String> {
        entries
            .iter()
            .flat_map(|entry| match entry {
                MenuEntry::Item { label, checked, .. } => {
                    vec![format!("{}{label}", if *checked { "*" } else { "" })]
                }
                MenuEntry::Separator => vec!["---".into()],
                MenuEntry::Submenu { label, entries } => std::iter::once(label.clone())
                    .chain(
                        describe(entries)
                            .into_iter()
                            .map(|inner| format!(">{inner}")),
                    )
                    .collect(),
            })
            .collect()
    }

    /// Finds the id of the item with this label, searching submenus.
    fn id_of(entries: &[MenuEntry], wanted: &str) -> Option<u32> {
        entries.iter().find_map(|entry| match entry {
            MenuEntry::Item { id, label, .. } if label == wanted => Some(*id),
            MenuEntry::Submenu { entries, .. } => id_of(entries, wanted),
            _ => None,
        })
    }

    #[test]
    fn running_app_lists_windows_then_options_and_app_commands() {
        let windows = two_windows();
        let menu = AppMenu::new(AppState {
            windows: &windows,
            focused: Some(id(1)),
            pinned: false,
            can_launch: true,
            can_open_window: true,
        });
        assert_eq!(
            describe(menu.entries()),
            [
                "*zebra",
                "Apple (Minimized)",
                "---",
                "Options",
                ">Keep in Dock",
                "---",
                "Show All Windows",
                "New Window",
                "Minimize All Windows",
                "Quit"
            ]
        );
    }

    #[test]
    fn app_that_is_not_running_offers_open() {
        let menu = AppMenu::new(AppState {
            windows: &[],
            focused: None,
            pinned: true,
            can_launch: true,
            can_open_window: false,
        });
        assert_eq!(
            describe(menu.entries()),
            ["Options", ">*Keep in Dock", "---", "Open"]
        );
    }

    #[test]
    fn every_item_maps_back_to_its_command() {
        let windows = two_windows();
        let menu = AppMenu::new(AppState {
            windows: &windows,
            focused: None,
            pinned: false,
            can_launch: true,
            can_open_window: false,
        });
        let command = |label: &str| id_of(menu.entries(), label).and_then(|id| menu.command(id));
        assert_eq!(command("Apple (Minimized)"), Some(Command::Show(id(2))));
        assert_eq!(command("zebra"), Some(Command::Show(id(1))));
        assert_eq!(command("Keep in Dock"), Some(Command::ToggleKeep));
        assert_eq!(command("Open Another"), Some(Command::OpenAnother));
        assert_eq!(command("Show All Windows"), Some(Command::ShowAll));
        assert_eq!(command("Minimize All Windows"), Some(Command::MinimizeAll));
        assert_eq!(command("Quit"), Some(Command::Quit));
        assert_eq!(menu.command(0), None);
        assert_eq!(menu.command(99), None);
    }

    #[test]
    fn blank_titles_get_a_placeholder_and_long_ones_are_cut() {
        assert_eq!(label("   "), "(untitled)");
        assert_eq!(label("short"), "short");
        let long = label(&"x".repeat(200));
        assert_eq!(long.chars().count(), MAX_LABEL_CHARS);
        assert!(long.ends_with('\u{2026}'));
    }
}
