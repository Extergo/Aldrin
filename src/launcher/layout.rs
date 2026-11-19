//! Where everything in the Apps window goes. Pure geometry in physical
//! pixels, relative to the window's top-left.
//!
//! The window is a floating panel in the upper middle of the screen, like
//! Spotlight's: a search field, a row of category tabs with a More button
//! at its end, and the apps below as a grid or a list. A transparent margin
//! around the panel holds its shadow.

use crate::geometry::{Point, Rect, Size};

/// Sizes at 100% scale, in logical pixels.
mod logical {
    pub const PANEL_WIDTH: f32 = 900.0;
    pub const PANEL_HEIGHT: f32 = 620.0;
    pub const SCREEN_MARGIN: f32 = 24.0;
    pub const SHADOW: f32 = 32.0;
    pub const RADIUS: f32 = 26.0;
    pub const PADDING: f32 = 18.0;

    pub const SEARCH_HEIGHT: f32 = 64.0;
    pub const SEARCH_FONT: f32 = 22.0;

    pub const TABS_TOP: f32 = 72.0;
    pub const TAB_HEIGHT: f32 = 30.0;
    pub const TAB_GAP: f32 = 6.0;
    pub const TAB_PADDING: f32 = 11.0;
    pub const TAB_FONT: f32 = 13.0;

    pub const CONTENT_TOP: f32 = 116.0;
    pub const CONTENT_BOTTOM: f32 = 12.0;

    pub const ICON: f32 = 64.0;
    pub const CELL_WIDTH: f32 = 106.0;
    pub const CELL_HEIGHT: f32 = 106.0;
    pub const ICON_TOP: f32 = 10.0;
    pub const LABEL_GAP: f32 = 8.0;
    pub const LABEL_FONT: f32 = 12.0;

    pub const ROW_HEIGHT: f32 = 44.0;
    pub const ROW_ICON: f32 = 28.0;
    pub const ROW_FONT: f32 = 14.0;

    pub const SELECTION_RADIUS: f32 = 14.0;
}

/// How far down the screen the panel's top edge sits, as a fraction.
const PANEL_TOP: f32 = 0.16;

/// How the apps are shown, chosen from the More button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Grid,
    List,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub scale: f32,
    pub radius: f32,
    pub search_font: i32,
    pub tab_font: i32,
    pub tab_padding: i32,
    pub icon: i32,
    pub label_font: i32,
    pub row_icon: i32,
    pub row_font: i32,
    pub selection_radius: f32,
}

