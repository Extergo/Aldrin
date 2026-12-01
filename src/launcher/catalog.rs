//! Which registered entries are apps, and how they are presented.
//!
//! The shell's catalog mixes real apps with whatever installers dropped into
//! the Start Menu folders: uninstallers, read-me files, manuals, web links,
//! scripts. macOS lists only applications, so the rules here keep entries by
//! what they *point at*, not by their names (with one exception for
//! uninstallers, which are executables too).
//!
//! Nothing here touches Windows.

use std::collections::HashSet;

use crate::apps::AppIdentity;
use crate::platform::catalog::Entry;

/// File types that start a program when opened.
const PROGRAM_EXTENSIONS: &[&str] = &["exe", "msc", "cpl", "appref-ms"];

/// URL schemes that open a web page or an email, not an app.
const DOCUMENT_SCHEMES: &[&str] = &["http", "https", "ftp", "mailto", "file"];

/// The apps to show, sorted by name. `hidden` holds ids the user removed.
pub fn apps(entries: Vec<Entry>, hidden: &HashSet<String>) -> Vec<Entry> {
    let mut apps: Vec<Entry> = entries
        .into_iter()
        .filter(|entry| is_app(entry) && !hidden.contains(&entry.id.to_lowercase()))
        .collect();
    apps.sort_by_cached_key(|entry| (entry.name.to_lowercase(), entry.id.to_lowercase()));
    // Two shortcuts to the same program under the same name (for example a
    // per-user and an all-users copy) are one app.
    apps.dedup_by(|later, earlier| {
        later.name.eq_ignore_ascii_case(&earlier.name)
            && !later.target.is_empty()
            && later.target.eq_ignore_ascii_case(&earlier.target)
    });
    apps
}

/// Whether an entry is an app, judged by its target.
pub fn is_app(entry: &Entry) -> bool {
    if entry.target_missing {
        return false;
    }
    if is_uninstaller(&entry.name) || is_uninstaller(file_name(&entry.target)) {
        return false;
    }
    let target = entry.target.as_str();
    if entry.is_packaged() || target.is_empty() || target.starts_with("::") {
        return true;
    }
    if let Some(scheme) = url_scheme(target) {
        return !DOCUMENT_SCHEMES.contains(&scheme.to_ascii_lowercase().as_str());
    }
    let name = file_name(target).to_ascii_lowercase();
    if name == "msiexec.exe" {
        // Windows Installer is only ever the target of repair/remove links.
        return false;
    }
    name.rsplit_once('.')
        .is_some_and(|(_, extension)| PROGRAM_EXTENSIONS.contains(&extension))
}

/// How the dock should know this app, so that keeping it in the dock gives
/// the same entry its running windows get (see `toplevel::identify`).
///
/// The entry's id is the AppUserModelID the taskbar gives the app's windows,
/// including ids generated from a shortcut's target (`{FOLDERID}\app.exe`),
/// so it is the key as it is.
pub fn dock_identity(entry: &Entry) -> AppIdentity {
    let executable = file_name(&entry.target)
        .to_ascii_lowercase()
        .ends_with(".exe")
        .then(|| entry.target.clone());
    AppIdentity {
        key: entry.id.to_lowercase(),
        icon_sources: std::iter::once(entry.parsing_name())
            .chain(executable)
            .collect(),
    }
}

fn is_uninstaller(name: &str) -> bool {
    let name = name.trim().to_ascii_lowercase();
    name.starts_with("uninstall") || name.starts_with("unins") || name.starts_with("uninst-")
}

/// The last path component, or the whole string if there is none.
fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

