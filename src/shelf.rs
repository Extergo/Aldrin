//! What the dock contains, left to right.
//!
//! The launcher comes first, followed by pinned apps and other running apps.
//! Each app has one tile for all of its windows.

use crate::apps::{App, AppIdentity};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    /// The button that opens the Start menu.
    Launcher,
    App {
        identity: AppIdentity,
        running: bool,
        /// Kept in the dock even when it is not running.
        pinned: bool,
    },
}

pub fn arrange(pins: &[AppIdentity], apps: &[App]) -> Vec<Item> {
    let mut items = vec![Item::Launcher];

    items.extend(pins.iter().map(|pin| Item::App {
        identity: pin.clone(),
        running: apps.iter().any(|app| app.identity.key == pin.key),
        pinned: true,
    }));
    items.extend(
        apps.iter()
            .filter(|app| !pins.iter().any(|pin| pin.key == app.identity.key))
            .map(|app| Item::App {
                identity: app.identity.clone(),
                running: true,
                pinned: false,
            }),
    );

    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::WindowId;

    fn identity(key: &str) -> AppIdentity {
        AppIdentity {
            key: key.into(),
            icon_sources: vec![],
        }
    }

    fn app(key: &str, windows: &[isize]) -> App {
        App {
            identity: identity(key),
            windows: windows.iter().map(|&raw| WindowId::from_raw(raw)).collect(),
        }
    }

    /// A compact description of an arrangement, for assertions.
    fn describe(items: &[Item]) -> Vec<String> {
        items
            .iter()
            .map(|item| match item {
                Item::Launcher => "launcher".into(),
                Item::App {
                    identity,
                    running,
                    pinned,
                } => format!(
                    "{}{}{}",
                    identity.key,
                    if *running { "*" } else { "" },
                    if *pinned { "^" } else { "" }
                ),
            })
            .collect()
    }

    #[test]
    fn an_empty_dock_still_has_the_launcher() {
        assert_eq!(describe(&arrange(&[], &[])), ["launcher"]);
    }

    #[test]
    fn pinned_apps_come_first_and_show_whether_they_run() {
        let pins = [identity("mail"), identity("chrome")];
        let apps = [app("discord", &[1]), app("chrome", &[2])];
        let items = arrange(&pins, &apps);
        assert_eq!(
            describe(&items),
            ["launcher", "mail^", "chrome*^", "discord*"]
        );
    }

    #[test]
    fn each_running_app_has_one_tile_for_all_its_windows() {
        let apps = [app("chrome", &[30, 10]), app("discord", &[20])];
        let items = arrange(&[], &apps);
        assert_eq!(describe(&items), ["launcher", "chrome*", "discord*"]);
    }
}
