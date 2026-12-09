//! The Apps window: every installed app, searchable, opened from the dock's
//! launcher tile. Modelled on the Apps view of Spotlight in current macOS: a
//! floating frosted panel in the upper middle of the screen with a search
//! field, category tabs along the top, a More button to switch between grid
//! and list, and apps in alphabetical order.
//!
//! This file is the controller. [`catalog`] decides what counts as an app,
//! [`category`] sorts apps into tabs, [`search`] ranks names, [`layout`]
//! places things and [`view`] draws them; the window lives in
//! `platform::drawer`. Slow work (reading the catalog, loading icons) runs
//! on background threads and reports back through
//! [`Event::Background`](crate::platform::window::Event).

mod catalog;
mod category;
mod layout;
mod search;
mod view;

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use category::Category;
use layout::{Layout, Move, View};
use view::{IconState, Painter, Scene};

use crate::apps::AppIdentity;
use crate::geometry::{Point, Rect, Size};
use crate::platform::catalog::{self as shell_catalog, Entry};
use crate::platform::drawer::{self, Drawer, Input};
use crate::platform::icon;
use crate::platform::monitor::Monitor;
use crate::platform::process::Apartment;
use crate::platform::window::{MenuEntry, Notifier, Window};
use crate::render::Bitmap;

/// Timer ids; the owner forwards all of them to [`Launcher::on_timer`].
pub const ANIMATION_TIMER: usize = 200;
pub const CARET_TIMER: usize = 201;
pub const FOCUS_TIMER: usize = 202;
const ANIMATION_INTERVAL: Duration = Duration::from_millis(8);
const CARET_INTERVAL: Duration = Duration::from_millis(530);
/// How often, and how many more times, to ask for the foreground when
/// Windows refused it on opening.
const FOCUS_INTERVAL: Duration = Duration::from_millis(25);
const FOCUS_RETRIES: u32 = 8;

const FADE_IN: Duration = Duration::from_millis(140);
const FADE_OUT: Duration = Duration::from_millis(110);
/// Fraction of the remaining distance covered per animation tick.
const SCROLL_EASING: f32 = 0.3;

const ALL_APPS: &str = "All Apps";
const MENU_GRID: u32 = 1;
const MENU_LIST: u32 = 2;

/// Something only the owner can do, because it involves the dock.
pub enum Request {
    /// Show the right-click menu for an app.
    Menu { entry: Entry, identity: AppIdentity },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Closed,
    Opening(Instant),
    Open,
    Closing(Instant),
}

/// A loaded icon: the app's id, the size asked for, and the image if any.
type IconResult = (String, u32, Option<Bitmap>);
type CatalogResult = windows::core::Result<Vec<Entry>>;

pub struct Launcher {
    drawer: Option<Drawer>,
    /// The dock window, which runs the timers and owns popup menus.
    host: Window,
    notifier: Notifier,
    monitor: Monitor,
    layout: Layout,
    /// Where the window's top-left is on screen.
    origin: Point,
    phase: Phase,
    opacity: f32,
    animating: bool,
    /// Closes the window on a press elsewhere, as Spotlight closes; held
    /// only while open.
    press_watch: Option<crate::platform::press::PressWatch>,
    /// Requests for the foreground made since opening.
    focus_attempts: u32,

    /// Every app, sorted by name, and each one's category.
    apps: Vec<Entry>,
    categories: Vec<Category>,
    /// "All Apps" followed by the categories that have apps.
    tabs: Vec<&'static str>,
    tab_categories: Vec<Category>,
    /// Measured widths of the tab labels, kept until the tabs change.
    tab_widths: Vec<i32>,
    /// Positions in `apps` shown by the active tab, in order.
    candidates: Vec<usize>,
    /// The app names, prepared for searching.
    index: search::Index,
    active_tab: usize,
    hidden: Hidden,
    preferences: Preferences,

    query: String,
    /// Indices into `apps` matching the tab and query, best first.
    results: Vec<usize>,
    /// Index into `results`.
    selected: Option<usize>,
    scroll: f32,
    scroll_target: f32,
    caret_visible: bool,

    painter: Painter,
    icons: HashMap<String, IconState>,
    icon_queue: Arc<IconQueue>,
    icon_results: Receiver<IconResult>,

