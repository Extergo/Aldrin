//! Where everything in the menu bar goes.
//!
//! As on macOS: a strip along the top of the screen with the system menu
//! and the frontmost app's name on the left, and status items with the
//! clock at the far right. Pure geometry; widths of text are measured by
//! the caller and passed in.

use crate::geometry::{Point, Rect};

/// Logical pixels (scaled by the display's DPI).
pub const HEIGHT: f32 = 24.0;
pub const FONT: f32 = 13.0;
pub const ICON_FONT: f32 = 15.0;
/// From the screen edge to the first and last item's highlight.
const EDGE: f32 = 8.0;
/// Each item's highlight extends this far either side of its content.
const PADDING: f32 = 8.0;
/// Space between highlights.
const GAP: f32 = 2.0;
/// The highlight behind an item whose menu or panel is open.
const HIGHLIGHT_INSET: f32 = 3.0;
pub const HIGHLIGHT_RADIUS: f32 = 5.0;

/// Something in the menu bar that can be clicked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Item {
    /// The system menu at the far left: settings, sleep, restart, shut
    /// down, lock, log out.
    System,
    /// The frontmost app's name, in bold.
    App,
    Tray,
    Network,
    Sound,
    Battery,
    ControlCenter,
    Clock,
}

/// What to lay out: each item and the width of its content in pixels.
pub struct Contents {
    pub left: Vec<(Item, i32)>,
    /// Left to right; the last one sits at the right edge.
    pub right: Vec<(Item, i32)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub width: i32,
    pub height: i32,
    /// Each item's clickable area, which is also its highlight's extent.
    pub items: Vec<(Item, Rect)>,
}

impl Layout {
    pub fn compute(screen_width: i32, scale: f32, contents: &Contents) -> Self {
        let px = |logical: f32| (logical * scale).round() as i32;
        let height = px(HEIGHT);
        let (edge, padding, gap) = (px(EDGE), px(PADDING), px(GAP));
        let mut items = Vec::new();

        let mut x = edge;
        for &(item, width) in &contents.left {
            let right = x + width + 2 * padding;
            items.push((item, Rect::new(x, 0, right, height)));
            x = right + gap;
        }
        // The left side ends where the right side's items begin.
        let left_end = x;

        let mut right_items = Vec::new();
        let mut x = screen_width - edge;
        for &(item, width) in contents.right.iter().rev() {
            let left = x - width - 2 * padding;
            if left < left_end {
                break;
            }
            right_items.push((item, Rect::new(left, 0, x, height)));
            x = left - gap;
        }
        right_items.reverse();
        items.extend(right_items);

        Self {
            width: screen_width,
            height,
            items,
        }
    }

    pub fn item_at(&self, point: Point) -> Option<(Item, Rect)> {
        self.items
            .iter()
            .copied()
            .find(|(_, rect)| rect.contains(point))
    }

    #[cfg(test)]
    pub fn rect(&self, item: Item) -> Option<Rect> {
        self.items
            .iter()
            .find(|(it, _)| *it == item)
            .map(|&(_, rect)| rect)
    }

    /// The rounded highlight drawn behind an open item.
    pub fn highlight(&self, rect: Rect, scale: f32) -> (f32, f32, f32, f32) {
        let inset = HIGHLIGHT_INSET * scale;
        (
            rect.left as f32,
            inset,
            rect.width() as f32,
            self.height as f32 - 2.0 * inset,
        )
    }
}

/// The order a locale writes a date in, from its long-date pattern
/// (`LOCALE_SLONGDATE`, such as `dddd, MMMM d, yyyy` or `dddd d MMMM yyyy`).
/// Returns the clock's date pattern: weekday, then day and month in that
/// locale's order, as macOS shows it.
pub fn clock_date_pattern(long_date: &str) -> &'static str {
    let mut day = None;
    let mut month = None;
    let mut quoted = false;
    let chars: Vec<char> = long_date.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\'' {
            quoted = !quoted;
            i += 1;
            continue;
        }
        let run = chars[i..].iter().take_while(|&&next| next == c).count();
        if !quoted {
            match c {
                // One or two d's are the day; three or four are the weekday.
                'd' if run <= 2 && day.is_none() => day = Some(i),
                'M' if month.is_none() => month = Some(i),
                _ => {}
            }
        }
        i += run;
    }
    match (month, day) {
        (Some(month), Some(day)) if month < day => "ddd MMM d",
        _ => "ddd d MMM",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contents() -> Contents {
        Contents {
            left: vec![(Item::System, 16), (Item::App, 60)],
            right: vec![
                (Item::Network, 16),
                (Item::Sound, 16),
                (Item::ControlCenter, 16),
                (Item::Clock, 100),
            ],
        }
    }

    #[test]
    fn left_items_run_from_the_left_and_right_items_end_at_the_right() {
        let layout = Layout::compute(1000, 1.0, &contents());
        assert_eq!(layout.height, 24);
        assert_eq!(layout.rect(Item::System), Some(Rect::new(8, 0, 40, 24)));
        assert_eq!(layout.rect(Item::App), Some(Rect::new(42, 0, 118, 24)));
        assert_eq!(layout.rect(Item::Clock), Some(Rect::new(876, 0, 992, 24)));
        let cc = layout.rect(Item::ControlCenter).unwrap();
        assert_eq!(cc.right, 874);
        let order: Vec<Item> = layout.items.iter().map(|(item, _)| *item).collect();
        assert_eq!(
            order,
            [
                Item::System,
                Item::App,
                Item::Network,
                Item::Sound,
                Item::ControlCenter,
                Item::Clock
            ]
        );
    }

    #[test]
    fn scale_multiplies_everything() {
        let layout = Layout::compute(2000, 2.0, &contents());
        assert_eq!(layout.height, 48);
        assert_eq!(layout.rect(Item::System), Some(Rect::new(16, 0, 64, 48)));
    }

    #[test]
    fn right_items_that_would_overlap_the_left_are_dropped_from_the_left_end() {
        let layout = Layout::compute(300, 1.0, &contents());
        assert!(layout.rect(Item::Clock).is_some());
        assert!(layout.rect(Item::Network).is_none());
        let app = layout.rect(Item::App).unwrap();
        assert!(layout.items.iter().all(|(item, rect)| {
            matches!(item, Item::System | Item::App) || rect.left >= app.right
        }));
    }

    #[test]
    fn hit_testing_finds_items_and_gaps() {
        let layout = Layout::compute(1000, 1.0, &contents());
        assert_eq!(
            layout.item_at(Point::new(10, 5)).map(|(i, _)| i),
            Some(Item::System)
        );
        assert_eq!(layout.item_at(Point::new(41, 5)), None);
        assert_eq!(layout.item_at(Point::new(500, 5)), None);
        assert_eq!(
            layout.item_at(Point::new(990, 20)).map(|(i, _)| i),
            Some(Item::Clock)
        );
    }

    #[test]
    fn date_order_follows_the_locale() {
        assert_eq!(clock_date_pattern("dddd, MMMM d, yyyy"), "ddd MMM d");
        assert_eq!(clock_date_pattern("dddd d MMMM yyyy"), "ddd d MMM");
        assert_eq!(clock_date_pattern("dddd, d. MMMM yyyy"), "ddd d MMM");
        // Quoted text is not a pattern letter.
        assert_eq!(clock_date_pattern("'Month' dddd d MMMM"), "ddd d MMM");
        assert_eq!(clock_date_pattern("yyyy'年'M'月'd'日'"), "ddd MMM d");
        assert_eq!(clock_date_pattern(""), "ddd d MMM");
    }
}
