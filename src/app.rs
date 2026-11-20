//! The program's top level: owns every component and routes events to them.
//!
//! Keep this file boring. It should read as a table of "when X happens, tell
//! Y"; anything with real logic belongs in the component it concerns.

use std::time::{Duration, Instant};

use crate::apps::{self, AppIdentity, AppList, ClickAction, WindowId};
use crate::dock::{self, Dock};
use crate::guardian;
use crate::hotkeys::Hotkey;
use crate::launcher::{self, Launcher, Request};
use crate::menu::{AppMenu, AppState, AppWindow, Command};
use crate::pins::Pins;
use crate::platform::taskbar::Suppressor;
use crate::platform::window::{Event, Handler, MenuEntry, Window};
use crate::platform::{keyboard, monitor, overview, shell, toplevel};
use crate::shelf::{self, Item};

/// A slow heartbeat that re-asserts everything the event-driven paths are
/// supposed to keep true. It makes missed notifications self-healing.
const RECONCILE_TIMER: usize = 100;
const RECONCILE_INTERVAL: Duration = Duration::from_secs(1);

const MENU_QUIT: u32 = 1;

const DRAWER_OPEN: u32 = 1;
const DRAWER_KEEP: u32 = 2;
const DRAWER_REVEAL: u32 = 3;
const DRAWER_HIDE: u32 = 4;

pub struct App {
    window: Window,
    suppressor: Suppressor,
    apps: AppList,
    pins: Pins,
    /// What the dock is currently showing, in order.
    items: Vec<Item>,
    dock: Dock,
    launcher: Launcher,
}

impl App {
    pub fn new(window: Window) -> Self {
        let suppressor = Suppressor::engage();
        guardian::spawn(suppressor.original_auto_hide());

        let mut app = Self {
            window,
            suppressor,
            apps: AppList::default(),
            pins: Pins::load(),
            items: Vec::new(),
            dock: Dock::new(window, monitor::primary()),
            launcher: Launcher::new(window, monitor::primary()),
        };
        app.refresh();
        window.start_timer(RECONCILE_TIMER, RECONCILE_INTERVAL);
        keyboard::start(window);
        app
    }

    /// Re-reads which windows exist and updates the dock if its contents
    /// would differ.
    fn refresh(&mut self) {
        let live: Vec<_> = toplevel::enumerate()
            .into_iter()
            .filter(apps::is_dock_candidate)
            .map(|window| window.id)
            .collect();
        self.apps.reconcile(&live, toplevel::identify);
        if let Some(foreground) = toplevel::foreground() {
            self.apps.note_activated(foreground);
        }
        self.refresh_dock();
    }

    fn refresh_dock(&mut self) {
        let items = shelf::arrange(self.pins.apps(), self.apps.apps());
        if items != self.items {
            self.dock.set_items(&items);
            self.items = items;
        }
    }

    fn click(&mut self, index: usize) {
        match self.items.get(index).cloned() {
            Some(Item::Launcher) if !self.launcher.is_available() => shell::toggle_start_menu(),
            Some(Item::Launcher) => {
                if self.launcher.toggle() {
                    // The drawer opens beneath the dock, as on macOS.
                    self.dock.raise();
                }
            }
            Some(Item::App { identity, .. }) => self.click_app(&identity),
            None => {}
        }
    }

    fn click_app(&mut self, identity: &AppIdentity) {
        let Some(app) = self.apps.find(&identity.key) else {
            log::info!("click on {}: launching", identity.key);
            shell::launch(&identity.icon_sources);
            return;
        };
        let action = app.click_action(toplevel::foreground(), toplevel::is_minimized);
        log::info!("click on {}: {action:?}", identity.key);
        match action {
            Some(ClickAction::Raise(windows)) => {
                toplevel::raise(&windows);
                self.apps.note_activated(windows[0]);
            }
            Some(ClickAction::Restore(window)) => self.show_window(window),
            None => {}
        }
    }

    /// Brings a window to the front. The activation is recorded here rather
    /// than when the shell reports it, so an immediate second click already
    /// sees the new state.
    fn show_window(&mut self, window: WindowId) {
        toplevel::activate(window);
        self.apps.note_activated(window);
    }

    fn context_menu(&mut self, index: Option<usize>) {
        match index.and_then(|index| self.items.get(index)).cloned() {
            Some(Item::App {
                identity, pinned, ..
            }) => self.app_menu(&identity, pinned),
            Some(Item::Launcher) | None => self.dock_menu(),
        }
    }

