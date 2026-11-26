//! The panel that drops down from a status item: its window, frosted
//! glass, painting, and turning clicks and drags into [`Effect`]s. What it
//! contains comes from [`Sheet`].

use super::calendar::Today;
use super::sheet::{self, Action, Kind, Look, Sheet};
use super::status::{Command, Status};
use crate::geometry::{Point, Rect, Size};
use crate::platform::panel::{Input, PanelWindow};
use crate::platform::text::Font;
use crate::render::{Bitmap, Color};

const TEXT: Color = Color::rgba(255, 255, 255, 240);
const DIM: Color = Color::rgba(255, 255, 255, 140);
const TILE: Color = Color::rgba(255, 255, 255, 22);
const HOVER: Color = Color::rgba(255, 255, 255, 34);
const BLUE: Color = Color::rgba(10, 132, 255, 255);
const CIRCLE_OFF: Color = Color::rgba(255, 255, 255, 46);
const CIRCLE_DISABLED: Color = Color::rgba(255, 255, 255, 18);
const SEPARATOR: Color = Color::rgba(255, 255, 255, 30);
const RED: Color = Color::rgba(255, 69, 58, 255);
const TRACK: Color = Color::rgba(255, 255, 255, 38);
const FILL: Color = Color::rgba(255, 255, 255, 235);
const ON_FILL: Color = Color::rgba(0, 0, 0, 150);
const FILL_DISABLED: Color = Color::rgba(255, 255, 255, 70);
const ON_FILL_DISABLED: Color = Color::rgba(0, 0, 0, 90);
const SWITCH_OFF: Color = Color::rgba(255, 255, 255, 50);

const ESCAPE: u16 = 0x1B;
/// Between the menu bar and the panel, and the panel and the screen edge.
const GAP: f32 = 6.0;
/// Room around the panel for its shadow.
const MARGIN: f32 = 24.0;

/// What the owner should do after a click.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Command(Command),
    /// Open a link such as `ms-settings:sound`.
    Open(&'static str),
    Notifications,
    /// The panel closed; the menu bar should stop highlighting its item.
    Closed,
}

struct Fonts {
    text: Font,
    bold: Font,
    small: Font,
    small_bold: Font,
    icons: Font,
    small_icons: Font,
}

impl Fonts {
    fn new(scale: f32) -> Option<Self> {
        let px = |logical: f32| (logical * scale).round() as i32;
        Some(Self {
            text: Font::regular(px(13.0))?,
            bold: Font::new(px(13.0), 700)?,
            small: Font::regular(px(11.0))?,
            small_bold: Font::new(px(11.0), 700)?,
            icons: Font::icons(px(15.0))?,
            small_icons: Font::icons(px(12.0))?,
        })
    }
}

pub struct Panel {
    window: Option<PanelWindow>,
    kind: Option<Kind>,
    scale: f32,
    fonts: Option<Fonts>,
    status: Status,
    today: Option<Today>,
    sheet: Sheet,
    /// Where the panel goes: its left edge and top, on screen.
    place: Point,
    screen: Rect,
    /// The screen under where the panel can grow, copied as it opened.
    behind: Option<Bitmap>,
    chrome: Option<Bitmap>,
    hover: Option<usize>,
    pressed: Option<usize>,
    /// A slider being dragged, and the value it shows until Windows
    /// confirms it.
    held: Option<(Action, f32)>,
    dragging: bool,
}

impl Panel {
    pub fn new() -> Self {
        Self {
            window: PanelWindow::create()
                .inspect_err(|error| log::error!("no menu bar panels: {error}"))
                .ok(),
            ..Self::empty()
        }
    }

    fn empty() -> Self {
        Self {
            window: None,
            kind: None,
            scale: 0.0,
            fonts: None,
            status: Status::default(),
            today: None,
            sheet: Sheet::default(),
            place: Point::default(),
            screen: Rect::default(),
            behind: None,
            chrome: None,
            hover: None,
            pressed: None,
            held: None,
            dragging: false,
        }
    }

    pub fn kind(&self) -> Option<Kind> {
        self.kind
    }

