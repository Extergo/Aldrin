//! Sorting apps into the categories shown along the top of the Apps window.
//!
//! macOS takes categories from the App Store. Windows keeps no category for
//! desktop programs, so this is a best guess from what is available
//! locally: where the shortcut points and the app's name. Anything not
//! recognised is "Other". Nothing here touches Windows.

use crate::platform::catalog::Entry;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Category {
    Utilities,
    Productivity,
    Social,
    Creativity,
    Reading,
    Entertainment,
    Games,
    Developer,
    Other,
}

impl Category {
    /// Every category, in the order the tabs appear.
    pub const ALL: [Category; 9] = [
        Category::Utilities,
        Category::Productivity,
        Category::Social,
        Category::Creativity,
        Category::Reading,
        Category::Entertainment,
        Category::Games,
        Category::Developer,
        Category::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Category::Utilities => "Utilities",
            Category::Productivity => "Productivity",
            Category::Social => "Social",
            Category::Creativity => "Creativity",
            Category::Reading => "Reading",
            Category::Entertainment => "Entertainment",
            Category::Games => "Games",
            Category::Developer => "Developer",
            Category::Other => "Other",
        }
    }
}

/// Names (or phrases within names) that identify a category. Single words
/// must match a whole word of the app's name, so "code" finds Visual Studio
/// Code but not Media Encoder; phrases with a space match anywhere.
const RULES: &[(Category, &[&str])] = &[
    (
        Category::Games,
        &[
            "forza",
            "roblox",
            "gale",
            "fortnite",
            "halo",
            "sims",
            "steam",
            "epic games",
            "ubisoft",
            "battle.net",
            "gog galaxy",
            "xbox",
            "curseforge",
            "r2modman",
            "minecraft",
            "riot",
            "valorant",
            "league of legends",
            "among us",
            "rockstar games",
            "ea",
            "overwolf",
            "playnite",
            "game",
        ],
    ),
    (
        Category::Developer,
        &[
            "rustrover",
            "opencode",
            "goland",
            "datagrip",
            "phpstorm",
            "fleet",
            "zed",
            "visual studio",
            "code",
            "cursor",
            "clion",
            "android studio",
            "pycharm",
            "intellij",
            "webstorm",
            "rider",
            "git",
            "github",
            "docker",
            "node.js",
            "python",
            "powershell",
            "command prompt",
            "terminal",
            "wsl",
            "ubuntu",
            "dbeaver",
            "postman",
            "sublime",
            "notepad++",
            "antigravity",
            "developer",
            "sdk",
            "debug",
            "debuggable",
            "perl",
            "cpan",
            "qt",
            "designer",
            "linguist",
            "assistant",
            "application verifier",
            "windbg",
            "jetbrains",
            "unity",
            "unreal",
            "godot",
            "miktex",
            "texworks",
            "latex",
            "deslopper",
        ],
    ),
    (
        Category::Creativity,
        &[
            "maxon",
            "cinema 4d",
            "redshift",
            "signalrgb",
            "adobe",
            "photoshop",
            "premiere",
            "after effects",
            "illustrator",
            "lightroom",
            "media encoder",
            "creative cloud",
            "davinci",
            "blackmagic",
            "fairlight",
            "blender",
            "cavalry",
            "figma",
            "gimp",
            "krita",
            "inkscape",
            "obs",
            "handbrake",
            "audacity",
            "fl studio",
            "ableton",
            "affinity",
            "paint",
            "clipchamp",
            "capcut",
            "canva",
            "camera",
            "photos",
            "audeze",
            "bluegriffon",
        ],
    ),
    (
        Category::Social,
        &[
            "discord",
            "whatsapp",
            "telegram",
            "slack",
            "teams",
            "zoom",
            "signal",
            "messenger",
            "skype",
            "phone link",
        ],
    ),
    (
        Category::Entertainment,
        &[
            "spotify",
            "netflix",
            "vlc",
            "media player",
            "youtube",
            "twitch",
            "prime video",
            "disney",
            "plex",
            "music",
            "movies",
            "itunes",
            "apple tv",
            "foobar2000",
        ],
    ),
    (
        Category::Productivity,
        &[
            "power automate",
            "automate",
            "word",
            "excel",
            "powerpoint",
            "outlook",
            "onenote",
            "access",
            "publisher",
            "notion",
            "obsidian",
            "to do",
            "todo",
            "calendar",
            "mail",
            "calculator",
            "office",
            "chatgpt",
            "claude",
            "copilot",
            "anki",
            "evernote",
            "acrobat",
            "pdf",
            "click to do",
        ],
    ),
    (
        Category::Reading,
        &[
            "lrf", "chrome", "edge", "firefox", "opera", "brave", "vivaldi", "browser", "calibre",
            "e-book", "ebook", "kindle", "news", "weather", "maps", "reader",
        ],
    ),
    (
        Category::Utilities,
        &[
            "vpn",
            "nordvpn",
            "qbittorrent",
            "torrent",
            "macrium",
            "reflect",
            "store",
            "feedback",
            "help",
            "get started",
            "quick assist",
            "realtek",
            "audio",
            "webcam",
            "scan",
            "extract",
            "drive",
            "service",
            "tests",
            "control panel",
            "settings",
            "this pc",
            "file explorer",
            "task manager",
            "disk",
            "defragment",
            "cleanup",
            "character map",
            "registry",
            "services",
            "event viewer",
            "computer management",
            "component services",
            "crystaldiskinfo",
            "treesize",
            "7-zip",
            "peazip",
            "winrar",
            "archive",
            "afterburner",
            "rivatuner",
            "amd",
            "nvidia",
            "alienware",
            "logitech",
            "razer",
            "corsair",
            "hwinfo",
            "cpu-z",
            "cinebench",
            "benchmark",
            "smartmontools",
            "smartctl",
            "smartd",
            "backup",
            "recovery",
            "remote desktop",
            "snipping tool",
            "notepad",
            "sticky notes",
            "windows",
            "install",
            "update",
            "overlay",
            "daemon",
            "driver",
            "monitor",
            "performance",
            "magnifier",
            "narrator",
            "on-screen",
        ],
    ),
];

