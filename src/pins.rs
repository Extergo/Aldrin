//! Apps the user has chosen to keep in the dock, remembered across runs.
//!
//! Stored as plain text in `%APPDATA%\Andril\pins.txt`: one app per line, its
//! key followed by its icon/launch sources, separated by tabs. The file is
//! small, human-editable, and needs no parser dependency.

use std::fs;
use std::path::PathBuf;

use crate::apps::AppIdentity;

pub struct Pins {
    /// `None` if there is nowhere to save; pins then last for this run only.
    path: Option<PathBuf>,
    apps: Vec<AppIdentity>,
}

impl Pins {
    pub fn load() -> Self {
        let path = std::env::var_os("APPDATA")
            .map(|root| PathBuf::from(root).join("Andril").join("pins.txt"));
        let mut apps = path
            .as_ref()
            .and_then(|path| fs::read_to_string(path).ok())
            .map(|text| parse(&text))
            .unwrap_or_default();
        let migrated = migrate(&mut apps);
        let pins = Self { path, apps };
        if migrated {
            pins.save();
        }
        pins
    }

    /// In the order they were pinned, which is their order in the dock.
    pub fn apps(&self) -> &[AppIdentity] {
        &self.apps
    }

    pub fn contains(&self, key: &str) -> bool {
        self.apps.iter().any(|app| app.key == key)
    }

    /// Pins the app if it is not pinned, unpins it if it is, and saves.
    pub fn toggle(&mut self, identity: &AppIdentity) {
        if self.contains(&identity.key) {
            self.apps.retain(|app| app.key != identity.key);
        } else {
            self.apps.push(identity.clone());
        }
        self.save();
    }

    fn save(&self) {
        let Some(path) = &self.path else {
            return;
        };
        let result = path
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| fs::write(path, format(&self.apps)));
        if let Err(error) = result {
            log::error!("could not save pinned apps to {}: {error}", path.display());
        }
    }
}

const APPS_FOLDER: &str = "shell:AppsFolder\\";

/// Apps are known by their AppUserModelID, the id that follows
/// `shell:AppsFolder\` in their first catalog source. Pins saved when apps
/// without an id of their own were known by their executable path are
/// re-keyed to it, and any that then name the same app are merged. Returns
/// whether anything changed.
fn migrate(apps: &mut Vec<AppIdentity>) -> bool {
    let mut changed = false;
    for app in apps.iter_mut() {
        let id = app
            .icon_sources
            .iter()
            .find_map(|source| source.strip_prefix(APPS_FOLDER))
            .map(str::to_lowercase);
        if let Some(id) = id.filter(|id| *id != app.key) {
            app.key = id;
            changed = true;
        }
    }
    let mut seen = std::collections::HashSet::new();
    let before = apps.len();
    apps.retain(|app| seen.insert(app.key.clone()));
    changed || apps.len() != before
}

fn parse(text: &str) -> Vec<AppIdentity> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line
                .split('\t')
                .map(str::trim)
                .filter(|field| !field.is_empty());
            let key = fields.next()?.to_string();
            Some(AppIdentity {
                key,
                icon_sources: fields.map(str::to_string).collect(),
            })
        })
        .collect()
}

fn format(apps: &[AppIdentity]) -> String {
    apps.iter()
        .map(|app| {
            let mut line = app.key.clone();
            for source in &app.icon_sources {
                line.push('\t');
                line.push_str(source);
            }
            line.push('\n');
            line
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(key: &str, sources: &[&str]) -> AppIdentity {
        AppIdentity {
            key: key.into(),
            icon_sources: sources.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn pins(apps: Vec<AppIdentity>) -> Pins {
        Pins { path: None, apps }
    }

    #[test]
    fn format_and_parse_round_trip() {
        let apps = vec![
            identity(
                "chrome",
                &["shell:AppsFolder\\Chrome", "C:\\Program Files\\chrome.exe"],
            ),
            identity("c:\\tools\\app.exe", &["C:\\tools\\app.exe"]),
            identity("no-sources", &[]),
        ];
        assert_eq!(parse(&format(&apps)), apps);
    }

    #[test]
    fn parse_ignores_blank_lines() {
        assert_eq!(
            parse("\n\nchrome\tC:\\chrome.exe\n\n"),
            vec![identity("chrome", &["C:\\chrome.exe"])]
        );
        assert!(parse("").is_empty());
    }

    #[test]
    fn toggle_pins_then_unpins() {
        let mut pins = pins(vec![]);
        let chrome = identity("chrome", &["x"]);
        pins.toggle(&chrome);
        assert!(pins.contains("chrome"));
        pins.toggle(&chrome);
        assert!(!pins.contains("chrome"));
    }

    #[test]
    fn path_keyed_pins_are_rekeyed_by_their_app_id() {
        let mut apps = vec![
            identity(
                r"c:\program files (x86)\steam\steam.exe",
                &[
                    r"shell:AppsFolder\{7C5A40EF-A0FB-4BFC-874A-C0F2E0B9FA8E}\Steam\steam.exe",
                    r"C:\Program Files (x86)\Steam\steam.exe",
                ],
            ),
            identity(r"c:\tools\app.exe", &[r"C:\tools\app.exe"]),
        ];
        assert!(migrate(&mut apps));
        assert_eq!(
            apps[0].key,
            r"{7c5a40ef-a0fb-4bfc-874a-c0f2e0b9fa8e}\steam\steam.exe"
        );
        // Without a catalog source there is nothing better to go on.
        assert_eq!(apps[1].key, r"c:\tools\app.exe");
        assert!(!migrate(&mut apps));
    }

    #[test]
    fn pins_of_the_same_app_merge_after_migration() {
        let source = r"shell:AppsFolder\com.squirrel.Discord.Discord";
        let mut apps = vec![
            identity("com.squirrel.discord.discord", &[source]),
            identity(r"c:\discord\app-1.0\discord.exe", &[source]),
        ];
        assert!(migrate(&mut apps));
        assert_eq!(apps, [identity("com.squirrel.discord.discord", &[source])]);
    }

    #[test]
    fn new_pins_go_at_the_end() {
        let mut pins = pins(vec![identity("a", &[])]);
        pins.toggle(&identity("b", &[]));
        let keys: Vec<&str> = pins.apps().iter().map(|app| app.key.as_str()).collect();
        assert_eq!(keys, ["a", "b"]);
    }
}