    /// The right-click menu for an app.
    fn app_menu(&mut self, identity: &AppIdentity, pinned: bool) {
        let running = self.apps.find(&identity.key);
        let sources = running.map_or(&identity.icon_sources, |app| &app.identity.icon_sources);
        let new_window = shell::new_window_executable(sources);
        let windows: Vec<_> = running
            .map(|app| app.windows.as_slice())
            .unwrap_or_default()
            .iter()
            .map(|&id| AppWindow {
                id,
                title: toplevel::title(id),
                minimized: toplevel::is_minimized(id),
            })
            .collect();
        let menu = AppMenu::new(AppState {
            windows: &windows,
            focused: toplevel::foreground(),
            pinned,
            can_launch: !sources.is_empty(),
            can_open_window: new_window.is_some(),
        });

        let command = self
            .window
            .popup_menu(menu.entries())
            .and_then(|id| menu.command(id));
        log::info!("menu on {}: {command:?}", identity.key);
        let each_window = windows.iter().map(|window| window.id);
        match command {
            Some(Command::Show(window)) => self.show_window(window),
            Some(Command::ShowAll) => {
                overview::show(windows, self.dock.monitor(), self.window);
            }
            Some(Command::ToggleKeep) => {
                self.pins.toggle(identity);
                self.refresh_dock();
            }
            Some(Command::MinimizeAll) => each_window.for_each(toplevel::minimize),
            Some(Command::Quit) => each_window.for_each(toplevel::close),
            Some(Command::Open | Command::OpenAnother) => shell::launch(sources),
            Some(Command::NewWindow) => {
                if let Some(executable) = new_window {
                    shell::open_new_window(executable);
                }
            }
            None => {}
        }
    }

    /// The Windows key alone, or Win+Space: open or close the Apps window,
    /// as ⌘-Space does with Spotlight. Without the window, fall back to
    /// Start so the key still does something.
    fn hotkey(&mut self, hotkey: Hotkey) {
        log::info!("shortcut: {hotkey:?}");
        if !self.launcher.is_available() {
            shell::toggle_start_menu();
        } else if self.launcher.toggle() {
            self.dock.raise();
        }
    }

    /// The right-click menu for an app in the drawer.
    fn drawer_menu(&mut self, request: Request) {
        let Request::Menu { entry, identity } = request;
        let mut entries = vec![
            MenuEntry::Item {
                id: DRAWER_OPEN,
                label: "Open".into(),
                checked: false,
            },
            MenuEntry::Separator,
            MenuEntry::Item {
                id: DRAWER_KEEP,
                label: "Keep in Dock".into(),
                checked: self.pins.contains(&identity.key),
            },
        ];
        let file = std::path::Path::new(&entry.target).is_absolute();
        if file {
            entries.push(MenuEntry::Item {
                id: DRAWER_REVEAL,
                label: "Show in Explorer".into(),
                checked: false,
            });
        }
        entries.extend([
            MenuEntry::Separator,
            MenuEntry::Item {
                id: DRAWER_HIDE,
                label: "Hide from Apps".into(),
                checked: false,
            },
        ]);
        let choice = self.window.popup_menu(&entries);
        log::info!("drawer menu on {}: {choice:?}", entry.id);
        match choice {
            Some(DRAWER_OPEN) => return self.launcher.launch(entry),
            Some(DRAWER_KEEP) => {
                self.pins.toggle(&identity);
                self.refresh_dock();
            }
            Some(DRAWER_REVEAL) => {
                self.launcher.close();
                shell::reveal(&entry.target);
                return;
            }
            Some(DRAWER_HIDE) => self.launcher.hide(&entry),
            _ => {}
        }
        self.launcher.refocus();
    }

    /// The menu for the dock itself.
    fn dock_menu(&mut self) {
        let entries = [MenuEntry::Item {
            id: MENU_QUIT,
            label: "Quit Andril".into(),
            checked: false,
        }];
        if self.window.popup_menu(&entries) == Some(MENU_QUIT) {
            self.window.close();
        }
    }
}

impl Handler for App {
    fn handle(&mut self, event: Event) {
        match event {
            Event::PointerMoved {
                position,
                dy,
                relative,
            } => {
                let screen = self.dock.monitor().bounds;
                self.dock
                    .on_pointer(Instant::now(), position, dy, relative, || {
                        toplevel::foreground_is_fullscreen(screen)
                    });
            }
            Event::Timer(dock::ANIMATION_TIMER) => self.dock.on_tick(Instant::now()),
            Event::Timer(id @ (launcher::ANIMATION_TIMER | launcher::CARET_TIMER)) => {
                self.launcher.on_timer(id, Instant::now());
            }
            Event::Timer(RECONCILE_TIMER) => {
                self.suppressor.enforce();
                self.refresh();
            }
            Event::Timer(_) => {}
            Event::WindowsChanged => self.refresh(),
            Event::Click(point) => {
                if let Some(index) = self.dock.item_at(point) {
                    self.click(index);
                }
            }
            Event::ContextMenu(point) => self.context_menu(self.dock.item_at(point)),
            Event::OverviewSelected(window) => self.show_window(window),
            Event::Drawer(input) => {
                if let Some(request) = self.launcher.on_input(input) {
                    self.drawer_menu(request);
                }
            }
            Event::Background => self.launcher.on_background(),
            Event::Hotkey(hotkey) => self.hotkey(hotkey),
            Event::DisplayChanged => {
                self.dock.set_monitor(monitor::primary());
                self.launcher.set_monitor(monitor::primary());
                self.suppressor.enforce();
            }
            Event::TaskbarCreated => self.suppressor.enforce(),
            Event::SessionEnding => self.suppressor.release(),
        }
    }
}