    catalog_sender: Sender<CatalogResult>,
    catalog_results: Receiver<CatalogResult>,
    catalog_loading: bool,

    /// The panel's background for the current opening.
    chrome: Option<Bitmap>,
    /// The frame being drawn; dropped while the window is closed.
    canvas: Option<Bitmap>,
}

impl Launcher {
    /// `host` is the dock window: it runs the animation timers and owns
    /// menus. Loading starts straight away so the first open is instant.
    pub fn new(host: Window, monitor: Monitor) -> Self {
        let drawer = Drawer::create()
            .inspect_err(|error| log::error!("could not create the Apps window: {error}"))
            .ok();
        let notifier = host.notifier();
        let (icon_queue, icon_results) = IconQueue::spawn(notifier);
        let (catalog_sender, catalog_results) = channel();
        let preferences = Preferences::load();
        let mut launcher = Self {
            drawer,
            host,
            notifier,
            monitor,
            layout: Layout::compute(
                screen_size(monitor),
                monitor.scale,
                preferences.view,
                0,
                &[],
            ),
            origin: Point::default(),
            phase: Phase::Closed,
            press_watch: None,
            focus_attempts: 0,
            opacity: 0.0,
            animating: false,
            apps: Vec::new(),
            categories: Vec::new(),
            tabs: vec![ALL_APPS],
            tab_categories: Vec::new(),
            tab_widths: Vec::new(),
            candidates: Vec::new(),
            index: search::Index::default(),
            active_tab: 0,
            hidden: Hidden::load(),
            preferences,
            query: String::new(),
            results: Vec::new(),
            selected: None,
            scroll: 0.0,
            scroll_target: 0.0,
            caret_visible: true,
            painter: Painter::default(),
            icons: HashMap::new(),
            icon_queue,
            icon_results,
            catalog_sender,
            catalog_results,
            catalog_loading: false,
            chrome: None,
            canvas: None,
        };
        launcher.update_tabs();
        launcher.update_results();
        launcher.reload_catalog();
        launcher
    }

    /// False if the window could not be created.
    /// The name of the installed app behind `key` (a dock identity key or
    /// an executable path), as listed in the Apps window.
    pub fn app_name(&self, key: &str) -> Option<String> {
        self.apps
            .iter()
            .find(|entry| catalog::dock_identity(entry).key == key)
            .or_else(|| {
                self.apps
                    .iter()
                    .find(|entry| entry.target.eq_ignore_ascii_case(key))
            })
            .map(|entry| entry.name.clone())
    }

    pub fn is_available(&self) -> bool {
        self.drawer.is_some()
    }

    pub fn is_open(&self) -> bool {
        matches!(self.phase, Phase::Opening(_) | Phase::Open)
    }

    /// Opens the window, or closes it if it is open. Returns whether it is
    /// now opening.
    pub fn toggle(&mut self) -> bool {
        if self.is_open() {
            self.close();
            false
        } else {
            self.open()
        }
    }

    fn open(&mut self) -> bool {
        let Some(drawer) = self.drawer else {
            return false;
        };
        if self.phase != Phase::Closed {
            // Still fading out: take it away now so the capture below does
            // not include it.
            drawer.hide();
        }
        self.query.clear();
        self.active_tab = 0;
        self.selected = None;
        self.scroll = 0.0;
        self.scroll_target = 0.0;
        self.caret_visible = true;
        self.update_candidates();
        self.update_results();

        self.origin = self.layout.origin(self.monitor.bounds);
        let panel = self.layout.panel;
        let behind = drawer::capture(Rect::new(
            self.origin.x + panel.left,
            self.origin.y + panel.top,
            self.origin.x + panel.right,
            self.origin.y + panel.bottom,
        ));
        self.chrome = Some(view::chrome(&self.layout, behind.as_ref()));

        self.phase = Phase::Opening(Instant::now());
        self.opacity = 0.0;
        self.paint();
        drawer.show();
        self.focus_attempts = 1;
        if drawer.has_focus() {
            log::info!("apps: opened with keyboard focus");
        } else {
            self.host.start_timer(FOCUS_TIMER, FOCUS_INTERVAL);
        }
        self.press_watch = drawer.watch_outside_presses();
        self.set_animating(true);
        self.host.start_timer(CARET_TIMER, CARET_INTERVAL);
        // Pick up apps installed or removed since the last look.
        self.reload_catalog();
        true
    }