impl Metrics {
    pub fn for_scale(scale: f32) -> Self {
        let px = |value: f32| (value * scale).round() as i32;
        Self {
            scale,
            radius: logical::RADIUS * scale,
            search_font: px(logical::SEARCH_FONT),
            tab_font: px(logical::TAB_FONT),
            tab_padding: px(logical::TAB_PADDING),
            icon: px(logical::ICON),
            label_font: px(logical::LABEL_FONT),
            row_icon: px(logical::ROW_ICON),
            row_font: px(logical::ROW_FONT),
            selection_radius: logical::SELECTION_RADIUS * scale,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub metrics: Metrics,
    pub view: View,
    /// The whole window, shadow margin included.
    pub window: Size,
    /// The visible panel inside the window.
    pub panel: Rect,
    pub search: Rect,
    /// One per tab label given to [`Layout::compute`]. Tabs that do not fit
    /// are empty rectangles.
    pub tabs: Vec<Rect>,
    pub more: Rect,
    pub grid: Grid,
}

impl Layout {
    /// `tab_widths` are the measured widths of the tab labels' text.
    pub fn compute(screen: Size, scale: f32, view: View, count: usize, tab_widths: &[i32]) -> Self {
        let px = |value: f32| (value * scale).round() as i32;
        let metrics = Metrics::for_scale(scale);
        let shadow = px(logical::SHADOW);
        let margin = px(logical::SCREEN_MARGIN);
        let width = px(logical::PANEL_WIDTH)
            .min(screen.width - 2 * margin)
            .max(1);
        let height = px(logical::PANEL_HEIGHT)
            .min(screen.height * 7 / 10)
            .max(px(logical::CONTENT_TOP) + px(logical::ROW_HEIGHT));
        let panel = Rect::new(shadow, shadow, shadow + width, shadow + height);
        let padding = px(logical::PADDING);

        let search = Rect::new(
            panel.left,
            panel.top,
            panel.right,
            panel.top + px(logical::SEARCH_HEIGHT),
        );

        let tab_top = panel.top + px(logical::TABS_TOP);
        let tab_height = px(logical::TAB_HEIGHT);
        let more = Rect::new(
            panel.right - padding - tab_height,
            tab_top,
            panel.right - padding,
            tab_top + tab_height,
        );
        let gap = px(logical::TAB_GAP);
        let mut x = panel.left + padding;
        let mut fits = true;
        let tabs = tab_widths
            .iter()
            .map(|&text| {
                let width = text + 2 * metrics.tab_padding;
                fits = fits && x + width <= more.left - gap;
                if !fits {
                    return Rect::default();
                }
                let tab = Rect::new(x, tab_top, x + width, tab_top + tab_height);
                x += width + gap;
                tab
            })
            .collect();

        let top = panel.top + px(logical::CONTENT_TOP);
        let bottom = (panel.bottom - px(logical::CONTENT_BOTTOM)).max(top + 1);
        let inner = width - 2 * padding;
        let grid = match view {
            View::Grid => {
                let cell_width = px(logical::CELL_WIDTH).max(1);
                let columns = ((inner / cell_width) as usize).max(1);
                Grid {
                    columns,
                    count,
                    left: panel.left + (width - columns as i32 * cell_width) / 2,
                    top,
                    bottom,
                    cell_width,
                    cell_height: px(logical::CELL_HEIGHT).max(1),
                    icon: metrics.icon,
                    icon_top: px(logical::ICON_TOP),
                    label_gap: px(logical::LABEL_GAP),
                    hit_inset: Point::new(cell_width / 12, px(logical::ICON_TOP) / 2),
                }
            }
            View::List => Grid {
                columns: 1,
                count,
                left: panel.left + padding,
                top,
                bottom,
                cell_width: inner.max(1),
                cell_height: px(logical::ROW_HEIGHT).max(1),
                icon: metrics.row_icon,
                icon_top: (px(logical::ROW_HEIGHT) - metrics.row_icon) / 2,
                label_gap: 0,
                hit_inset: Point::default(),
            },
        };
        Self {
            metrics,
            view,
            window: Size {
                width: width + 2 * shadow,
                height: height + 2 * shadow,
            },
            panel,
            search,
            tabs,
            more,
            grid,
        }
    }

    /// Where the window's top-left goes on a screen with these bounds.
    pub fn origin(&self, screen: Rect) -> Point {
        let shadow = self.panel.left;
        let x = screen.left + (screen.width() - self.window.width) / 2;
        let y = screen.top + (screen.height() as f32 * PANEL_TOP) as i32 - shadow;
        let lowest = screen.bottom - self.window.height;
        Point::new(x, y.min(lowest).max(screen.top))
    }

    pub fn tab_at(&self, point: Point) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.contains(point))
    }
}

/// The scrolling grid of apps; a list is a grid with one column. `scroll`
/// is how far the content has moved up, between 0 and
/// [`Grid::max_scroll`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grid {
    pub columns: usize,
    pub count: usize,
    pub left: i32,
    /// The visible area's top and bottom edges.
    pub top: i32,
    pub bottom: i32,
    pub cell_width: i32,
    pub cell_height: i32,
    pub icon: i32,
    pub icon_top: i32,
    pub label_gap: i32,
    /// How far inside its cell an item stops responding to clicks.
    pub hit_inset: Point,
}

impl Grid {
    pub fn viewport(&self) -> Rect {
        Rect::new(
            self.left,
            self.top,
            self.left + self.columns as i32 * self.cell_width,
            self.bottom,
        )
    }

    pub fn rows(&self) -> usize {
        self.count.div_ceil(self.columns)
    }

    /// Rows that fit entirely in the visible area, at least one.
    pub fn visible_rows(&self) -> usize {
        ((self.bottom - self.top) / self.cell_height.max(1)).max(1) as usize
    }

    pub fn max_scroll(&self) -> i32 {
        (self.rows() as i32 * self.cell_height - (self.bottom - self.top)).max(0)
    }

    pub fn clamp_scroll(&self, scroll: i32) -> i32 {
        scroll.clamp(0, self.max_scroll())
    }

    /// The cell for item `index`.
    pub fn cell(&self, index: usize, scroll: i32) -> Rect {
        let column = (index % self.columns) as i32;
        let row = (index / self.columns) as i32;
        let left = self.left + column * self.cell_width;
        let top = self.top + row * self.cell_height - scroll;
        Rect::new(left, top, left + self.cell_width, top + self.cell_height)
    }

