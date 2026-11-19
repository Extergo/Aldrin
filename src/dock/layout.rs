//! Where the dock and its contents go. Pure arithmetic over pixel rectangles.

use crate::geometry::{Point, Rect, Size};

/// Dock dimensions in physical pixels for one display scale.
#[derive(Clone, Copy, Debug)]
pub struct Metrics {
    pub icon: i32,
    /// Space between neighbouring slots.
    pub gap: i32,
    /// Space between the slots and the dock's own edge.
    pub padding: i32,
    /// Space between the dock and the screen edge.
    pub margin: i32,
    pub corner_radius: f32,
    pub indicator_radius: f32,
}

impl Metrics {
    /// `scale` is the display scale factor: 1.0 at 96 DPI.
    pub fn for_scale(scale: f32) -> Self {
        let px = |dip: f32| (dip * scale).round() as i32;
        Self {
            icon: px(48.0),
            gap: px(8.0),
            padding: px(10.0),
            margin: px(8.0),
            corner_radius: 20.0 * scale,
            indicator_radius: 2.0 * scale,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub size: Size,
    /// Top-left of the dock when fully shown, in screen coordinates.
    pub shown: Point,
    /// Top-left when fully hidden: just below the screen.
    pub hidden: Point,
    /// One rectangle per slot, relative to the dock's top-left.
    pub slots: Vec<Rect>,
    gap: i32,
}

impl Layout {
    /// Lays the slots out left to right in a dock centred on the bottom of
    /// `screen`.
    pub fn compute(count: usize, m: &Metrics, screen: Rect) -> Self {
        let rects: Vec<Rect> = (0..count)
            .map(|index| {
                let left = m.padding + index as i32 * (m.icon + m.gap);
                Rect::new(left, m.padding, left + m.icon, m.padding + m.icon)
            })
            .collect();

        let content_right = rects.last().map_or(m.padding, |last| last.right);
        let width = content_right + m.padding;
        let height = 2 * m.padding + m.icon;
        let x = screen.left + (screen.width() - width) / 2;

        Self {
            size: Size { width, height },
            shown: Point::new(x, screen.bottom - m.margin - height),
            hidden: Point::new(x, screen.bottom),
            slots: rects,
            gap: m.gap,
        }
    }

    /// The dock's top-left for a visibility between 0 (hidden) and 1 (shown).
    pub fn origin_at(&self, visibility: f32) -> Point {
        let travel = (self.shown.y - self.hidden.y) as f32;
        Point::new(
            self.shown.x,
            self.hidden.y + (travel * visibility).round() as i32,
        )
    }

    /// The screen area that keeps the dock up while the pointer is in it: the
    /// dock itself plus the strip between it and the screen edge.
    pub fn hold_zone(&self) -> Rect {
        Rect::new(
            self.shown.x,
            self.shown.y,
            self.shown.x + self.size.width,
            self.hidden.y,
        )
    }

    /// Which slot a dock-relative point falls on. Each slot owns the full
    /// height of the dock and half of the gap on either side, so there are no
    /// dead spots between neighbours.
    pub fn slot_at(&self, p: Point) -> Option<usize> {
        if p.y < 0 || p.y >= self.size.height {
            return None;
        }
        let half_gap = self.gap / 2;
        self.slots
            .iter()
            .position(|s| p.x >= s.left - half_gap && p.x < s.right + self.gap - half_gap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect::new(0, 0, 1920, 1080);

    fn layout(count: usize) -> Layout {
        Layout::compute(count, &Metrics::for_scale(1.0), SCREEN)
    }

    #[test]
    fn metrics_scale_with_dpi() {
        assert_eq!(Metrics::for_scale(1.0).icon, 48);
        assert_eq!(Metrics::for_scale(1.5).icon, 72);
    }

    #[test]
    fn dock_is_centred_above_the_bottom_margin() {
        let l = layout(3);
        assert_eq!(
            l.size,
            Size {
                width: 20 + 3 * 48 + 2 * 8,
                height: 68
            }
        );
        assert_eq!(l.shown.x, (1920 - l.size.width) / 2);
        assert_eq!(l.shown.y, 1080 - 8 - 68);
    }

    #[test]
    fn dock_is_centred_on_a_secondary_screen() {
        let screen = Rect::new(1920, 0, 1920 + 2560, 1440);
        let l = Layout::compute(1, &Metrics::for_scale(1.0), screen);
        assert_eq!(l.shown.x, 1920 + (2560 - l.size.width) / 2);
        assert_eq!(l.hidden.y, 1440);
    }

    #[test]
    fn hidden_position_is_entirely_off_screen() {
        let l = layout(3);
        assert_eq!(l.origin_at(0.0), l.hidden);
        assert_eq!(l.origin_at(1.0), l.shown);
        assert!(l.hidden.y >= SCREEN.bottom);
    }

    #[test]
    fn hold_zone_reaches_the_screen_edge() {
        let l = layout(3);
        let zone = l.hold_zone();
        assert_eq!(zone.bottom, SCREEN.bottom);
        assert!(zone.contains(Point::new(l.shown.x + 5, SCREEN.bottom - 1)));
        assert!(!zone.contains(Point::new(l.shown.x - 1, SCREEN.bottom - 1)));
    }

    #[test]
    fn slots_are_evenly_spaced() {
        let l = layout(3);
        assert_eq!(l.slots.len(), 3);
        assert_eq!(l.slots[0], Rect::new(10, 10, 58, 58));
        assert_eq!(l.slots[1].left - l.slots[0].right, 8);
    }

    #[test]
    fn every_point_between_first_and_last_slot_hits_a_slot() {
        let l = layout(3);
        for x in l.slots[0].left..l.slots[2].right {
            assert!(l.slot_at(Point::new(x, 0)).is_some(), "dead spot at x={x}");
        }
        assert_eq!(l.slot_at(Point::new(l.slots[0].left, 30)), Some(0));
        assert_eq!(l.slot_at(Point::new(l.slots[1].left, 30)), Some(1));
        assert_eq!(l.slot_at(Point::new(l.slots[2].right - 1, 30)), Some(2));
    }

    #[test]
    fn points_outside_the_dock_hit_nothing() {
        let l = layout(3);
        assert_eq!(l.slot_at(Point::new(30, -1)), None);
        assert_eq!(l.slot_at(Point::new(30, l.size.height)), None);
        assert_eq!(l.slot_at(Point::new(-50, 30)), None);
    }

    #[test]
    fn empty_dock_has_no_slots() {
        let l = layout(0);
        assert!(l.slots.is_empty());
        assert_eq!(l.size.width, 20);
        assert_eq!(l.slot_at(Point::new(5, 5)), None);
    }
}