    pub fn close(&mut self) {
        if self.is_open() {
            self.phase = Phase::Closing(Instant::now());
            self.host.stop_timer(CARET_TIMER);
            self.host.stop_timer(FOCUS_TIMER);
            self.press_watch = None;
            self.set_animating(true);
        }
    }

    /// Asks for the foreground again until Windows gives it.
    fn retry_focus(&mut self) {
        let Some(drawer) = self.drawer.filter(|_| self.is_open()) else {
            self.host.stop_timer(FOCUS_TIMER);
            return;
        };
        if drawer.has_focus() {
            log::info!(
                "apps: opened; keyboard focus after {} tries",
                self.focus_attempts
            );
            self.host.stop_timer(FOCUS_TIMER);
        } else if self.focus_attempts > FOCUS_RETRIES {
            log::warn!("apps: opened but Windows did not give it keyboard focus");
            self.host.stop_timer(FOCUS_TIMER);
        } else {
            self.focus_attempts += 1;
            drawer.take_foreground();
        }
    }

    /// Takes the keyboard back after a menu, and redraws in case a paint
    /// was missed while the menu was up.
    pub fn refocus(&self) {
        if self.is_open()
            && let Some(drawer) = self.drawer
        {
            drawer.focus();
            drawer.invalidate();
        }
    }

    /// Starts an app and closes the window.
    pub fn launch(&mut self, entry: Entry) {
        log::info!("apps: opening {} ({})", entry.name, entry.id);
        self.close();
        std::thread::spawn(move || {
            if let Err(error) = shell_catalog::launch(&entry) {
                log::warn!("could not open {}: {error}", entry.id);
            }
        });
    }

    /// Removes an app from the window, remembered across runs.
    pub fn hide(&mut self, entry: &Entry) {
        log::info!("apps: hiding {}", entry.id);
        self.hidden.add(&entry.id);
        let apps = self
            .apps
            .iter()
            .filter(|app| app.id != entry.id)
            .cloned()
            .collect();
        self.set_apps(apps);
    }

    pub fn set_monitor(&mut self, monitor: Monitor) {
        if monitor == self.monitor {
            return;
        }
        if monitor.scale != self.monitor.scale {
            self.icons.clear();
            self.painter.reset();
        }
        self.painter.forget_labels();
        self.monitor = monitor;
        self.close();
        self.update_tabs();
        self.update_results();
        self.queue_all_icons();
    }

    pub fn on_timer(&mut self, id: usize, now: Instant) {
        match id {
            ANIMATION_TIMER => self.animate(now),
            CARET_TIMER => {
                self.caret_visible = !self.caret_visible;
                self.invalidate();
            }
            FOCUS_TIMER => self.retry_focus(),
            _ => {}
        }
    }

    pub fn on_input(&mut self, input: Input) -> Option<Request> {
        if input == Input::Paint {
            self.paint();
            return None;
        }
        if !self.is_open() {
            return None;
        }
        match input {
            Input::Char(c) => {
                self.query.push(c);
                self.query_changed();
            }
            Input::Key { code, control, .. } => self.key(code, control),
            Input::Click(point) => self.click(point),
            Input::ContextMenu(point) => {
                let index = self
                    .layout
                    .grid
                    .index_at(point, self.scroll.round() as i32)?;
                self.selected = Some(index);
                self.invalidate();
                let entry = self.apps[self.results[index]].clone();
                let identity = catalog::dock_identity(&entry);
                return Some(Request::Menu { entry, identity });
            }
            Input::Wheel(delta) => {
                let step = delta as f32 / 120.0 * self.layout.grid.cell_height as f32 * 0.9;
                self.scroll_to(self.scroll_target - step);
            }
            Input::Deactivated { to_own_window } => {
                if !to_own_window {
                    self.close();
                }
            }
            Input::PressedOutside | Input::CloseRequested => self.close(),
            Input::Paint => {}
        }
        None
    }