/// `Some("steam")` for `steam://run/1`. A drive letter (`C:\`) is not a
/// scheme.
fn url_scheme(target: &str) -> Option<&str> {
    let (scheme, _) = target.split_once(':')?;
    (scheme.len() > 1
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')))
    .then_some(scheme)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, id: &str, target: &str) -> Entry {
        Entry {
            id: id.into(),
            name: name.into(),
            target: target.into(),
            target_missing: false,
        }
    }

    fn shortcut(name: &str, target: &str) -> Entry {
        entry(name, target, target)
    }

    #[test]
    fn programs_are_apps() {
        assert!(is_app(&shortcut(
            "Steam",
            r"C:\Program Files (x86)\Steam\steam.exe"
        )));
        assert!(is_app(&shortcut(
            "Component Services",
            r"C:\WINDOWS\system32\comexp.msc"
        )));
        assert!(is_app(&entry(
            "Calculator",
            "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App",
            ""
        )));
        assert!(is_app(&entry("This PC", "::{20D04FE0}", "::{20D04FE0}")));
        assert!(is_app(&entry(
            "Game",
            "steam://rungameid/1",
            "steam://rungameid/1"
        )));
    }

    #[test]
    fn documents_links_and_scripts_are_not() {
        assert!(!is_app(&shortcut(
            "ReadMe",
            r"G:\Afterburner\Doc\ReadMe.pdf"
        )));
        assert!(!is_app(&shortcut(
            "Manuals",
            r"C:\Python\Doc\html\index.html"
        )));
        assert!(!is_app(&shortcut(
            "CPAN Module Search",
            r"C:\Strawberry\win32\CPAN Module Search.url"
        )));
        assert!(!is_app(&shortcut("Node.js website", "https://nodejs.org/")));
        assert!(!is_app(&shortcut(
            "CPAN Client",
            r"C:\Strawberry\perl\bin\cpan.bat"
        )));
        assert!(!is_app(&shortcut("Some folder", r"C:\Tools")));
    }

    #[test]
    fn shortcuts_to_missing_programs_are_not_apps() {
        let mut broken = shortcut("Bionic", r"G:\Programs\Bionic\Bionic.exe");
        broken.target_missing = true;
        assert!(!is_app(&broken));
    }

    #[test]
    fn uninstallers_are_not_apps() {
        assert!(!is_app(&shortcut("Uninstall", r"G:\HandBrake\uninst.exe")));
        assert!(!is_app(&shortcut(
            "Remove smartmontools",
            r"C:\smartmontools\uninst-smartmontools.exe"
        )));
        assert!(!is_app(&entry(
            "Uninstall Node.js",
            "Microsoft.AutoGenerated.{E5A4}",
            r"C:\Windows\SysWOW64\msiexec.exe"
        )));
        assert!(!is_app(&shortcut(
            "Repair Thing",
            r"C:\Windows\System32\msiexec.exe"
        )));
    }

    #[test]
    fn apps_are_sorted_deduplicated_and_respect_hidden() {
        let hidden = HashSet::from(["zed".to_string()]);
        let list = apps(
            vec![
                shortcut("zoom", r"C:\zoom.exe"),
                entry("Chrome", "Chrome", r"C:\chrome.exe"),
                entry("Chrome", "chrome-copy", r"C:\CHROME.exe"),
                entry("Zed", "Zed", r"C:\zed.exe"),
                shortcut("ReadMe", r"C:\readme.txt"),
                entry("Calculator", "Calc!App", ""),
            ],
            &hidden,
        );
        let names: Vec<_> = list.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Calculator", "Chrome", "zoom"]);
    }

    #[test]
    fn dock_identity_matches_how_running_windows_are_keyed() {
        let packaged = dock_identity(&entry("Calculator", "Microsoft.Calc_8wek!App", ""));
        assert_eq!(packaged.key, "microsoft.calc_8wek!app");
        assert_eq!(
            packaged.icon_sources,
            [r"shell:AppsFolder\Microsoft.Calc_8wek!App"]
        );

        let explicit = dock_identity(&entry(
            "Discord",
            "com.squirrel.Discord.Discord",
            r"C:\Discord\Discord.exe",
        ));
        assert_eq!(explicit.key, "com.squirrel.discord.discord");

        let generated = dock_identity(&entry(
            "Steam",
            r"{7C5A40EF-A0FB-4BFC-874A-C0F2E0B9FA8E}\Steam\steam.exe",
            r"C:\Program Files (x86)\Steam\steam.exe",
        ));
        assert_eq!(
            generated.key,
            r"{7c5a40ef-a0fb-4bfc-874a-c0f2e0b9fa8e}\steam\steam.exe"
        );
        assert_eq!(generated.icon_sources.len(), 2);
    }

    #[test]
    fn url_schemes_are_not_drive_letters() {
        assert_eq!(url_scheme("steam://run"), Some("steam"));
        assert_eq!(url_scheme("ms-settings:display"), Some("ms-settings"));
        assert_eq!(url_scheme(r"C:\x.exe"), None);
        assert_eq!(url_scheme("no scheme"), None);
    }
}