    /// Opens `kind` hanging below `item` (the status item's rectangle on
    /// screen), or switches to it if a panel is already open.
    pub fn open(
        &mut self,
        kind: Kind,
        item: Rect,
        screen: Rect,
        scale: f32,
        status: &Status,
        today: Today,
    ) {
        if self.window.is_none() {
            return;
        }
        if self.scale != scale || self.fonts.is_none() {
            self.fonts = Fonts::new(scale);
            self.scale = scale;
        }
        self.kind = Some(kind);
        self.status = status.clone();
        self.today = Some(today);
        self.screen = screen;
        self.hover = None;
        self.pressed = None;
        self.held = None;
        self.dragging = false;
        self.rebuild_sheet();

        let gap = (GAP * scale).round() as i32;
        let left = item
            .left
            .min(screen.right - gap - self.sheet.width)
            .max(screen.left + gap);
        self.place = Point::new(left, item.bottom + gap);
        // Copy what is behind before showing, so the glass is not a copy of
        // the panel itself.
        if let Some(window) = &self.window {
            window.hide();
        }
        let column = Rect::new(left, self.place.y, left + self.sheet.width, screen.bottom);
        self.behind = crate::platform::drawer::capture(column);
        self.chrome = None;
        self.paint();
        if let Some(window) = &self.window {
            window.show();
        }
        log::info!("panel: {kind:?}");
    }

    pub fn close(&mut self) -> bool {
        if self.kind.take().is_none() {
            return false;
        }
        if let Some(window) = &self.window {
            window.hide();
        }
        self.behind = None;
        self.chrome = None;
        self.held = None;
        self.dragging = false;
        true
    }

    /// New readings: redraws if open.
    pub fn update(&mut self, status: &Status) {
        self.status = status.clone();
        if self.kind.is_some() {
            if !self.dragging {
                self.held = None;
            }
            self.rebuild_sheet();
            self.paint();
        }
    }

    pub fn on_input(&mut self, input: Input) -> Vec<Effect> {
        if self.kind.is_none() {
            return Vec::new();
        }
        let margin = self.margin();
        let local = |p: Point| Point::new(p.x - margin, p.y - margin);
        match input {
            Input::Press(point) => {
                let point = local(point);
                let hit = self.sheet.hit(point);
                self.pressed = hit;
                if let Some(index) = hit
                    && let Some(
                        action @ (Action::Volume | Action::Brightness | Action::HdrBrightness),
                    ) = self.sheet.widgets[index].action
                {
                    self.dragging = true;
                    return self.slide(index, action, point.x);
                }
                Vec::new()
            }
            Input::Move(point) => {
                let point = local(point);
                if self.dragging
                    && let Some(index) = self.pressed
                    && let Some(action) = self.sheet.widgets[index].action
                {
                    return self.slide(index, action, point.x);
                }
                let hover = self.sheet.hit(point);
                if hover != self.hover {
                    self.hover = hover;
                    self.paint();
                }
                Vec::new()
            }
            Input::Release(point) => {
                let point = local(point);
                if self.dragging {
                    self.dragging = false;
                    self.pressed = None;
                    return Vec::new();
                }
                let pressed = self.pressed.take();
                match pressed.filter(|&index| self.sheet.hit(point) == Some(index)) {
                    Some(index) => match self.sheet.widgets[index].action {
                        Some(action) => self.activate(action),
                        None => Vec::new(),
                    },
                    None => Vec::new(),
                }
            }
            Input::Leave => {
                if self.hover.take().is_some() {
                    self.paint();
                }
                Vec::new()
            }
            Input::Key(ESCAPE) => self.closed(),
            Input::Key(_) => Vec::new(),
            Input::Deactivated { to_own_window } if !to_own_window => self.closed(),
            Input::Deactivated { .. } => Vec::new(),
        }
    }

    fn closed(&mut self) -> Vec<Effect> {
        if self.close() {
            vec![Effect::Closed]
        } else {
            Vec::new()
        }
    }

    fn slide(&mut self, index: usize, action: Action, x: i32) -> Vec<Effect> {
        let value = self.sheet.slider_value(index, x);
        self.held = Some((action, value));
        self.rebuild_sheet();
        self.paint();
        let mut effects = Vec::new();
        match action {
            Action::Volume => {
                if self.status.sound.is_some_and(|sound| sound.muted) && value > 0.0 {
                    effects.push(Effect::Command(Command::SetMuted(false)));
                }
                effects.push(Effect::Command(Command::SetVolume(value)));
            }
            Action::HdrBrightness => {
                effects.push(Effect::Command(Command::SetHdrBrightness(value)));
            }
            _ => effects.push(Effect::Command(Command::SetBrightness(value))),
        }
        effects
    }