    /// The icon's square: centred at the top of a grid cell, or at the left
    /// of a list row.
    pub fn icon_rect(&self, index: usize, scroll: i32) -> Rect {
        let cell = self.cell(index, scroll);
        let left = if self.columns == 1 {
            cell.left + self.icon_top
        } else {
            cell.left + (self.cell_width - self.icon) / 2
        };
        let top = cell.top + self.icon_top;
        Rect::new(left, top, left + self.icon, top + self.icon)
    }

    /// Where a grid label's line starts, and how wide it may be.
    pub fn label_origin(&self, index: usize, scroll: i32) -> (Point, i32) {
        let cell = self.cell(index, scroll);
        let icon = self.icon_rect(index, scroll);
        let inset = self.cell_width / 12;
        (
            Point::new(cell.left + inset, icon.bottom + self.label_gap),
            self.cell_width - 2 * inset,
        )
    }

    /// The item under a point, if the point is on a visible item.
    pub fn index_at(&self, point: Point, scroll: i32) -> Option<usize> {
        if !self.viewport().contains(point) {
            return None;
        }
        let column = ((point.x - self.left) / self.cell_width) as usize;
        let row = ((point.y - self.top + scroll) / self.cell_height) as usize;
        let index = row * self.columns + column;
        if index >= self.count {
            return None;
        }
        let cell = self.cell(index, scroll);
        let target = Rect::new(
            cell.left + self.hit_inset.x,
            cell.top + self.hit_inset.y,
            cell.right - self.hit_inset.x,
            cell.bottom - self.hit_inset.y,
        );
        target.contains(point).then_some(index)
    }

    /// The smallest change to `scroll` that shows all of item `index`.
    pub fn reveal(&self, index: usize, scroll: i32) -> i32 {
        let row_top = (index / self.columns) as i32 * self.cell_height;
        let row_bottom = row_top + self.cell_height;
        let height = self.bottom - self.top;
        let scroll = if row_top < scroll {
            row_top
        } else if row_bottom > scroll + height {
            row_bottom - height
        } else {
            scroll
        };
        self.clamp_scroll(scroll)
    }
}

/// A keyboard move through the apps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
}