    /// Collects whatever the background threads have finished.
    pub fn on_background(&mut self) {
        while let Ok(result) = self.catalog_results.try_recv() {
            self.catalog_loading = false;
            match result {
                Ok(entries) => self.set_apps(catalog::apps(entries, &self.hidden.ids)),
                Err(error) => log::warn!("could not read the app catalog: {error}"),
            }
        }
        let size = self.layout.metrics.icon as u32;
        let mut changed = false;
        while let Ok((id, loaded_size, icon)) = self.icon_results.try_recv() {
            if loaded_size == size {
                let state = icon.map_or(IconState::Missing, IconState::Ready);
                self.icons.insert(id, state);
                changed = true;
            }
        }
        if changed {
            self.invalidate();
        }
    }

    fn key(&mut self, code: u16, control: bool) {
        const BACKSPACE: u16 = 0x08;
        const TAB: u16 = 0x09;
        const ENTER: u16 = 0x0D;
        const ESCAPE: u16 = 0x1B;
        const PAGE_UP: u16 = 0x21;
        const PAGE_DOWN: u16 = 0x22;
        const END: u16 = 0x23;
        const HOME: u16 = 0x24;
        const LEFT: u16 = 0x25;
        const UP: u16 = 0x26;
        const RIGHT: u16 = 0x27;
        const DOWN: u16 = 0x28;

        let step = match code {
            ESCAPE => {
                // Like Spotlight: the first Escape clears the search.
                if self.query.is_empty() {
                    self.close();
                } else {
                    self.query.clear();
                    self.query_changed();
                }
                return;
            }
            ENTER => {
                let index = self
                    .selected
                    .or_else(|| (!self.query.is_empty()).then_some(0));
                if let Some(&app) = index.and_then(|index| self.results.get(index)) {
                    self.launch(self.apps[app].clone());
                }
                return;
            }
            BACKSPACE => {
                if control {
                    let kept = self.query.trim_end().rfind(' ').map_or(0, |i| i + 1);
                    self.query.truncate(kept);
                } else {
                    self.query.pop();
                }
                self.query_changed();
                return;
            }
            LEFT => Move::Left,
            RIGHT | TAB => Move::Right,
            UP => Move::Up,
            DOWN => Move::Down,
            PAGE_UP => Move::PageUp,
            PAGE_DOWN => Move::PageDown,
            HOME => Move::Home,
            END => Move::End,
            _ => return,
        };
        self.selected = layout::navigate(self.selected, step, &self.layout.grid);
        if let Some(index) = self.selected {
            let target = self
                .layout
                .grid
                .reveal(index, self.scroll_target.round() as i32);
            self.scroll_to(target as f32);
        }
        self.invalidate();
    }

    fn click(&mut self, point: Point) {
        if !self.layout.panel.contains(point) {
            // The shadow around the panel: a click outside it, which
            // dismisses, as clicking anywhere else does.
            self.close();
            return;
        }
        if let Some(tab) = self.layout.tab_at(point) {
            self.select_tab(tab);
        } else if self.layout.more.contains(point) {
            self.view_menu();
        } else if let Some(index) = self.layout.grid.index_at(point, self.scroll.round() as i32) {
            self.launch(self.apps[self.results[index]].clone());
        }
    }

    fn select_tab(&mut self, tab: usize) {
        if tab == self.active_tab && self.query.is_empty() {
            return;
        }
        self.active_tab = tab;
        self.query.clear();
        self.selected = None;
        self.scroll = 0.0;
        self.scroll_target = 0.0;
        self.update_candidates();
        self.update_results();
        self.invalidate();
    }

    /// The More button's menu: Grid or List.
    fn view_menu(&mut self) {
        let view = self.preferences.view;
        let entries = [
            MenuEntry::Item {
                id: MENU_GRID,
                label: "Grid".into(),
                checked: view == View::Grid,
            },
            MenuEntry::Item {
                id: MENU_LIST,
                label: "List".into(),
                checked: view == View::List,
            },
        ];
        let chosen = match self.host.popup_menu(&entries) {
            Some(MENU_GRID) => Some(View::Grid),
            Some(MENU_LIST) => Some(View::List),
            _ => None,
        };
        if let Some(view) = chosen.filter(|&chosen| chosen != view) {
            self.preferences.set_view(view);
            self.painter.forget_labels();
            let selected = self.selected;
            self.update_results();
            self.selected = selected;
            self.scroll = 0.0;
            self.scroll_target =
                selected.map_or(0, |index| self.layout.grid.reveal(index, 0)) as f32;
            self.scroll = self.scroll_target;
        }
        self.refocus();
    }

