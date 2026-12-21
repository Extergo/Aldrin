//! The program's top level: owns every component and routes events to them.
//!
//! Keep this file boring. It should read as a table of "when X happens, tell
//! Y"; anything with real logic belongs in the component it concerns.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::apps::{self, AppIdentity, AppList, ClickAction, WindowId};
use crate::dock::peek::{self as dock_peek, HoverPeek};
use crate::dock::{self, Dock};
use crate::geometry::Point;
use crate::guardian;
use crate::hotkeys::Hotkey;
use crate::launcher::{self, Launcher, Request};
use crate::menu::{AppMenu, AppState, AppWindow, Command};
use crate::menubar::power::Power;
use crate::menubar::{self, Click, Item as BarItem, MenuBar};
use crate::pins::Pins;
use crate::platform::taskbar::Suppressor;
use crate::platform::window::{Event, Handler, MenuEntry, Window};
use crate::platform::{agent, keyboard, monitor, overview, peek, session, shell, status, toplevel};
use crate::shelf::{self, Item};

/// A slow heartbeat that re-asserts everything the event-driven paths are
/// supposed to keep true. It makes missed notifications self-healing.
const RECONCILE_TIMER: usize = 100;
const RECONCILE_INTERVAL: Duration = Duration::from_secs(1);

/// Drives the window picker's open and close delays while it is involved.
const PEEK_TIMER: usize = 400;
const PEEK_INTERVAL: Duration = Duration::from_millis(50);

const MENU_QUIT: u32 = 1;

const DRAWER_OPEN: u32 = 1;
const DRAWER_KEEP: u32 = 2;
const DRAWER_REVEAL: u32 = 3;
const DRAWER_HIDE: u32 = 4;

const SYSTEM_ABOUT: u32 = 1;
const SYSTEM_SETTINGS: u32 = 2;
const SYSTEM_STORE: u32 = 3;
const SYSTEM_FORCE_QUIT: u32 = 4;
const SYSTEM_SLEEP: u32 = 5;
const SYSTEM_RESTART: u32 = 6;
const SYSTEM_SHUT_DOWN: u32 = 7;
const SYSTEM_LOCK: u32 = 8;
const SYSTEM_LOG_OUT: u32 = 9;

const APP_HIDE: u32 = 1;
const APP_HIDE_OTHERS: u32 = 2;
const APP_SHOW_ALL: u32 = 3;
const APP_QUIT: u32 = 4;

// Virtual keys for the shortcuts that open Windows' own panels.
const VK_LWIN: u16 = 0x5B;
const VK_CONTROL: u16 = 0x11;
const VK_A: u16 = 0x41;
const VK_N: u16 = 0x4E;
const VK_V: u16 = 0x56;

/// The app whose name the menu bar shows.
struct Frontmost {
    key: String,
    name: String,
}

pub struct App {
    window: Window,
    suppressor: Suppressor,
    /// Andril's code inside Explorer: keeps the Windows key from opening
    /// Start. Removed again when Andril exits.
    agent: agent::Keeper,
    apps: AppList,
    pins: Pins,
    /// What the dock is currently showing, in order.
    items: Vec<Item>,
    dock: Dock,
    launcher: Launcher,
    menu_bar: MenuBar,
    frontmost: Option<Frontmost>,
    /// App names already worked out, by identity key.
    names: HashMap<String, String>,
    /// The window picker above a stacked icon.
    peek: HoverPeek,
    peek_ticking: bool,
}