/// The category an app belongs to.
pub fn classify(entry: &Entry) -> Category {
    let target = entry.target.to_ascii_lowercase();
    if target.starts_with("steam://")
        || target.starts_with("com.epicgames.launcher://")
        || target.starts_with("uplay://")
        || target.contains("\\steamapps\\common\\")
        || target.contains("\\epic games\\")
    {
        return Category::Games;
    }

    let name = entry.name.to_lowercase();
    let words: Vec<&str> = name
        .split(|c: char| !(c.is_alphanumeric() || matches!(c, '+' | '.' | '-')))
        .map(|word| word.trim_matches(|c| matches!(c, '.' | '-')))
        .filter(|word| !word.is_empty())
        .collect();
    let matches = |key: &str| {
        if key.contains(' ') {
            name.contains(key)
        } else {
            words.contains(&key)
        }
    };
    for (category, keys) in RULES {
        if keys.iter().any(|key| matches(key)) {
            return *category;
        }
    }
    // Tools that ship with Windows itself.
    if target.contains(":\\windows\\") || target.starts_with("::") {
        return Category::Utilities;
    }
    Category::Other
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classify_name(name: &str, target: &str) -> Category {
        classify(&Entry {
            id: name.into(),
            name: name.into(),
            target: target.into(),
            target_missing: false,
        })
    }

    #[test]
    fn known_apps_land_in_their_categories() {
        assert_eq!(classify_name("Steam", ""), Category::Games);
        assert_eq!(classify_name("Visual Studio Code", ""), Category::Developer);
        assert_eq!(
            classify_name("Adobe Photoshop 2026", ""),
            Category::Creativity
        );
        assert_eq!(classify_name("Discord", ""), Category::Social);
        assert_eq!(classify_name("Spotify", ""), Category::Entertainment);
        assert_eq!(classify_name("Calculator", ""), Category::Productivity);
        assert_eq!(classify_name("Google Chrome", ""), Category::Reading);
        assert_eq!(classify_name("Control Panel", ""), Category::Utilities);
    }

    #[test]
    fn common_apps_found_in_other_on_a_real_machine() {
        assert_eq!(classify_name("Forza Horizon 6", ""), Category::Games);
        assert_eq!(classify_name("Roblox Studio", ""), Category::Games);
        assert_eq!(classify_name("RustRover 2026.2", ""), Category::Developer);
        assert_eq!(classify_name("NordVPN", ""), Category::Utilities);
        assert_eq!(classify_name("Macrium Reflect", ""), Category::Utilities);
        assert_eq!(classify_name("Power Automate", ""), Category::Productivity);
    }

    #[test]
    fn single_words_match_whole_words_only() {
        // "Encoder" contains "code" but is not a developer tool.
        assert_eq!(
            classify_name("Adobe Media Encoder 2026", ""),
            Category::Creativity
        );
        assert_eq!(classify_name("Codex Reader", ""), Category::Reading);
    }

    #[test]
    fn game_links_and_folders_are_games() {
        assert_eq!(
            classify_name("Hades", "steam://rungameid/1145360"),
            Category::Games
        );
        assert_eq!(
            classify_name("Hades", r"D:\SteamLibrary\steamapps\common\Hades\Hades.exe"),
            Category::Games
        );
    }

    #[test]
    fn windows_tools_are_utilities_and_the_rest_is_other() {
        assert_eq!(
            classify_name("Resource Thing", r"C:\Windows\System32\perfmon.exe"),
            Category::Utilities
        );
        assert_eq!(
            classify_name("Mystery App", r"C:\Apps\mystery.exe"),
            Category::Other
        );
    }
}
