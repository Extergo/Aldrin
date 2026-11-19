//! Where everything in the app drawer goes. Pure geometry: physical pixels,
//! derived from the screen size and its scale.

use crate::geometry::{Point, Rect};

/// Sizes at 100% scale, in logical pixels.
mod logical {
    pub const SEARCH_WIDTH: f32 = 520.0;
    pub const SEARCH_HEIGHT: f32 = 44.0;
    pub const SEARCH_TOP: f32 = 64.0;
    pub const GRID_GAP: f32 = 36.0;
    pub const ICON: f32 = 80.0;
    pub const CELL_WIDTH: f32 = 156.0;
    pub const CELL_HEIGHT: f32 = 140.0;
    pub const ICON_TOP: f32 = 14.0;
    pub const LABEL_GAP: f32 = 10.0;
    pub const LABEL_FONT: f32 = 14.0;
    pub const SEARCH_FONT: f32 = 20.0;
    pub const BOTTOM_MARGIN: f32 = 12.0;
    pub const SELECTION_RADIUS: f32 = 18.0;
}

const MIN_COLUMNS: usize = 4;
const MAX_COLUMNS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub scale: f32,
    pub icon: i32,
    pub label_font: i32,
    pub search_font: i32,
    pub selection_radius: f32,
}

impl Metrics {
    pub fn for_scale(scale: f32) -> Self {
        let px = |value: f32| (value * scale).round() as i32;
        Self {
            scale,
            icon: px(logical::ICON),
            label_font: px(logical::LABEL_FONT),
            search_font: px(logical::SEARCH_FONT),
            selection_radius: logical::SELECTION_RADIUS * scale,
        }
    }
}

/// The drawer's fixed regions on a given screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub metrics: Metrics,
    pub screen: Rect,
    pub search: Rect,
    pub grid: Grid,
}

impl Layout {
    /// `screen` is in window-relative pixels (its origin is the window's).
    pub fn compute(width: i32, height: i32, scale: f32, count: usize) -> Self {
        let px = |value: f32| (value * scale).round() as i32;
        let metrics = Metrics::for_scale(scale);
        let search_width = px(logical::SEARCH_WIDTH).min(width - px(32.0));
        let search_left = (width - search_width) / 2;
        let search_top = px(logical::SEARCH_TOP);
        let search = Rect::new(
            search_left,
            search_top,
            search_left + search_width,
            search_top + px(logical::SEARCH_HEIGHT),
        );

        let cell_width = px(logical::CELL_WIDTH);
        let usable = width * 4 / 5;
        let columns = ((usable / cell_width.max(1)) as usize).clamp(MIN_COLUMNS, MAX_COLUMNS);
        let grid_width = columns as i32 * cell_width;
        let top = search.bottom + px(logical::GRID_GAP);
        let grid = Grid {
            columns,
            count,
            left: (width - grid_width) / 2,
            top,
            bottom: (height - px(logical::BOTTOM_MARGIN)).max(top + 1),
            cell_width,
            cell_height: px(logical::CELL_HEIGHT),
            icon: metrics.icon,
            icon_top: px(logical::ICON_TOP),
            label_gap: px(logical::LABEL_GAP),
        };
        Self {
            metrics,
            screen: Rect::new(0, 0, width, height),
            search,
            grid,
        }
    }
}

/// The scrolling grid of apps. `scroll` is how far the content has moved up,
/// in pixels, between 0 and [`Grid::max_scroll`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grid {
    pub columns: usize,
    pub count: usize,
    pub left: i32,
    /// The visible area's top and bottom edges on screen.
    pub top: i32,
    pub bottom: i32,
    pub cell_width: i32,
    pub cell_height: i32,
    pub icon: i32,
    pub icon_top: i32,
    pub label_gap: i32,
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

    /// The cell for item `index`, on screen.
    pub fn cell(&self, index: usize, scroll: i32) -> Rect {
        let column = (index % self.columns) as i32;
        let row = (index / self.columns) as i32;
        let left = self.left + column * self.cell_width;
        let top = self.top + row * self.cell_height - scroll;
        Rect::new(left, top, left + self.cell_width, top + self.cell_height)
    }

    /// The icon's square inside its cell.
    pub fn icon_rect(&self, index: usize, scroll: i32) -> Rect {
        let cell = self.cell(index, scroll);
        let left = cell.left + (self.cell_width - self.icon) / 2;
        let top = cell.top + self.icon_top;
        Rect::new(left, top, left + self.icon, top + self.icon)
    }

    /// Where the label's first line starts, and how wide it may be.
    pub fn label_origin(&self, index: usize, scroll: i32) -> (Point, i32) {
        let cell = self.cell(index, scroll);
        let icon = self.icon_rect(index, scroll);
        let inset = self.cell_width / 12;
        (
            Point::new(cell.left + inset, icon.bottom + self.label_gap),
            self.cell_width - 2 * inset,
        )
    }

    /// The item under a point, if the point is on a visible item. The gaps
    /// between and around items count as empty space.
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
        let margin = self.cell_width / 12;
        let target = Rect::new(
            cell.left + margin,
            cell.top + self.icon_top / 2,
            cell.right - margin,
            cell.bottom - self.icon_top / 2,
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

/// A keyboard move through the grid.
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
        }
    }

    #[test]
    fn columns_fit_the_screen_within_limits() {
        assert_eq!(Layout::compute(1920, 1080, 1.0, 0).grid.columns, 8);
        assert_eq!(Layout::compute(1280, 800, 1.0, 0).grid.columns, 6);
        assert_eq!(Layout::compute(640, 480, 1.0, 0).grid.columns, 4);
        assert_eq!(Layout::compute(2560, 1440, 1.5, 0).grid.columns, 8);
    }

    #[test]
    fn layout_is_centred() {
        let layout = Layout::compute(1920, 1080, 1.0, 10);
        assert_eq!(layout.search.left + layout.search.right, 1920);
        let viewport = layout.grid.viewport();
        assert_eq!(viewport.left + viewport.right, 1920);
        assert!(layout.grid.top > layout.search.bottom);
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
        let grid = grid(20); // 5 rows of 100 in a 300 viewport
        assert_eq!(grid.max_scroll(), 200);
        assert_eq!(grid.clamp_scroll(-5), 0);
        assert_eq!(grid.clamp_scroll(999), 200);
    }

    #[test]
    fn hit_testing_finds_items_and_ignores_gaps() {
        let grid = grid(6);
        assert_eq!(grid.index_at(Point::new(150, 250), 0), Some(0));
        assert_eq!(grid.index_at(Point::new(250, 350), 0), Some(5));
        // Beyond the last item, in the gutter, or outside the viewport.
        assert_eq!(grid.index_at(Point::new(350, 350), 0), None);
        assert_eq!(grid.index_at(Point::new(101, 250), 0), None);
        assert_eq!(grid.index_at(Point::new(150, 199), 0), None);
        // Scrolled content moves under the pointer.
        let grid = self::grid(20);
        assert_eq!(grid.index_at(Point::new(150, 250), 100), Some(4));
    }

    #[test]
    fn reveal_scrolls_just_enough() {
        let grid = grid(20);
        assert_eq!(grid.reveal(0, 0), 0);
        assert_eq!(grid.reveal(13, 0), 100); // row 3 bottom 400, viewport 300
        assert_eq!(grid.reveal(1, 150), 0);
        assert_eq!(grid.reveal(19, 0), 200);
    }

    #[test]
    fn navigation_moves_and_stops_at_edges() {
        let grid = grid(10); // rows: 0-3, 4-7, 8-9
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