    fn query_changed(&mut self) {
        // A search covers every app, as in Spotlight.
        if self.active_tab != 0 {
            self.active_tab = 0;
            self.update_candidates();
        }
        self.update_results();
        self.selected = (!self.query.is_empty() && !self.results.is_empty()).then_some(0);
        self.scroll = 0.0;
        self.scroll_target = 0.0;
        self.caret_visible = true;
        self.host.start_timer(CARET_TIMER, CARET_INTERVAL);
        self.invalidate();
    }

    /// Recomputes the tabs from the apps' categories. Only needed when the
    /// apps or the display scale change.
    fn update_tabs(&mut self) {
        self.tab_categories = Category::ALL
            .into_iter()
            .filter(|category| self.categories.contains(category))
            .collect();
        self.tabs = std::iter::once(ALL_APPS)
            .chain(self.tab_categories.iter().map(|category| category.label()))
            .collect();
        let metrics = layout::Metrics::for_scale(self.monitor.scale);
        self.tab_widths = self.painter.tab_widths(metrics.tab_font, &self.tabs);
        if self.active_tab > self.tab_categories.len() {
            self.active_tab = 0;
        }
        self.update_candidates();
    }

    /// Recomputes which apps the active tab shows.
    fn update_candidates(&mut self) {
        let category = self
            .active_tab
            .checked_sub(1)
            .map(|index| self.tab_categories[index]);
        self.candidates = (0..self.apps.len())
            .filter(|&index| category.is_none_or(|category| self.categories[index] == category))
            .collect();
    }

    /// Recomputes the results for the current tab and query, and the
    /// layout. This runs on every keystroke, so it does only the search
    /// itself and some arithmetic.
    fn update_results(&mut self) {
        self.results = self.index.rank(&self.query, &self.candidates);
        self.selected = self.selected.filter(|&index| index < self.results.len());
        self.layout = Layout::compute(
            screen_size(self.monitor),
            self.monitor.scale,
            self.preferences.view,
            self.results.len(),
            &self.tab_widths,
        );
        let max = self.layout.grid.max_scroll() as f32;
        self.scroll = self.scroll.clamp(0.0, max);
        self.scroll_target = self.scroll_target.clamp(0.0, max);
    }

    fn set_apps(&mut self, apps: Vec<Entry>) {
        if apps == self.apps {
            return;
        }
        log::info!("apps: {} apps", apps.len());
        let selected_id = self
            .selected
            .and_then(|index| self.results.get(index))
            .map(|&app| self.apps[app].id.clone());
        let active_category = self
            .active_tab
            .checked_sub(1)
            .map(|index| self.tab_categories[index]);
        self.categories = apps.iter().map(category::classify).collect();
        self.index = search::Index::new(apps.iter().map(|app| app.name.as_str()));
        self.apps = apps;
        // Keep the same tab and app selected if they are still there.
        self.active_tab = active_category
            .and_then(|category| {
                Category::ALL
                    .into_iter()
                    .filter(|c| self.categories.contains(c))
                    .position(|c| c == category)
            })
            .map_or(0, |position| position + 1);
        self.update_tabs();
        self.update_results();
        self.selected =
            selected_id.and_then(|id| self.results.iter().position(|&app| self.apps[app].id == id));
        self.queue_all_icons();
        self.invalidate();
    }

    fn scroll_to(&mut self, target: f32) {
        self.scroll_target = target.clamp(0.0, self.layout.grid.max_scroll() as f32);
        if (self.scroll_target - self.scroll).abs() >= 0.5 {
            self.set_animating(true);
        }
    }