    fn activate(&mut self, action: Action) -> Vec<Effect> {
        log::info!("panel action: {action:?}");
        match action {
            Action::ToggleWifi => {
                let on = self.status.wifi.as_ref().is_some_and(|wifi| wifi.on);
                vec![
                    Effect::Command(Command::SetWifi(!on)),
                    Effect::Command(Command::Scan),
                ]
            }
            Action::ToggleBluetooth => {
                let on = self.status.bluetooth == Some(true);
                vec![Effect::Command(Command::SetBluetooth(!on))]
            }
            Action::Show(kind) => {
                self.switch(kind);
                if kind == Kind::Network && self.status.wifi.is_some() {
                    // Fresh networks for the list.
                    vec![Effect::Command(Command::Scan)]
                } else {
                    Vec::new()
                }
            }
            Action::Join(index) => {
                let profile = self
                    .status
                    .wifi
                    .as_ref()
                    .and_then(|wifi| wifi.networks.get(index))
                    .and_then(|network| network.profile.clone());
                let mut effects = self.closed();
                if let Some(profile) = profile {
                    effects.insert(0, Effect::Command(Command::Join(profile)));
                }
                effects
            }
            Action::JoinNew => self.then_close(Effect::Open("ms-availablenetworks:")),
            Action::Settings(page) => self.then_close(Effect::Open(page)),
            Action::Notifications => self.then_close(Effect::Notifications),
            Action::Volume | Action::Brightness | Action::HdrBrightness => Vec::new(),
        }
    }

    fn then_close(&mut self, effect: Effect) -> Vec<Effect> {
        let mut effects = vec![effect];
        effects.extend(self.closed());
        effects
    }

    /// Replaces the contents in place, keeping the left edge.
    fn switch(&mut self, kind: Kind) {
        let Some(today) = self.today.clone() else {
            return;
        };
        let item = Rect::new(
            self.place.x,
            0,
            self.place.x,
            self.place.y - (GAP * self.scale).round() as i32,
        );
        let (screen, scale, status) = (self.screen, self.scale, self.status.clone());
        self.open(kind, item, screen, scale, &status, today);
    }

    fn margin(&self) -> i32 {
        (MARGIN * self.scale).round() as i32
    }

    fn rebuild_sheet(&mut self) {
        let (Some(kind), Some(today)) = (self.kind, &self.today) else {
            return;
        };
        let mut status = self.status.clone();
        match self.held {
            Some((Action::Volume, value)) => {
                if let Some(sound) = &mut status.sound {
                    sound.level = value;
                    sound.muted = false;
                }
            }
            Some((Action::Brightness, value)) => status.brightness = Some(value),
            Some((Action::HdrBrightness, value)) if status.hdr_brightness.is_some() => {
                status.hdr_brightness = Some(value);
            }
            _ => {}
        }
        let sheet = Sheet::build(kind, &status, today, self.scale);
        if (sheet.width, sheet.height) != (self.sheet.width, self.sheet.height) {
            self.chrome = None;
        }
        self.sheet = sheet;
    }

    fn paint(&mut self) {
        let Some(canvas) = self.frame() else {
            return;
        };
        let margin = self.margin();
        if let Some(window) = &self.window {
            window.present(
                &canvas,
                Point::new(self.place.x - margin, self.place.y - margin),
            );
        }
    }

    /// The panel as it should look now, shadow margin included.
    fn frame(&mut self) -> Option<Bitmap> {
        let fonts = self.fonts.as_ref()?;
        let margin = self.margin();
        let (width, height) = (self.sheet.width, self.sheet.height);
        let window_size = Size {
            width: width + 2 * margin,
            height: height + 2 * margin,
        };
        let panel = Rect::new(margin, margin, margin + width, margin + height);
        let radius = sheet::PANEL_RADIUS * self.scale;
        let chrome = self.chrome.get_or_insert_with(|| {
            let behind = self
                .behind
                .as_ref()
                .filter(|behind| behind.height() >= height as u32)
                .map(|behind| behind.cropped(0, 0, width as u32, height as u32));
            crate::glass::glass(window_size, panel, radius, self.scale, behind.as_ref())
        });
        let mut canvas = chrome.clone();
        let painter = Painter {
            fonts,
            scale: self.scale,
            offset: Point::new(margin, margin),
            clip: Rect::new(0, 0, window_size.width, window_size.height),
        };
        for (index, widget) in self.sheet.widgets.iter().enumerate() {
            let hovered = self.hover == Some(index);
            painter.widget(&mut canvas, widget.rect, &widget.look, hovered);
        }
        Some(canvas)
    }

