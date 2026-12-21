//! The window picker that opens above an app with several windows when the
//! pointer rests on its icon: when it opens and closes, and where its cards
//! go. Pure, like [`super::autohide`]; `platform::peek` draws it.
//!
//! An Andril addition: the macOS Dock has no hover previews.

use std::time::{Duration, Instant};

use crate::geometry::Rect;

/// How long the pointer must rest on an icon before the picker opens.
const OPEN_DELAY: Duration = Duration::from_millis(450);
/// How long the pointer may be away from both the icon and the picker
/// before it closes; long enough to cross the gap between them.
const CLOSE_DELAY: Duration = Duration::from_millis(350);

/// What the owner should do after feeding the picker an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    None,
    /// Show the picker for this dock item (replacing any other).
    Open(usize),
    Close,
}

#[derive(Default)]
pub struct HoverPeek {
    /// The icon being rested on, and since when, while closed.
    resting: Option<(usize, Instant)>,
    /// The item the picker is open for.
    open: Option<usize>,
    /// When the pointer left both the icon and the picker, while open.
    away_since: Option<Instant>,
}

impl HoverPeek {
    /// One pointer sample. `over_item` is the dock item under the pointer,
    /// only if it is an app with several windows; `over_panel` is whether
    /// the pointer is on the open picker.
    pub fn on_pointer(
        &mut self,
        now: Instant,
        over_item: Option<usize>,
        over_panel: bool,
    ) -> Action {
        match self.open {
            Some(open) => {
                if over_panel || over_item == Some(open) {
                    self.away_since = None;
                    Action::None
                } else if let Some(other) = over_item {
                    // Sliding along the dock while it is open: follow at once.
                    self.open = Some(other);
                    self.away_since = None;
                    Action::Open(other)
                } else {
                    self.away_since.get_or_insert(now);
                    Action::None
                }
            }
            None => {
                self.resting = match (over_item, self.resting) {
                    (Some(item), Some((resting, since))) if item == resting => Some((item, since)),
                    (Some(item), _) => Some((item, now)),
                    (None, _) => None,
                };
                Action::None
            }
        }
    }

    /// Time passing. Call regularly while [`is_active`](Self::is_active).
    pub fn on_tick(&mut self, now: Instant) -> Action {
        if self.open.is_some() {
            if self
                .away_since
                .is_some_and(|since| now.duration_since(since) >= CLOSE_DELAY)
            {
                self.close();
                return Action::Close;
            }
        } else if let Some((item, since)) = self.resting
            && now.duration_since(since) >= OPEN_DELAY
        {
            return self.open_now(item);
        }
        Action::None
    }

    pub fn open_now(&mut self, item: usize) -> Action {
        self.close();
        self.open = Some(item);
        Action::Open(item)
    }