    fn animate(&mut self, now: Instant) {
        let Some(drawer) = self.drawer else {
            return;
        };
        let mut busy = false;
        match self.phase {
            Phase::Opening(start) => {
                let t = now.duration_since(start).as_secs_f32() / FADE_IN.as_secs_f32();
                self.opacity = ease_out(t);
                drawer.set_opacity(self.opacity);
                if t >= 1.0 {
                    self.phase = Phase::Open;
                } else {
                    busy = true;
                }
            }
            Phase::Closing(start) => {
                let t = now.duration_since(start).as_secs_f32() / FADE_OUT.as_secs_f32();
                self.opacity = 1.0 - ease_out(t);
                drawer.set_opacity(self.opacity);
                if t >= 1.0 {
                    drawer.hide();
                    self.phase = Phase::Closed;
                    self.canvas = None;
                    self.chrome = None;
                } else {
                    busy = true;
                }
            }
            Phase::Open | Phase::Closed => {}
        }
        let distance = self.scroll_target - self.scroll;
        if distance.abs() >= 0.5 && self.phase != Phase::Closed {
            self.scroll += distance * SCROLL_EASING;
            busy = true;
            self.invalidate();
        } else if self.scroll != self.scroll_target {
            self.scroll = self.scroll_target;
            self.invalidate();
        }
        self.set_animating(busy);
    }

    fn set_animating(&mut self, animating: bool) {
        if animating != self.animating {
            if animating {
                self.host.start_timer(ANIMATION_TIMER, ANIMATION_INTERVAL);
            } else {
                self.host.stop_timer(ANIMATION_TIMER);
            }
            self.animating = animating;
        }
    }

    fn invalidate(&self) {
        if self.phase != Phase::Closed
            && let Some(drawer) = self.drawer
        {
            drawer.invalidate();
        }
    }

    fn reload_catalog(&mut self) {
        if self.catalog_loading {
            return;
        }
        self.catalog_loading = true;
        let sender = self.catalog_sender.clone();
        let notifier = self.notifier;
        std::thread::spawn(move || {
            let _ = sender.send(shell_catalog::load());
            notifier.notify();
        });
    }

    fn queue_all_icons(&mut self) {
        let size = self.layout.metrics.icon as u32;
        for app in &self.apps {
            if !self.icons.contains_key(&app.id) {
                self.icons.insert(app.id.clone(), IconState::Pending);
                self.icon_queue.push(IconJob::new(app, size), false);
            }
        }
    }

    fn paint(&mut self) {
        let Some(drawer) = self.drawer else {
            return;
        };
        if self.phase == Phase::Closed {
            return;
        }
        let size = self.layout.window;
        let (width, height) = (size.width.max(1) as u32, size.height.max(1) as u32);
        let mut canvas = self
            .canvas
            .take()
            .filter(|canvas| canvas.width() == width && canvas.height() == height)
            .unwrap_or_else(|| Bitmap::new(width, height));
        let scene = Scene {
            layout: &self.layout,
            query: &self.query,
            caret: self.caret_visible && self.is_open(),
            tabs: &self.tabs,
            active_tab: self.active_tab,
            apps: &self.apps,
            results: &self.results,
            selected: self.selected,
            scroll: self.scroll.round() as i32,
            icons: &self.icons,
            chrome: self.chrome.as_ref(),
        };
        let wanted = self.painter.paint(&mut canvas, &scene);
        drawer.present(&canvas, self.origin, self.opacity);
        self.canvas = Some(canvas);

        // Icons on screen jump the loading queue.
        let size = self.layout.metrics.icon as u32;
        for index in wanted {
            let app = &self.apps[self.results[index]];
            self.icons.insert(app.id.clone(), IconState::Pending);
            self.icon_queue.push(IconJob::new(app, size), true);
        }
    }
}

fn screen_size(monitor: Monitor) -> Size {
    Size {
        width: monitor.bounds.width(),
        height: monitor.bounds.height(),
    }
}

fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// The apps the window lists, in its order. Any thread.
pub fn installed_apps() -> windows::core::Result<Vec<Entry>> {
    Ok(catalog::apps(shell_catalog::load()?, &Hidden::load().ids))
}

