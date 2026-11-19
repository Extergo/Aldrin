//! The app drawer: every installed app in one searchable grid, opened from
//! the dock's launcher tile. Modelled on macOS 26's Apps view: a full-screen
//! sheet over the blurred desktop picture, a search field on top, apps in
//! alphabetical order below.
//!
//! This file is the controller. [`catalog`] decides what counts as an app,
//! [`search`] ranks names, [`layout`] places things; the window lives in
//! `platform::drawer`. Slow work (reading the catalog, loading icons,
//! decoding the wallpaper) runs on background threads and reports back
//! through [`Event::Background`](crate::platform::window::Event).

mod catalog;
mod layout;
mod search;
mod view;

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

use layout::{Layout, Move};
use view::{IconState, Painter, Scene};

use crate::apps::AppIdentity;
use crate::geometry::Point;
use crate::platform::catalog::{self as shell_catalog, Entry};
use crate::platform::drawer::{Drawer, Input};
use crate::platform::monitor::Monitor;
use crate::platform::process::Apartment;
use crate::platform::window::{Notifier, Window};
use crate::platform::{icon, wallpaper};
use crate::render::Bitmap;

/// Timer ids; the owner forwards both to [`Launcher::on_timer`].
pub const ANIMATION_TIMER: usize = 200;
pub const CARET_TIMER: usize = 201;
const ANIMATION_INTERVAL: Duration = Duration::from_millis(8);
const CARET_INTERVAL: Duration = Duration::from_millis(530);

const FADE_IN: Duration = Duration::from_millis(160);
const FADE_OUT: Duration = Duration::from_millis(120);
/// Fraction of the remaining distance covered per animation tick.
const SCROLL_EASING: f32 = 0.3;

/// How much of the wallpaper's brightness survives behind the grid.
const WALLPAPER_BRIGHTNESS: f32 = 0.5;
/// The wallpaper is decoded at 1/n size, blurred, and enlarged.
const WALLPAPER_REDUCTION: u32 = 12;
const WALLPAPER_BLUR: u32 = 3;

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

/// Wallpaper file, its modification time and the size it was prepared at.
type WallpaperKey = (Option<PathBuf>, Option<SystemTime>, u32, u32);

pub struct Launcher {
    drawer: Option<Drawer>,
    timers: Window,
    notifier: Notifier,
    monitor: Monitor,
    layout: Layout,
    phase: Phase,
    animating: bool,

    /// Every app, sorted by name.
    apps: Vec<Entry>,
    hidden: Hidden,
    query: String,
    /// Indices into `apps` matching the query, best first.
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

    catalog_sender: Sender<windows::core::Result<Vec<Entry>>>,
    catalog_results: Receiver<windows::core::Result<Vec<Entry>>>,
    catalog_loading: bool,

    backdrop: Option<(WallpaperKey, Option<Bitmap>)>,
    wallpaper_sender: Sender<(WallpaperKey, Option<Bitmap>)>,
    wallpaper_results: Receiver<(WallpaperKey, Option<Bitmap>)>,
    wallpaper_loading: Option<WallpaperKey>,

    /// The frame being drawn; dropped while the drawer is closed.
    canvas: Option<Bitmap>,
}

impl Launcher {
    /// `timers` is the window whose timers drive the drawer's animation.
    /// Loading starts straight away so the first open is instant.
    pub fn new(timers: Window, monitor: Monitor) -> Self {
        let drawer = Drawer::create()
            .inspect_err(|error| log::error!("could not create the app drawer: {error}"))
            .ok();
        let notifier = timers.notifier();
        let (icon_queue, icon_results) = IconQueue::spawn(notifier);
        let (catalog_sender, catalog_results) = channel();
        let (wallpaper_sender, wallpaper_results) = channel();
        let mut launcher = Self {
            drawer,
            timers,
            notifier,
            monitor,
            layout: Layout::compute(
                monitor.bounds.width(),
                monitor.bounds.height(),
                monitor.scale,
                0,
            ),
            phase: Phase::Closed,
            animating: false,
            apps: Vec::new(),
            hidden: Hidden::load(),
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
            backdrop: None,
            wallpaper_sender,
            wallpaper_results,
            wallpaper_loading: None,
            canvas: None,
        };
        launcher.reload_catalog();
        launcher.reload_wallpaper();
        launcher
    }

