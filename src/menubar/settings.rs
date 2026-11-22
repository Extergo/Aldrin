//! The menu bar's one setting, after macOS's "Automatically hide and show
//! the menu bar": either always on screen, or hidden until the pointer
//! reaches the top edge.
//!
//! Stored as one word in `%APPDATA%\Andril\menu-bar.txt`, set with
//! `andril menu-bar auto-hide` or `andril menu-bar always-shown`. A running
//! Andril picks up a change within a second.

use std::fs;
use std::path::PathBuf;
use std::time::SystemTime;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Visibility {
    /// Always on screen except over full-screen apps, like macOS by
    /// default. Maximised windows stop below it.
    #[default]
    AlwaysShown,
    /// Off screen until the pointer pushes into the top edge.
    AutoHide,
}

impl Visibility {
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "always-shown" => Some(Self::AlwaysShown),
            "auto-hide" => Some(Self::AutoHide),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::AlwaysShown => "always-shown",
            Self::AutoHide => "auto-hide",
        }
    }
}

pub fn path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|root| PathBuf::from(root).join("Andril").join("menu-bar.txt"))
}

pub fn save(visibility: Visibility) -> std::io::Result<()> {
    let path = path().ok_or_else(|| std::io::Error::other("APPDATA is not set"))?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, format!("{}\n", visibility.name()))
}

/// The setting as last read, and when its file was last changed, so that
/// re-checking costs one metadata call.
#[derive(Default)]
pub struct Watched {
    visibility: Visibility,
    modified: Option<SystemTime>,
}

impl Watched {
    pub fn load() -> Self {
        let mut watched = Self::default();
        watched.reload();
        watched
    }

    pub fn visibility(&self) -> Visibility {
        self.visibility
    }

    /// Re-reads the file if it changed. Returns true if the setting did.
    pub fn reload(&mut self) -> bool {
        let Some(path) = path() else {
            return false;
        };
        let modified = fs::metadata(&path).and_then(|m| m.modified()).ok();
        if modified == self.modified {
            return false;
        }
        self.modified = modified;
        let visibility = fs::read_to_string(&path)
            .ok()
            .and_then(|text| Visibility::parse(&text))
            .unwrap_or_default();
        let changed = visibility != self.visibility;
        self.visibility = visibility;
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip_and_tolerate_spacing_and_case() {
        for visibility in [Visibility::AlwaysShown, Visibility::AutoHide] {
            assert_eq!(Visibility::parse(visibility.name()), Some(visibility));
        }
        assert_eq!(
            Visibility::parse("  Auto-Hide\r\n"),
            Some(Visibility::AutoHide)
        );
        assert_eq!(Visibility::parse("sometimes"), None);
    }
}
