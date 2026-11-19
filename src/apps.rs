//! The model of what is running: which top-level windows belong in the dock
//! and how they group into apps.
//!
//! Nothing here touches Windows. The platform layer supplies raw
//! [`WindowTraits`]; the rules and the bookkeeping live here so they can be
//! unit tested.

/// An opaque handle to a top-level window (an `HWND` value).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WindowId(isize);

impl WindowId {
    pub const fn from_raw(raw: isize) -> Self {
        Self(raw)
    }

    pub const fn raw(self) -> isize {
        self.0
    }
}

/// The facts about a window that decide whether it gets a dock entry.
#[derive(Clone, Debug)]
pub struct WindowTraits {
    pub id: WindowId,
    pub class: String,
    pub visible: bool,
    /// Hidden by the compositor: on another virtual desktop, or a suspended
    /// Store app. Such windows are "visible" but not on screen.
    pub cloaked: bool,
    pub owned: bool,
    pub tool_window: bool,
    pub app_window: bool,
    pub no_activate: bool,
    pub own_process: bool,
}

/// Shell surfaces that pass every style test but are not apps.
const SHELL_CLASSES: &[&str] = &[
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Windows.UI.Core.CoreWindow",
    "XamlExplorerHostIslandWindow",
];

/// The rule Explorer's taskbar uses, more or less: a window is listed if it
/// is on screen and either asks to be (`WS_EX_APPWINDOW`) or is an unowned,
/// activatable, non-tool window.
pub fn is_dock_candidate(w: &WindowTraits) -> bool {
    w.visible
        && !w.cloaked
        && !w.own_process
        && !SHELL_CLASSES.contains(&w.class.as_str())
        && (w.app_window || (!w.owned && !w.tool_window && !w.no_activate))
}

/// How a window maps to an app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppIdentity {
    /// Windows with the same key share one dock entry.
    pub key: String,
    /// Shell parsing names to try, in order, when loading the app's icon.
    pub icon_sources: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct App {
    pub identity: AppIdentity,
    /// Most recently activated first.
    pub windows: Vec<WindowId>,
}

/// What clicking an app's dock icon should do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClickAction {
    /// Bring these windows to the front together, the first one on top.
    Raise(Vec<WindowId>),
    /// Un-minimise this window and bring it to the front.
    Restore(WindowId),
}

impl App {
    /// Activate the app's visible windows as a group. When all its windows
    /// are minimised, restore the most recently active one.
    pub fn click_action(
        &self,
        foreground: Option<WindowId>,
        is_minimized: impl Fn(WindowId) -> bool,
    ) -> Option<ClickAction> {
        let mut open: Vec<WindowId> = self
            .windows
            .iter()
            .copied()
            .filter(|&window| !is_minimized(window))
            .collect();

        if open.is_empty() {
            return self.windows.first().copied().map(ClickAction::Restore);
        }
        if let Some(index) = open.iter().position(|&window| Some(window) == foreground) {
            if open.len() == 1 {
                return None;
            }
            open[..=index].rotate_right(1);
        }
        Some(ClickAction::Raise(open))
    }
}

/// Running apps in the order they first appeared, which is the order the
/// dock shows them in.
#[derive(Default)]
pub struct AppList {
    apps: Vec<App>,
}

impl AppList {
    pub fn apps(&self) -> &[App] {
        &self.apps
    }

    /// The running app with this key, if there is one.
    pub fn find(&self, key: &str) -> Option<&App> {
        self.apps.iter().find(|app| app.identity.key == key)
    }

    /// Brings the list in line with `live`, the windows currently eligible.
    /// `identify` is called once for each window not seen before. Returns
    /// whether the set of apps changed.
    pub fn reconcile(
        &mut self,
        live: &[WindowId],
        mut identify: impl FnMut(WindowId) -> AppIdentity,
    ) -> bool {
        let before = self.apps.len();
        for app in &mut self.apps {
            app.windows.retain(|w| live.contains(w));
        }
        self.apps.retain(|app| !app.windows.is_empty());
        let mut changed = self.apps.len() != before;

        for &window in live {
            if self.apps.iter().any(|app| app.windows.contains(&window)) {
                continue;
            }
            let identity = identify(window);
            match self
                .apps
                .iter_mut()
                .find(|app| app.identity.key == identity.key)
            {
                Some(app) => app.windows.push(window),
                None => {
                    self.apps.push(App {
                        identity,
                        windows: vec![window],
                    });
                    changed = true;
                }
            }
        }
        changed
    }