/// Renders the Apps window as it would look over the primary display right
/// now, composited onto what is on screen, synchronously, for checking the
/// design without opening it. `tab` 0 is All Apps; `selected` is a position
/// in the results.
pub fn preview(
    query: &str,
    tab: usize,
    view: Option<&str>,
    selected: Option<usize>,
) -> windows::core::Result<Bitmap> {
    let _apartment = Apartment::enter()?;
    let monitor = crate::platform::monitor::primary();
    let apps = catalog::apps(shell_catalog::load()?, &Hidden::load().ids);
    let categories: Vec<Category> = apps.iter().map(category::classify).collect();
    let tab_categories: Vec<Category> = Category::ALL
        .into_iter()
        .filter(|category| categories.contains(category))
        .collect();
    let tabs: Vec<&str> = std::iter::once(ALL_APPS)
        .chain(tab_categories.iter().map(|category| category.label()))
        .collect();
    let category = tab
        .checked_sub(1)
        .and_then(|index| tab_categories.get(index));
    let candidates: Vec<usize> = (0..apps.len())
        .filter(|&index| category.is_none_or(|category| categories[index] == *category))
        .collect();
    let results =
        search::Index::new(apps.iter().map(|app| app.name.as_str())).rank(query, &candidates);

    let view = match view {
        Some("list") => View::List,
        Some("grid") => View::Grid,
        _ => Preferences::load().view,
    };
    let mut painter = Painter::default();
    let metrics = layout::Metrics::for_scale(monitor.scale);
    let widths = painter.tab_widths(metrics.tab_font, &tabs);
    let layout = Layout::compute(
        screen_size(monitor),
        monitor.scale,
        view,
        results.len(),
        &widths,
    );
    let origin = layout.origin(monitor.bounds);
    let window = Rect::new(
        origin.x,
        origin.y,
        origin.x + layout.window.width,
        origin.y + layout.window.height,
    );
    let panel = layout.panel;
    let behind = drawer::capture(Rect::new(
        origin.x + panel.left,
        origin.y + panel.top,
        origin.x + panel.right,
        origin.y + panel.bottom,
    ));
    let chrome = view::chrome(&layout, behind.as_ref());

    let visible = (layout.grid.visible_rows() + 1) * layout.grid.columns;
    let size = layout.metrics.icon as u32;
    let icons = results
        .iter()
        .take(visible)
        .map(|&app| {
            let job = IconJob::new(&apps[app], size);
            let icon = job
                .sources
                .iter()
                .find_map(|source| icon::load(source, size));
            (job.id, icon.map_or(IconState::Missing, IconState::Ready))
        })
        .collect();

    let mut frame = Bitmap::new(layout.window.width as u32, layout.window.height as u32);
    let started = Instant::now();
    painter.paint(
        &mut frame,
        &Scene {
            layout: &layout,
            query,
            caret: true,
            tabs: &tabs,
            active_tab: tab.min(tabs.len() - 1),
            apps: &apps,
            results: &results,
            selected,
            scroll: 0,
            icons: &icons,
            chrome: Some(&chrome),
        },
    );
    eprintln!(
        "apps window frame: {:?}, {} apps, tabs: {}",
        started.elapsed(),
        results.len(),
        tabs.join(", ")
    );
    // Show it over what is actually behind it.
    let mut composite = drawer::capture(window)
        .unwrap_or_else(|| Bitmap::new(layout.window.width as u32, layout.window.height as u32));
    composite.draw(&frame, 0, 0);
    Ok(composite)
}

/// One icon to load: the app's id, where to load it from, and its size.
struct IconJob {
    id: String,
    sources: Vec<String>,
    size: u32,
}

impl IconJob {
    fn new(entry: &Entry, size: u32) -> Self {
        // A program's own file first: for shortcuts the shell may answer
        // with a generic placeholder while it extracts the real icon in the
        // background, whereas reading an executable is immediate.
        let executable = entry.target.to_ascii_lowercase().ends_with(".exe");
        let mut sources = Vec::new();
        if executable {
            sources.push(entry.target.clone());
        }
        sources.push(entry.parsing_name());
        Self {
            id: entry.id.clone(),
            sources,
            size,
        }
    }
}

/// Icon loading on one background thread, with a queue the UI can reorder
/// so whatever is on screen loads first.
struct IconQueue {
    jobs: Mutex<VecDeque<IconJob>>,
    ready: Condvar,
}