impl App {
    pub fn new(window: Window) -> Self {
        let suppressor = Suppressor::engage();
        guardian::spawn(suppressor.original_auto_hide());

        let mut app = Self {
            window,
            suppressor,
            agent: agent::Keeper::start(),
            apps: AppList::default(),
            pins: Pins::load(),
            items: Vec::new(),
            dock: Dock::new(window, monitor::primary()),
            launcher: Launcher::new(window, monitor::primary()),
            menu_bar: MenuBar::new(window, window.notifier(), monitor::primary()),
            frontmost: None,
            names: HashMap::new(),
            peek: HoverPeek::default(),
            peek_ticking: false,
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
        self.refresh_frontmost();
    }

    /// Puts the frontmost app's name in the menu bar. Andril's own
    /// windows (menus, the Apps window) leave the last name in place.
    fn refresh_frontmost(&mut self) {
        let Some(window) = toplevel::foreground().filter(|&w| !toplevel::is_own(w)) else {
            return;
        };
        let identity = toplevel::identify(window);
        if self
            .frontmost
            .as_ref()
            .is_some_and(|f| f.key == identity.key)
        {
            return;
        }
        let name = match self.names.get(&identity.key) {
            Some(name) => name.clone(),
            None => {
                let name = self.app_name(&identity);
                self.names.insert(identity.key.clone(), name.clone());
                name
            }
        };
        self.menu_bar.set_app_name(&name);
        self.frontmost = Some(Frontmost {
            key: identity.key,
            name,
        });
    }

    /// What to call an app: its name in the Apps window, else what its
    /// program calls itself, else its file name.
    fn app_name(&self, identity: &AppIdentity) -> String {
        let executable = identity
            .icon_sources
            .iter()
            .find(|source| source.to_ascii_lowercase().ends_with(".exe"));
        if executable.is_some_and(|path| path.to_ascii_lowercase().ends_with("\\explorer.exe")) {
            // The desktop and Explorer windows, as Finder on a Mac.
            return "File Explorer".into();
        }
        self.launcher
            .app_name(&identity.key)
            .or_else(|| executable.and_then(|path| self.launcher.app_name(&path.to_lowercase())))
            .or_else(|| executable.and_then(|path| status::describe_executable(path)))
            .or_else(|| {
                executable
                    .and_then(|path| std::path::Path::new(path).file_stem())
                    .map(|stem| stem.to_string_lossy().into_owned())
            })
            .unwrap_or_default()
    }

    fn refresh_dock(&mut self) {
        let items = shelf::arrange(self.pins.apps(), self.apps.apps());
        if items != self.items {
            if self.peek.is_open() {
                self.close_peek();
            }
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
            Some(Item::App { identity, .. }) => {
                self.launcher.close();
                self.click_app(index, &identity);
            }
            None => {}
        }
    }

    fn click_app(&mut self, index: usize, identity: &AppIdentity) {
        let Some(app) = self.apps.find(&identity.key) else {
            log::info!("click on {}: launching", identity.key);
            shell::launch(&identity.icon_sources);
            return;
        };
        let action = app.click_action(toplevel::foreground(), toplevel::is_minimized);
        log::info!("click on {}: {action:?}", identity.key);
        match action {
            Some(ClickAction::Minimize(window)) => toplevel::minimize(window),
            Some(ClickAction::ShowPicker) => {
                let action = self.peek.open_now(index);
                self.peek_act(action);
            }
            Some(ClickAction::Activate(window)) => self.show_window(window),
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

    /// An app's windows, most recently active first.
    fn windows_of(&self, identity: &AppIdentity) -> Vec<AppWindow> {
        self.apps
            .find(&identity.key)
            .map(|app| app.windows.as_slice())
            .unwrap_or_default()
            .iter()
            .map(|&id| AppWindow {
                id,
                title: toplevel::title(id),
                minimized: toplevel::is_minimized(id),
            })
            .collect()
    }

    /// The pointer moved: the window picker opens when it rests on an app
    /// with several windows, and closes when it has left both.
    fn peek_pointer(&mut self, position: Point) {
        let over_item = self
            .dock
            .item_at_screen(position)
            .filter(|&index| matches!(self.items.get(index), Some(Item::App { windows, .. }) if *windows > 1));
        let over_panel = peek::bounds().is_some_and(|panel| panel.contains(position));
        let action = self.peek.on_pointer(Instant::now(), over_item, over_panel);
        self.peek_act(action);
    }

    fn peek_act(&mut self, action: dock_peek::Action) {
        match action {
            dock_peek::Action::Open(index) => self.open_peek(index),
            dock_peek::Action::Close => self.close_peek(),
            dock_peek::Action::None => {}
        }
        let wants = self.peek.is_active();
        if wants != self.peek_ticking {
            if wants {
                self.window.start_timer(PEEK_TIMER, PEEK_INTERVAL);
            } else {
                self.window.stop_timer(PEEK_TIMER);
            }
            self.peek_ticking = wants;
        }
    }

    fn open_peek(&mut self, index: usize) {
        let Some(Item::App { identity, .. }) = self.items.get(index).cloned() else {
            return self.close_peek();
        };
        let Some((icon, dock_top)) = self.dock.icon_on_screen(index) else {
            return self.close_peek();
        };
        let windows = self.windows_of(&identity);
        let monitor = self.dock.monitor();
        let layout =
            dock_peek::layout(windows.len(), icon, dock_top, monitor.bounds, monitor.scale);
        log::info!(
            "window picker for {}: {} windows",
            identity.key,
            windows.len()
        );
        peek::show(windows, layout, monitor.scale, self.window);
        self.dock.set_pinned(Instant::now(), true);
    }

    /// Closes the window picker, whatever opened it.
    fn close_peek(&mut self) {
        self.peek.close();
        peek::close();
        self.dock.set_pinned(Instant::now(), false);
    }

    /// The right-click menu for an app.
    fn app_menu(&mut self, identity: &AppIdentity, pinned: bool) {
        let running = self.apps.find(&identity.key);
        let sources = running.map_or(&identity.icon_sources, |app| &app.identity.icon_sources);
        let new_window = shell::new_window_executable(sources);
        let windows = self.windows_of(identity);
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
    /// The Windows key on its own brings up the dock; Win+Space opens the
    /// Apps window to search, as ⌘-Space opens Spotlight.
    fn hotkey(&mut self, hotkey: Hotkey) {
        log::info!("shortcut: {hotkey:?}");
        match hotkey {
            Hotkey::Dock => {
                self.launcher.close();
                self.dock.toggle_summoned(Instant::now());
            }
            Hotkey::Search if !self.launcher.is_available() => shell::toggle_start_menu(),
            Hotkey::Search => {
                self.dock.dismiss(Instant::now());
                if self.launcher.toggle() {
                    self.dock.raise();
                }
            }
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

    /// A click in the menu bar. The menus are Andril's; the status items
    /// open Windows' own panels for now.
    fn menu_bar_click(&mut self, click: Click) {
        log::info!("menu bar: {:?}", click.item);
        match click.item {
            BarItem::System => self.system_menu(click.anchor),
            BarItem::App => self.frontmost_menu(click.anchor),
            BarItem::Tray => crate::platform::tray::toggle(click.anchor),
            BarItem::Network => {
                if !shell::open_location("ms-availablenetworks:") {
                    keyboard::send_shortcut(&[VK_LWIN, VK_A]);
                }
            }
            BarItem::Sound => keyboard::send_shortcut(&[VK_LWIN, VK_CONTROL, VK_V]),
            BarItem::Battery | BarItem::ControlCenter => {
                keyboard::send_shortcut(&[VK_LWIN, VK_A]);
            }
            BarItem::Clock => keyboard::send_shortcut(&[VK_LWIN, VK_N]),
        }
    }

    /// The menu at the far left of the menu bar, in place of the Apple
    /// menu.
    fn system_menu(&mut self, anchor: crate::geometry::Point) {
        let item = |id, label: &str| MenuEntry::Item {
            id,
            label: label.into(),
            checked: false,
        };
        let entries = [
            item(SYSTEM_ABOUT, "About This PC"),
            MenuEntry::Separator,
            item(SYSTEM_SETTINGS, "System Settings…"),
            item(SYSTEM_STORE, "Microsoft Store…"),
            MenuEntry::Separator,
            item(SYSTEM_FORCE_QUIT, "Force Quit…"),
            MenuEntry::Separator,
            item(SYSTEM_SLEEP, "Sleep"),
            item(SYSTEM_RESTART, "Restart…"),
            item(SYSTEM_SHUT_DOWN, "Shut Down…"),
            MenuEntry::Separator,
            item(SYSTEM_LOCK, "Lock Screen"),
            item(SYSTEM_LOG_OUT, &format!("Log Out {}…", status::user_name())),
        ];
        self.menu_bar.set_open(Some(BarItem::System));
        let choice = self.window.popup_menu_below(&entries, anchor);
        self.menu_bar.set_open(None);
        let location = match choice {
            Some(SYSTEM_ABOUT) => "ms-settings:about",
            Some(SYSTEM_SETTINGS) => "ms-settings:",
            Some(SYSTEM_STORE) => "ms-windows-store:",
            Some(SYSTEM_FORCE_QUIT) => "taskmgr.exe",
            _ => "",
        };
        if !location.is_empty() {
            shell::open_location(location);
            return;
        }
        let power = match choice {
            Some(SYSTEM_SLEEP) => Power::Sleep,
            Some(SYSTEM_RESTART) => Power::Restart,
            Some(SYSTEM_SHUT_DOWN) => Power::ShutDown,
            Some(SYSTEM_LOCK) => Power::Lock,
            Some(SYSTEM_LOG_OUT) => Power::LogOut,
            _ => return,
        };
        session::perform(power, self.menu_bar.dialog_owner());
    }

    /// The menu under the frontmost app's name.
    fn frontmost_menu(&mut self, anchor: crate::geometry::Point) {
        let Some(frontmost) = &self.frontmost else {
            return;
        };
        let (key, name) = (frontmost.key.clone(), frontmost.name.clone());
        let item = |id, label: String| MenuEntry::Item {
            id,
            label,
            checked: false,
        };
        let entries = [
            item(APP_HIDE, format!("Hide {name}")),
            item(APP_HIDE_OTHERS, "Hide Others".into()),
            item(APP_SHOW_ALL, "Show All".into()),
            MenuEntry::Separator,
            item(APP_QUIT, format!("Quit {name}")),
        ];
        self.menu_bar.set_open(Some(BarItem::App));
        let choice = self.window.popup_menu_below(&entries, anchor);
        self.menu_bar.set_open(None);
        let windows = |frontmost: bool| -> Vec<WindowId> {
            self.apps
                .apps()
                .iter()
                .filter(|app| (app.identity.key == key) == frontmost)
                .flat_map(|app| app.windows.iter().copied())
                .collect()
        };
        match choice {
            Some(APP_HIDE) => windows(true).into_iter().for_each(toplevel::minimize),
            Some(APP_HIDE_OTHERS) => windows(false).into_iter().for_each(toplevel::minimize),
            Some(APP_SHOW_ALL) => self
                .apps
                .apps()
                .iter()
                .flat_map(|app| app.windows.iter().copied())
                .filter(|&window| toplevel::is_minimized(window))
                .for_each(toplevel::restore_quietly),
            Some(APP_QUIT) => windows(true).into_iter().for_each(toplevel::close),
            _ => {}
        }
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
                let now = Instant::now();
                self.dock.on_pointer(now, position, dy, relative, || {
                    toplevel::foreground_is_fullscreen(screen)
                });
                self.menu_bar.on_pointer(now, position, dy, relative, || {
                    toplevel::foreground_is_fullscreen(screen)
                });
                self.peek_pointer(position);
            }
            Event::Timer(PEEK_TIMER) => {
                let action = self.peek.on_tick(Instant::now());
                self.peek_act(action);
            }
            Event::Timer(menubar::ANIMATION_TIMER) => self.menu_bar.on_tick(Instant::now()),
            Event::Timer(dock::ANIMATION_TIMER) => self.dock.on_tick(Instant::now()),
            Event::Timer(
                id @ (launcher::ANIMATION_TIMER | launcher::CARET_TIMER | launcher::FOCUS_TIMER),
            ) => {
                self.launcher.on_timer(id, Instant::now());
            }
            Event::Timer(RECONCILE_TIMER) => {
                self.suppressor.enforce();
                self.refresh();
                self.menu_bar.tick();
            }
            Event::Timer(_) => {}
            Event::WindowsChanged => self.refresh(),
            Event::Click(point) => {
                self.close_peek();
                self.menu_bar.close_panel();
                // A click on the dock dismisses the Apps window, as one on
                // the Dock dismisses Spotlight; the Apps button toggles it.
                match self.dock.item_at(point) {
                    Some(index) => self.click(index),
                    None => self.launcher.close(),
                }
            }
            Event::ContextMenu(point) => {
                self.close_peek();
                self.menu_bar.close_panel();
                self.launcher.close();
                self.context_menu(self.dock.item_at(point));
            }
            Event::OverviewSelected(window) => {
                self.close_peek();
                self.show_window(window);
            }
            Event::Drawer(input) => {
                if let Some(request) = self.launcher.on_input(input) {
                    self.drawer_menu(request);
                }
            }
            Event::Background => {
                self.launcher.on_background();
                self.menu_bar.on_background();
            }
            Event::Panel(input) => self.menu_bar.on_panel_input(input),
            Event::MenuBar(input) => {
                if matches!(input, crate::platform::menubar::Input::Press(_)) {
                    self.launcher.close();
                }
                if let Some(click) = self.menu_bar.on_input(input) {
                    self.menu_bar_click(click);
                }
            }
            Event::PressedOutside => self.dock.dismiss(Instant::now()),
            Event::Hotkey(hotkey) => {
                self.close_peek();
                self.menu_bar.close_panel();
                self.hotkey(hotkey);
            }
            Event::DisplayChanged => {
                self.dock.set_monitor(monitor::primary());
                self.launcher.set_monitor(monitor::primary());
                self.menu_bar.set_monitor(monitor::primary());
                self.suppressor.enforce();
            }
            Event::TaskbarCreated => {
                // Explorer restarted, without the agent.
                self.suppressor.enforce();
                self.agent.ensure();
            }
            Event::SessionEnding => self.suppressor.release(),
        }
    }
}