    /// False if the drawer window could not be created.
    pub fn is_available(&self) -> bool {
        self.drawer.is_some()
    }

    pub fn is_open(&self) -> bool {
        matches!(self.phase, Phase::Opening(_) | Phase::Open)
    }

    /// Opens the drawer, or closes it if it is open. Returns whether it is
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
        self.query.clear();
        self.selected = None;
        self.scroll = 0.0;
        self.scroll_target = 0.0;
        self.caret_visible = true;
        self.update_results();
        self.phase = Phase::Opening(Instant::now());
        drawer.show(self.monitor.bounds);
        // Draw before the fade starts so the first visible frame is current.
        self.paint();
        self.set_animating(true);
        self.timers.start_timer(CARET_TIMER, CARET_INTERVAL);
        // Pick up apps installed or removed since the last look.
        self.reload_catalog();
        self.reload_wallpaper();
        true
    }

    pub fn close(&mut self) {
        if self.is_open() {
            self.phase = Phase::Closing(Instant::now());
            self.timers.stop_timer(CARET_TIMER);
            self.set_animating(true);
        }
    }

    /// Takes the keyboard back after a menu the owner showed.
    pub fn refocus(&self) {
        if self.is_open()
            && let Some(drawer) = self.drawer
        {
            drawer.focus();
        }
    }

    /// Starts an app and closes the drawer.
    pub fn launch(&mut self, entry: Entry) {
        log::info!("drawer: opening {} ({})", entry.name, entry.id);
        self.close();
        std::thread::spawn(move || {
            if let Err(error) = shell_catalog::launch(&entry) {
                log::warn!("could not open {}: {error}", entry.id);
            }
        });
    }

    /// Removes an app from the drawer, remembered across runs.
    pub fn hide(&mut self, entry: &Entry) {
        log::info!("drawer: hiding {}", entry.id);
        self.hidden.add(&entry.id);
        self.apps.retain(|app| app.id != entry.id);
        self.update_results();
        self.invalidate();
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
        self.relayout();
        self.close();
        self.reload_wallpaper();
        self.queue_all_icons();
    }

    pub fn on_timer(&mut self, id: usize, now: Instant) {
        match id {
            ANIMATION_TIMER => self.animate(now),
            CARET_TIMER => {
                self.caret_visible = !self.caret_visible;
                self.invalidate();
            }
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
            Input::Key {
                code,
                control,
                shift: _,
            } => self.key(code, control),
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
                let step = delta as f32 / 120.0 * self.layout.grid.cell_height as f32 * 0.8;
                self.scroll_to(self.scroll_target - step);
            }
            Input::Deactivated { to_own_window } => {
                if !to_own_window {
                    self.close();
                }
            }
            Input::CloseRequested => self.close(),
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
        while let Ok((key, image)) = self.wallpaper_results.try_recv() {
            if self.wallpaper_loading.as_ref() == Some(&key) {
                self.wallpaper_loading = None;
            }
            self.backdrop = Some((key, image));
            changed = true;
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
        let scroll = self.scroll.round() as i32;
        if let Some(index) = self.layout.grid.index_at(point, scroll) {
            self.launch(self.apps[self.results[index]].clone());
        } else if !self.layout.search.contains(point) {
            // Clicking empty space dismisses, as in Launchpad.
            self.close();
        }
    }

    fn query_changed(&mut self) {
        self.update_results();
        self.selected = (!self.query.is_empty() && !self.results.is_empty()).then_some(0);
        self.scroll = 0.0;
        self.scroll_target = 0.0;
        self.caret_visible = true;
        self.timers.start_timer(CARET_TIMER, CARET_INTERVAL);
        self.invalidate();
    }

    fn update_results(&mut self) {
        self.results = search::rank(&self.query, self.apps.iter().map(|app| app.name.as_str()));
        self.selected = self.selected.filter(|&index| index < self.results.len());
        self.relayout();
    }

    fn relayout(&mut self) {
        self.layout = Layout::compute(
            self.monitor.bounds.width(),
            self.monitor.bounds.height(),
            self.monitor.scale,
            self.results.len(),
        );
        let max = self.layout.grid.max_scroll() as f32;
        self.scroll = self.scroll.clamp(0.0, max);
        self.scroll_target = self.scroll_target.clamp(0.0, max);
    }

    fn set_apps(&mut self, apps: Vec<Entry>) {
        if apps == self.apps {
            return;
        }
        log::info!("drawer: {} apps", apps.len());
        let previous = self
            .selected
            .and_then(|index| self.results.get(index))
            .map(|&app| self.apps[app].id.clone());
        self.apps = apps;
        self.update_results();
        // Keep the same app selected if it is still there.
        self.selected =
            previous.and_then(|id| self.results.iter().position(|&app| self.apps[app].id == id));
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
                drawer.set_opacity(ease_out(t));
                if t >= 1.0 {
                    self.phase = Phase::Open;
                } else {
                    busy = true;
                }
            }
            Phase::Closing(start) => {
                let t = now.duration_since(start).as_secs_f32() / FADE_OUT.as_secs_f32();
                drawer.set_opacity(1.0 - ease_out(t));
                if t >= 1.0 {
                    drawer.hide();
                    self.phase = Phase::Closed;
                    self.canvas = None;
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
                self.timers.start_timer(ANIMATION_TIMER, ANIMATION_INTERVAL);
            } else {
                self.timers.stop_timer(ANIMATION_TIMER);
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

    fn reload_wallpaper(&mut self) {
        let width = self.monitor.bounds.width().max(1) as u32;
        let height = self.monitor.bounds.height().max(1) as u32;
        let path = wallpaper::path();
        let modified = path
            .as_ref()
            .and_then(|path| fs::metadata(path).ok())
            .and_then(|metadata| metadata.modified().ok());
        let key: WallpaperKey = (path, modified, width, height);
        let current = self.backdrop.as_ref().map(|(key, _)| key);
        if current == Some(&key) || self.wallpaper_loading.as_ref() == Some(&key) {
            return;
        }
        self.wallpaper_loading = Some(key.clone());
        let sender = self.wallpaper_sender.clone();
        let notifier = self.notifier;
        std::thread::spawn(move || {
            let image = key
                .0
                .as_deref()
                .and_then(|path| prepare_backdrop(path, width, height));
            if image.is_none() {
                log::info!("drawer: no wallpaper image; using a plain backdrop");
            }
            let _ = sender.send((key, image));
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
        let width = self.monitor.bounds.width().max(1) as u32;
        let height = self.monitor.bounds.height().max(1) as u32;
        let mut canvas = self
            .canvas
            .take()
            .filter(|canvas| canvas.width() == width && canvas.height() == height)
            .unwrap_or_else(|| Bitmap::new(width, height));
        let scene = Scene {
            layout: &self.layout,
            query: &self.query,
            caret: self.caret_visible && self.is_open(),
            apps: &self.apps,
            results: &self.results,
            selected: self.selected,
            scroll: self.scroll.round() as i32,
            icons: &self.icons,
            backdrop: self.backdrop.as_ref().and_then(|(_, image)| image.as_ref()),
        };
        let wanted = self.painter.paint(&mut canvas, &scene);
        drawer.present(&canvas);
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

/// The desktop picture, blurred and dimmed, at screen size. Any thread.
fn prepare_backdrop(path: &std::path::Path, width: u32, height: u32) -> Option<Bitmap> {
    let mut small = wallpaper::load(
        path,
        (width / WALLPAPER_REDUCTION).max(1),
        (height / WALLPAPER_REDUCTION).max(1),
    )?;
    small.blur(WALLPAPER_BLUR);
    small.darken(WALLPAPER_BRIGHTNESS);
    Some(small.resized(width, height))
}

/// The apps the drawer lists, in its order. Any thread.
pub fn installed_apps() -> windows::core::Result<Vec<Entry>> {
    Ok(catalog::apps(shell_catalog::load()?, &Hidden::load().ids))
}

/// Renders one frame of the drawer as it would look on the primary display,
/// synchronously, for checking the design without opening the window.
/// `selected` is a position in the results.
pub fn preview(query: &str, selected: Option<usize>) -> windows::core::Result<Bitmap> {
    let _apartment = Apartment::enter()?;
    let monitor = crate::platform::monitor::primary();
    let (width, height) = (
        monitor.bounds.width().max(1) as u32,
        monitor.bounds.height().max(1) as u32,
    );
    let apps = catalog::apps(shell_catalog::load()?, &Hidden::load().ids);
    let results = search::rank(query, apps.iter().map(|app| app.name.as_str()));
    let layout = Layout::compute(width as i32, height as i32, monitor.scale, results.len());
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
    let backdrop = wallpaper::path().and_then(|path| prepare_backdrop(&path, width, height));
    let mut canvas = Bitmap::new(width, height);
    let mut painter = Painter::default();
    let mut paint = |scroll| {
        let started = Instant::now();
        painter.paint(
            &mut canvas,
            &Scene {
                layout: &layout,
                query,
                caret: true,
                apps: &apps,
                results: &results,
                selected,
                scroll,
                icons: &icons,
                backdrop: backdrop.as_ref(),
            },
        );
        started.elapsed()
    };
    // The first frame also creates fonts and labels; a scrolled one is what
    // each animation tick costs.
    let first = paint(1);
    let steady = paint(1);
    paint(0);
    eprintln!("drawer frame: {first:?} first, {steady:?} after");
    Ok(canvas)
}

fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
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

/// Apps the user removed from the drawer, in `%APPDATA%\Andril\hidden.txt`:
/// one app id per line. Delete a line to bring an app back.
struct Hidden {
    path: Option<PathBuf>,
    ids: HashSet<String>,
}

impl Hidden {
    fn load() -> Self {
        let path = std::env::var_os("APPDATA")
            .map(|root| PathBuf::from(root).join("Andril").join("hidden.txt"));
        let ids = path
            .as_ref()
            .and_then(|path| fs::read_to_string(path).ok())
            .map(|text| parse_hidden(&text))
            .unwrap_or_default();
        Self { path, ids }
    }

    fn add(&mut self, id: &str) {
        self.ids.insert(id.to_lowercase());
        let Some(path) = &self.path else {
            return;
        };
        let mut lines: Vec<&str> = self.ids.iter().map(String::as_str).collect();
        lines.sort_unstable();
        let text = lines.join("\n") + "\n";
        let result = path
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| fs::write(path, text));
        if let Err(error) = result {
            log::error!("could not save hidden apps to {}: {error}", path.display());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_list_ignores_blanks_and_comments_and_case() {
        let ids = parse_hidden("# hidden apps\n\nChrome\n  Calc!App  \n");
        assert_eq!(ids, HashSet::from(["chrome".into(), "calc!app".into()]));
    }

    #[test]
    fn easing_starts_and_ends_at_the_limits() {
        assert_eq!(ease_out(0.0), 0.0);
        assert_eq!(ease_out(1.0), 1.0);
        assert_eq!(ease_out(2.0), 1.0);
        assert!(ease_out(0.5) > 0.5);
    }
}