impl IconQueue {
    fn spawn(notifier: Notifier) -> (Arc<Self>, Receiver<IconResult>) {
        let queue = Arc::new(Self {
            jobs: Mutex::new(VecDeque::new()),
            ready: Condvar::new(),
        });
        let (sender, results) = channel();
        let worker = Arc::clone(&queue);
        std::thread::spawn(move || {
            let _apartment = Apartment::enter();
            loop {
                let job = {
                    let mut jobs = worker.jobs.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
                        match jobs.pop_front() {
                            Some(job) => break job,
                            None => {
                                jobs = worker.ready.wait(jobs).unwrap_or_else(|e| e.into_inner())
                            }
                        }
                    }
                };
                let icon = job
                    .sources
                    .iter()
                    .find_map(|source| icon::load(source, job.size));
                if sender.send((job.id, job.size, icon)).is_err() {
                    break;
                }
                notifier.notify();
            }
        });
        (queue, results)
    }

    /// Queues a job, or moves it to the front if `urgent`.
    fn push(&self, job: IconJob, urgent: bool) {
        let mut jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        let existing = jobs
            .iter()
            .position(|queued| queued.id == job.id && queued.size == job.size);
        match (existing, urgent) {
            (Some(_), false) => return,
            (Some(index), true) => {
                if let Some(job) = jobs.remove(index) {
                    jobs.push_front(job);
                }
            }
            (None, true) => jobs.push_front(job),
            (None, false) => jobs.push_back(job),
        }
        self.ready.notify_one();
    }
}

fn settings_file(name: &str) -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|root| PathBuf::from(root).join("Andril").join(name))
}

fn save(path: &PathBuf, text: &str) {
    let result = path
        .parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| fs::write(path, text));
    if let Err(error) = result {
        log::error!("could not save {}: {error}", path.display());
    }
}

/// Apps the user removed from the window, in `%APPDATA%\Andril\hidden.txt`:
/// one app id per line. Delete a line to bring an app back.
struct Hidden {
    path: Option<PathBuf>,
    ids: HashSet<String>,
}

impl Hidden {
    fn load() -> Self {
        let path = settings_file("hidden.txt");
        let ids = path
            .as_ref()
            .and_then(|path| fs::read_to_string(path).ok())
            .map(|text| parse_hidden(&text))
            .unwrap_or_default();
        Self { path, ids }
    }

    fn add(&mut self, id: &str) {
        self.ids.insert(id.to_lowercase());
        if let Some(path) = &self.path {
            let mut lines: Vec<&str> = self.ids.iter().map(String::as_str).collect();
            lines.sort_unstable();
            save(path, &(lines.join("\n") + "\n"));
        }
    }
}

fn parse_hidden(text: &str) -> HashSet<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_lowercase)
        .collect()
}

/// Grid or List, chosen from the More button, in
/// `%APPDATA%\Andril\apps-view.txt`.
struct Preferences {
    path: Option<PathBuf>,
    view: View,
}

impl Preferences {
    fn load() -> Self {
        let path = settings_file("apps-view.txt");
        let text = path.as_ref().and_then(|path| fs::read_to_string(path).ok());
        Self {
            path,
            view: parse_view(text.as_deref().unwrap_or_default()),
        }
    }

    fn set_view(&mut self, view: View) {
        self.view = view;
        if let Some(path) = &self.path {
            save(
                path,
                if view == View::List {
                    "list\n"
                } else {
                    "grid\n"
                },
            );
        }
    }
}

fn parse_view(text: &str) -> View {
    if text.trim().eq_ignore_ascii_case("list") {
        View::List
    } else {
        View::Grid
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_list_ignores_blanks_and_comments_and_case() {
        let ids = parse_hidden("# hidden apps\n\nChrome\n  Calc!App  \n");
        assert_eq!(ids, HashSet::from(["chrome".into(), "calc!app".into()]));
    }

    #[test]
    fn view_preference_defaults_to_grid() {
        assert_eq!(parse_view("list\n"), View::List);
        assert_eq!(parse_view(" LIST "), View::List);
        assert_eq!(parse_view("grid"), View::Grid);
        assert_eq!(parse_view(""), View::Grid);
        assert_eq!(parse_view("nonsense"), View::Grid);
    }

    #[test]
    fn easing_starts_and_ends_at_the_limits() {
        assert_eq!(ease_out(0.0), 0.0);
        assert_eq!(ease_out(1.0), 1.0);
        assert_eq!(ease_out(2.0), 1.0);
        assert!(ease_out(0.5) > 0.5);
    }
}