    /// Forgets everything, for when the picker is closed by other means (a
    /// click, a menu, a shortcut).
    pub fn close(&mut self) {
        *self = Self::default();
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Waiting for something to happen, so clock ticks are needed.
    pub fn is_active(&self) -> bool {
        self.resting.is_some() || self.open.is_some()
    }
}

/// Where the picker and its cards go.
#[derive(Clone, Debug, PartialEq)]
pub struct PanelLayout {
    /// On screen.
    pub panel: Rect,
    /// Relative to the panel: each card, and inside it the area for the
    /// window's thumbnail. The title goes below the thumbnail.
    pub cards: Vec<(Rect, Rect)>,
}

/// Lays out `count` window cards in a row above `icon` (on screen), bottom
/// edge just above `dock_top`, kept on `screen`. Shows at most as many cards
/// as fit; the caller passes the windows most recent first.
pub fn layout(count: usize, icon: Rect, dock_top: i32, screen: Rect, scale: f32) -> PanelLayout {
    let px = |v: f32| (v * scale).round() as i32;
    let (thumb_w, thumb_h) = (px(200.0), px(125.0));
    let (inset, title_h, gap, padding, margin) = (px(6.0), px(26.0), px(6.0), px(8.0), px(8.0));
    let card_w = thumb_w + 2 * inset;
    let card_h = thumb_h + inset + title_h;
    let room = (screen.width() - 2 * margin - 2 * padding + gap) / (card_w + gap);
    let shown = count.min(room.max(1) as usize).min(6);

    let width = 2 * padding + shown as i32 * card_w + (shown as i32 - 1).max(0) * gap;
    let height = 2 * padding + card_h;
    let centre = (icon.left + icon.right) / 2;
    let left = (centre - width / 2)
        .max(screen.left + margin)
        .min(screen.right - margin - width);
    let bottom = dock_top - margin;
    let panel = Rect::new(left, bottom - height, left + width, bottom);

    let cards = (0..shown as i32)
        .map(|i| {
            let x = padding + i * (card_w + gap);
            let card = Rect::new(x, padding, x + card_w, padding + card_h);
            let thumb = Rect::new(
                x + inset,
                padding + inset,
                x + inset + thumb_w,
                padding + inset + thumb_h,
            );
            (card, thumb)
        })
        .collect();
    PanelLayout { panel, cards }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn clicking_opens_immediately_and_cancels_pending_hover() {
        let mut p = HoverPeek::default();
        let t = Instant::now();
        p.on_pointer(t, Some(1), false);
        assert_eq!(p.open_now(2), Action::Open(2));
        assert!(p.is_open());
        assert_eq!(p.on_tick(t + ms(500)), Action::None);
    }

    #[test]
    fn resting_on_an_icon_opens_the_picker_after_a_moment() {
        let mut p = HoverPeek::default();
        let t = Instant::now();
        assert_eq!(p.on_pointer(t, Some(3), false), Action::None);
        assert_eq!(p.on_tick(t + ms(200)), Action::None);
        assert_eq!(p.on_pointer(t + ms(300), Some(3), false), Action::None);
        assert_eq!(p.on_tick(t + ms(460)), Action::Open(3));
        assert!(p.is_open());
    }

    #[test]
    fn passing_over_an_icon_opens_nothing() {
        let mut p = HoverPeek::default();
        let t = Instant::now();
        p.on_pointer(t, Some(3), false);
        p.on_pointer(t + ms(100), Some(4), false);
        p.on_pointer(t + ms(200), None, false);
        assert_eq!(p.on_tick(t + ms(1000)), Action::None);
        assert!(!p.is_active());
    }

    #[test]
    fn the_picker_stays_while_the_pointer_crosses_to_it() {
        let mut p = HoverPeek::default();
        let t = Instant::now();
        p.on_pointer(t, Some(3), false);
        p.on_tick(t + ms(500));
        // In the gap between icon and picker, briefly.
        p.on_pointer(t + ms(510), None, false);
        assert_eq!(p.on_tick(t + ms(600)), Action::None);
        p.on_pointer(t + ms(620), None, true);
        assert_eq!(p.on_tick(t + ms(2000)), Action::None);
        assert!(p.is_open());
    }

    #[test]
    fn leaving_both_closes_it() {
        let mut p = HoverPeek::default();
        let t = Instant::now();
        p.on_pointer(t, Some(3), false);
        p.on_tick(t + ms(500));
        p.on_pointer(t + ms(510), None, false);
        assert_eq!(p.on_tick(t + ms(870)), Action::Close);
        assert!(!p.is_active());
    }

    #[test]
    fn sliding_to_another_stacked_app_switches_at_once() {
        let mut p = HoverPeek::default();
        let t = Instant::now();
        p.on_pointer(t, Some(3), false);
        p.on_tick(t + ms(500));
        assert_eq!(p.on_pointer(t + ms(520), Some(5), false), Action::Open(5));
    }

    #[test]
    fn the_panel_sits_above_the_icon_and_on_screen() {
        let screen = Rect::new(0, 0, 1920, 1080);
        let icon = Rect::new(900, 1000, 960, 1060);
        let l = layout(3, icon, 990, screen, 1.0);
        assert_eq!(l.cards.len(), 3);
        assert!(l.panel.bottom < 990);
        assert_eq!((l.panel.left + l.panel.right) / 2, 930);
        // Near the left edge it is pushed back on screen.
        let l = layout(3, Rect::new(0, 1000, 60, 1060), 990, screen, 1.0);
        assert!(l.panel.left >= 0);
        // Thumbnails sit inside their cards.
        let (card, thumb) = l.cards[0];
        assert!(card.contains(crate::geometry::Point::new(thumb.left, thumb.top)));
    }

    #[test]
    fn only_as_many_cards_as_fit_are_shown() {
        let narrow = Rect::new(0, 0, 800, 600);
        let l = layout(10, Rect::new(380, 520, 420, 560), 510, narrow, 1.0);
        assert!(l.cards.len() < 10);
        assert!(l.panel.width() <= 800);
        assert!(
            layout(
                10,
                Rect::new(0, 0, 10, 10),
                500,
                Rect::new(0, 0, 5000, 1000),
                1.0
            )
            .cards
            .len()
                <= 6
        );
    }
}