    /// Records that `window` was activated, so clicking its app later returns
    /// to it rather than to an older sibling.
    pub fn note_activated(&mut self, window: WindowId) {
        for app in &mut self.apps {
            if let Some(index) = app.windows.iter().position(|&w| w == window) {
                app.windows[..=index].rotate_right(1);
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(raw: isize) -> WindowTraits {
        WindowTraits {
            id: WindowId::from_raw(raw),
            class: "Notepad".into(),
            visible: true,
            cloaked: false,
            owned: false,
            tool_window: false,
            app_window: false,
            no_activate: false,
            own_process: false,
        }
    }

    fn id(raw: isize) -> WindowId {
        WindowId::from_raw(raw)
    }

    fn identity(key: &str) -> AppIdentity {
        AppIdentity {
            key: key.into(),
            icon_sources: vec![],
        }
    }

    #[test]
    fn ordinary_window_is_listed() {
        assert!(is_dock_candidate(&window(1)));
    }

    #[test]
    fn hidden_cloaked_and_own_windows_are_not() {
        assert!(!is_dock_candidate(&WindowTraits {
            visible: false,
            ..window(1)
        }));
        assert!(!is_dock_candidate(&WindowTraits {
            cloaked: true,
            ..window(1)
        }));
        assert!(!is_dock_candidate(&WindowTraits {
            own_process: true,
            ..window(1)
        }));
    }

    #[test]
    fn owned_and_tool_windows_need_app_window_style() {
        let owned = WindowTraits {
            owned: true,
            ..window(1)
        };
        let tool = WindowTraits {
            tool_window: true,
            ..window(1)
        };
        assert!(!is_dock_candidate(&owned));
        assert!(!is_dock_candidate(&tool));
        assert!(is_dock_candidate(&WindowTraits {
            app_window: true,
            ..owned
        }));
        assert!(is_dock_candidate(&WindowTraits {
            app_window: true,
            ..tool
        }));
    }

    #[test]
    fn shell_surfaces_are_never_listed() {
        let desktop = WindowTraits {
            class: "Progman".into(),
            app_window: true,
            ..window(1)
        };
        assert!(!is_dock_candidate(&desktop));
    }

    #[test]
    fn windows_group_by_key_in_first_seen_order() {
        let mut list = AppList::default();
        let key = |w: WindowId| identity(if w.raw() == 2 { "b" } else { "a" });

        assert!(list.reconcile(&[id(1), id(2), id(3)], key));
        let apps = list.apps();
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].identity.key, "a");
        assert_eq!(apps[0].windows, vec![id(1), id(3)]);
        assert_eq!(apps[1].windows, vec![id(2)]);
    }

    #[test]
    fn reconcile_reports_change_only_when_apps_change() {
        let mut list = AppList::default();
        let key = |_| identity("a");
        assert!(list.reconcile(&[id(1)], key));
        assert!(!list.reconcile(&[id(1)], key));
        // A second window of the same app does not change the dock.
        assert!(!list.reconcile(&[id(1), id(2)], key));
        assert!(list.reconcile(&[], key));
        assert!(list.apps().is_empty());
    }

    #[test]
    fn known_windows_are_not_identified_again() {
        let mut list = AppList::default();
        let mut calls = 0;
        for _ in 0..3 {
            list.reconcile(&[id(1)], |_| {
                calls += 1;
                identity("a")
            });
        }
        assert_eq!(calls, 1);
    }

    fn app(windows: &[isize]) -> App {
        App {
            identity: identity("a"),
            windows: windows.iter().map(|&raw| id(raw)).collect(),
        }
    }

    const NONE_MINIMIZED: fn(WindowId) -> bool = |_| false;

    #[test]
    fn clicking_a_background_app_raises_all_its_open_windows() {
        let action = app(&[1, 2, 3]).click_action(Some(id(50)), NONE_MINIMIZED);
        assert_eq!(action, Some(ClickAction::Raise(vec![id(1), id(2), id(3)])));
    }

    #[test]
    fn minimised_windows_stay_minimised_when_the_app_is_raised() {
        let action = app(&[1, 2, 3]).click_action(None, |window| window == id(2));
        assert_eq!(action, Some(ClickAction::Raise(vec![id(1), id(3)])));
    }

    #[test]
    fn clicking_the_app_in_front_keeps_focus_and_raises_its_other_windows() {
        assert_eq!(app(&[1]).click_action(Some(id(1)), NONE_MINIMIZED), None);
        assert_eq!(
            app(&[1, 2]).click_action(Some(id(2)), NONE_MINIMIZED),
            Some(ClickAction::Raise(vec![id(2), id(1)]))
        );
    }

    #[test]
    fn clicking_an_app_with_everything_minimised_restores_the_most_recent() {
        let action = app(&[4, 5]).click_action(Some(id(50)), |_| true);
        assert_eq!(action, Some(ClickAction::Restore(id(4))));
    }

    #[test]
    fn an_app_with_no_windows_does_nothing() {
        assert_eq!(app(&[]).click_action(None, NONE_MINIMIZED), None);
    }

    #[test]
    fn activation_moves_window_to_front_of_its_app() {
        let mut list = AppList::default();
        list.reconcile(&[id(1), id(2), id(3)], |_| identity("a"));
        list.note_activated(id(3));
        assert_eq!(list.apps()[0].windows, vec![id(3), id(1), id(2)]);
        list.note_activated(id(99));
        assert_eq!(list.apps()[0].windows, vec![id(3), id(1), id(2)]);
    }
}