/// Where the selection goes. With nothing selected, any move selects the
/// first item. Moves stop at the edges rather than wrapping.
pub fn navigate(selected: Option<usize>, step: Move, grid: &Grid) -> Option<usize> {
    let count = grid.count;
    if count == 0 {
        return None;
    }
    let Some(current) = selected.filter(|&index| index < count) else {
        return Some(0);
    };
    let columns = grid.columns;
    let page = grid.visible_rows() * columns;
    let last = count - 1;
    Some(match step {
        Move::Left => current.saturating_sub(1),
        Move::Right => (current + 1).min(last),
        Move::Up => current.checked_sub(columns).unwrap_or(current),
        Move::Down if current + columns <= last => current + columns,
        // From a full row onto a shorter last row, land on its last item.
        Move::Down if current / columns < last / columns => last,
        Move::Down => current,
        Move::PageUp => current.saturating_sub(page),
        Move::PageDown => (current + page).min(last),
        Move::Home => 0,
        Move::End => last,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Size = Size {
        width: 1920,
        height: 1080,
    };

    fn grid(count: usize) -> Grid {
        Grid {
            columns: 4,
            count,
            left: 100,
            top: 200,
            bottom: 500,
            cell_width: 100,
            cell_height: 100,
            icon: 60,
            icon_top: 10,
            label_gap: 5,
            hit_inset: Point::new(8, 5),
        }
    }

    #[test]
    fn panel_floats_in_the_upper_middle() {
        let layout = Layout::compute(SCREEN, 1.0, View::Grid, 10, &[]);
        assert_eq!(layout.panel.width(), 900);
        assert_eq!(layout.panel.height(), 620);
        let origin = layout.origin(Rect::new(0, 0, 1920, 1080));
        let panel_left = origin.x + layout.panel.left;
        assert_eq!(panel_left * 2 + layout.panel.width(), 1920);
        assert_eq!(origin.y + layout.panel.top, (1080.0 * PANEL_TOP) as i32);
    }

    #[test]
    fn panel_shrinks_on_small_screens_and_stays_on_screen() {
        let small = Size {
            width: 800,
            height: 600,
        };
        let layout = Layout::compute(small, 1.0, View::Grid, 10, &[]);
        assert!(layout.panel.width() <= 800 - 48);
        assert!(layout.panel.height() <= 420);
        let origin = layout.origin(Rect::new(0, 0, 800, 600));
        assert!(origin.y + layout.window.height <= 600);
    }

    #[test]
    fn grid_columns_fit_the_panel_and_lists_have_one() {
        let grid = Layout::compute(SCREEN, 1.0, View::Grid, 10, &[]).grid;
        assert_eq!(grid.columns, 8);
        let viewport = grid.viewport();
        assert!(viewport.width() <= 900 - 36);
        let list = Layout::compute(SCREEN, 1.0, View::List, 10, &[]).grid;
        assert_eq!(list.columns, 1);
        assert_eq!(list.cell_height, 44);
    }

    #[test]
    fn tabs_run_left_to_right_and_drop_what_does_not_fit() {
        let layout = Layout::compute(SCREEN, 1.0, View::Grid, 0, &[40, 60, 2000, 30]);
        let [first, second, too_wide, after] = layout.tabs.as_slice() else {
            panic!("one rectangle per tab");
        };
        assert_eq!(first.width(), 40 + 22);
        assert_eq!(second.left, first.right + 6);
        assert_eq!(*too_wide, Rect::default());
        // Once one tab does not fit, later ones are dropped too, so tabs
        // never appear out of order.
        assert_eq!(*after, Rect::default());
        assert!(second.right < layout.more.left);
        assert_eq!(
            layout.tab_at(Point::new(first.left + 1, first.top + 1)),
            Some(0)
        );
        assert_eq!(layout.tab_at(Point::new(0, 0)), None);
    }

    #[test]
    fn cells_flow_left_to_right_then_down() {
        let grid = grid(10);
        assert_eq!(grid.cell(0, 0), Rect::new(100, 200, 200, 300));
        assert_eq!(grid.cell(5, 0), Rect::new(200, 300, 300, 400));
        assert_eq!(grid.cell(5, 50).top, 250);
        assert_eq!(grid.rows(), 3);
    }

    #[test]
    fn scrolling_is_limited_to_the_content() {
        assert_eq!(grid(10).max_scroll(), 0);
        let grid = grid(20);
        assert_eq!(grid.max_scroll(), 200);
        assert_eq!(grid.clamp_scroll(-5), 0);
        assert_eq!(grid.clamp_scroll(999), 200);
    }

    #[test]
    fn hit_testing_finds_items_and_ignores_gaps() {
        let grid = grid(6);
        assert_eq!(grid.index_at(Point::new(150, 250), 0), Some(0));
        assert_eq!(grid.index_at(Point::new(250, 350), 0), Some(5));
        assert_eq!(grid.index_at(Point::new(350, 350), 0), None);
        assert_eq!(grid.index_at(Point::new(101, 250), 0), None);
        assert_eq!(grid.index_at(Point::new(150, 199), 0), None);
        let grid = self::grid(20);
        assert_eq!(grid.index_at(Point::new(150, 250), 100), Some(4));
    }

    #[test]
    fn list_rows_are_clickable_edge_to_edge() {
        let list = Layout::compute(SCREEN, 1.0, View::List, 3, &[]).grid;
        let row = list.cell(1, 0);
        assert_eq!(list.index_at(Point::new(row.left, row.top), 0), Some(1));
        assert_eq!(list.icon_rect(1, 0).left, row.left + list.icon_top);
    }

    #[test]
    fn reveal_scrolls_just_enough() {
        let grid = grid(20);
        assert_eq!(grid.reveal(0, 0), 0);
        assert_eq!(grid.reveal(13, 0), 100);
        assert_eq!(grid.reveal(1, 150), 0);
        assert_eq!(grid.reveal(19, 0), 200);
    }

    #[test]
    fn navigation_moves_and_stops_at_edges() {
        let grid = grid(10);
        assert_eq!(navigate(None, Move::Down, &grid), Some(0));
        assert_eq!(navigate(Some(0), Move::Left, &grid), Some(0));
        assert_eq!(navigate(Some(0), Move::Right, &grid), Some(1));
        assert_eq!(navigate(Some(1), Move::Down, &grid), Some(5));
        assert_eq!(navigate(Some(7), Move::Down, &grid), Some(9));
        assert_eq!(navigate(Some(9), Move::Down, &grid), Some(9));
        assert_eq!(navigate(Some(2), Move::Up, &grid), Some(2));
        assert_eq!(navigate(Some(9), Move::Right, &grid), Some(9));
        assert_eq!(navigate(Some(5), Move::Home, &grid), Some(0));
        assert_eq!(navigate(Some(0), Move::End, &grid), Some(9));
        assert_eq!(navigate(Some(0), Move::PageDown, &grid), Some(9));
        assert_eq!(navigate(Some(0), Move::Down, &self::grid(0)), None);
    }
}