    /// A panel drawn without a window, over what is on screen at its top
    /// right, for `andril preview-panel`.
    pub fn preview(
        kind: Kind,
        status: &Status,
        today: Today,
        screen: Rect,
        scale: f32,
    ) -> Option<Bitmap> {
        let mut panel = Self {
            window: None,
            kind: Some(kind),
            scale,
            fonts: Fonts::new(scale),
            status: status.clone(),
            today: Some(today),
            ..Self::empty()
        };
        panel.rebuild_sheet();
        let gap = (GAP * scale).round() as i32;
        let left = screen.right - gap - panel.sheet.width;
        let top = screen.top + (super::layout::HEIGHT * scale).round() as i32 + gap;
        panel.behind = crate::platform::drawer::capture(Rect::new(
            left,
            top,
            left + panel.sheet.width,
            screen.bottom,
        ));
        panel.frame()
    }
}

struct Painter<'a> {
    fonts: &'a Fonts,
    scale: f32,
    offset: Point,
    clip: Rect,
}

impl Painter<'_> {
    fn px(&self, logical: f32) -> f32 {
        logical * self.scale
    }

    fn at(&self, rect: Rect) -> Rect {
        Rect::new(
            rect.left + self.offset.x,
            rect.top + self.offset.y,
            rect.right + self.offset.x,
            rect.bottom + self.offset.y,
        )
    }

    /// Text starting at `x`, centred vertically on `middle`.
    fn text(
        &self,
        canvas: &mut Bitmap,
        font: &Font,
        text: &str,
        at: Point,
        max: i32,
        color: Color,
    ) {
        let (x, middle) = (at.x, at.y);
        if text.is_empty() || max <= 0 {
            return;
        }
        let mask = font.render(text, max);
        canvas.draw_mask(&mask, x, middle - font.line_height() / 2, color, self.clip);
    }

    /// Text ending at `right`, returning where it starts.
    fn text_right(
        &self,
        canvas: &mut Bitmap,
        font: &Font,
        text: &str,
        right: i32,
        middle: i32,
        color: Color,
    ) -> i32 {
        let width = font.measure(text);
        self.text(
            canvas,
            font,
            text,
            Point::new(right - width, middle),
            width,
            color,
        );
        right - width
    }

    fn centred(&self, canvas: &mut Bitmap, font: &Font, text: &str, rect: Rect, color: Color) {
        let width = font.measure(text).min(rect.width());
        let x = rect.left + (rect.width() - width) / 2;
        self.text(
            canvas,
            font,
            text,
            Point::new(x, (rect.top + rect.bottom) / 2),
            width,
            color,
        );
    }

    fn circle(
        &self,
        canvas: &mut Bitmap,
        rect: Rect,
        glyph: char,
        fill: Color,
        font: &Font,
        color: Color,
    ) {
        let radius = rect.width().min(rect.height()) as f32 / 2.0;
        let (cx, cy) = (
            (rect.left + rect.right) as f32 / 2.0,
            (rect.top + rect.bottom) as f32 / 2.0,
        );
        canvas.fill_circle(cx, cy, radius, fill);
        self.centred(canvas, font, &glyph.to_string(), rect, color);
    }

    fn widget(&self, canvas: &mut Bitmap, rect: Rect, look: &Look, hovered: bool) {
        let fonts = self.fonts;
        let rect = self.at(rect);
        let middle = (rect.top + rect.bottom) / 2;
        let (left, top) = (rect.left as f32, rect.top as f32);
        let (w, h) = (rect.width() as f32, rect.height() as f32);
        match look {
            Look::Tile => {
                canvas.fill_rounded_rect(left, top, w, h, self.px(sheet::TILE_RADIUS), TILE);
            }
            Look::Title(text) => self.text(
                canvas,
                &fonts.bold,
                text,
                Point::new(rect.left, middle),
                rect.width(),
                TEXT,
            ),
            Look::Value(text) => {
                self.text_right(canvas, &fonts.text, text, rect.right, middle, DIM);
            }
            Look::Header(text) => {
                let y = rect.bottom - fonts.small_bold.line_height() / 2 - self.px(4.0) as i32;
                self.text(
                    canvas,
                    &fonts.small_bold,
                    text,
                    Point::new(rect.left, y),
                    rect.width(),
                    DIM,
                );
            }
            Look::Text(text) => self.text(
                canvas,
                &fonts.text,
                text,
                Point::new(rect.left, middle),
                rect.width(),
                DIM,
            ),
            Look::Switch(on) => {
                let (track_w, track_h) = (self.px(34.0), self.px(20.0));
                let x = rect.right as f32 - track_w;
                let y = middle as f32 - track_h / 2.0;
                canvas.fill_rounded_rect(
                    x,
                    y,
                    track_w,
                    track_h,
                    track_h / 2.0,
                    if *on { BLUE } else { SWITCH_OFF },
                );
                let knob = track_h / 2.0 - self.px(2.0);
                let knob_x = if *on {
                    x + track_w - track_h / 2.0
                } else {
                    x + track_h / 2.0
                };
                canvas.fill_circle(knob_x, middle as f32, knob, FILL);
            }
            Look::Circle { glyph, on, enabled } => {
                let fill = match (on, enabled) {
                    (_, false) => CIRCLE_DISABLED,
                    (true, true) => BLUE,
                    (false, true) => CIRCLE_OFF,
                };
                let color = if *enabled { TEXT } else { DIM };
                self.circle(canvas, rect, *glyph, fill, &fonts.icons, color);
            }
            Look::Named { title, detail } => {
                let line = fonts.bold.line_height();
                self.text(
                    canvas,
                    &fonts.bold,
                    title,
                    Point::new(rect.left, middle - line / 2 + 1),
                    rect.width(),
                    TEXT,
                );
                self.text(
                    canvas,
                    &fonts.small,
                    detail,
                    Point::new(rect.left, middle + line / 2),
                    rect.width(),
                    DIM,
                );
            }
            Look::Slider {
                value,
                glyph,
                enabled,
            } => {
                let (fill, on_fill) = if *enabled {
                    (FILL, ON_FILL)
                } else {
                    (FILL_DISABLED, ON_FILL_DISABLED)
                };
                let radius = h / 2.0;
                canvas.fill_rounded_rect(left, top, w, h, radius, TRACK);
                let filled = (w * value.clamp(0.0, 1.0)).max(h);
                canvas.fill_rounded_rect(left, top, filled, h, radius, fill);
                let icon = Rect::new(rect.left, rect.top, rect.left + rect.height(), rect.bottom);
                self.centred(
                    canvas,
                    &fonts.small_icons,
                    &glyph.to_string(),
                    icon,
                    on_fill,
                );
            }
            Look::Row {
                circle,
                text,
                detail,
                trailing,
            } => {
                if hovered {
                    canvas.fill_rounded_rect(left, top, w, h, self.px(sheet::ROW_RADIUS), HOVER);
                }
                let pad = self.px(10.0) as i32;
                let mut x = rect.left + pad;
                if let Some((glyph, on)) = circle {
                    let size = self.px(24.0) as i32;
                    let circle_rect =
                        Rect::new(x, middle - size / 2, x + size, middle - size / 2 + size);
                    let fill = if *on { BLUE } else { CIRCLE_OFF };
                    self.circle(canvas, circle_rect, *glyph, fill, &fonts.small_icons, TEXT);
                    x += size + self.px(8.0) as i32;
                }
                let mut right = rect.right - pad;
                if let Some(glyph) = trailing {
                    right = self.text_right(
                        canvas,
                        &fonts.small_icons,
                        &glyph.to_string(),
                        right,
                        middle,
                        DIM,
                    ) - self.px(6.0) as i32;
                }
                if let Some(detail) = detail {
                    right = self.text_right(canvas, &fonts.text, detail, right, middle, DIM)
                        - self.px(6.0) as i32;
                }
                self.text(
                    canvas,
                    &fonts.text,
                    text,
                    Point::new(x, middle),
                    right - x,
                    TEXT,
                );
            }
            Look::Separator => {
                let thickness = self.scale.max(1.0).round();
                canvas.fill_rounded_rect(left, middle as f32, w, thickness, 0.0, SEPARATOR);
            }
            Look::Month(text) => self.text(
                canvas,
                &fonts.small_bold,
                text,
                Point::new(rect.left, middle),
                rect.width(),
                RED,
            ),
            Look::Weekday(text) => self.centred(canvas, &fonts.small, text, rect, DIM),
            Look::Day { number, today } => {
                let label = number.to_string();
                if *today {
                    let radius = w.min(h) * 0.38;
                    canvas.fill_circle(left + w / 2.0, top + h / 2.0, radius, RED);
                    self.centred(canvas, &fonts.bold, &label, rect, TEXT);
                } else {
                    self.centred(canvas, &fonts.text, &label, rect, TEXT);
                }
            }
        }
    }
}
