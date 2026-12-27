//! Grid layout and virtualisation math for the Library thumbnail grid.
//!
//! The grid reflows to the available width: as many columns as fit cells of
//! at least [`MIN_CELL_WIDTH`], stretched to fill the row. Only the rows
//! that intersect the viewport (plus a little overscan) get tiles.

use std::ops::Range;

/// Smallest cell width in logical pixels; cells grow to fill the row.
pub const MIN_CELL_WIDTH: f32 = 168.0;
/// Space around the grid and between cells.
pub const GAP: f32 = 8.0;
/// Height under the image for the file name.
pub const LABEL_HEIGHT: f32 = 22.0;
/// Rows instantiated above and below the viewport while scrolling.
pub const OVERSCAN_ROWS: usize = 1;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridLayout {
    pub columns: usize,
    pub cell_width: f32,
    pub cell_height: f32,
}

impl GridLayout {
    /// The layout for a grid `width` logical pixels wide.
    pub fn for_width(width: f32) -> Self {
        let usable = (width - GAP).max(0.0);
        let columns = ((usable / (MIN_CELL_WIDTH + GAP)).floor() as usize).max(1);
        let cell_width = (usable / columns as f32 - GAP).max(1.0);
        // A square image area (thumbnails are fitted inside it) plus a label.
        Self {
            columns,
            cell_width,
            cell_height: cell_width + LABEL_HEIGHT,
        }
    }

    /// Vertical distance between the tops of consecutive rows.
    pub fn row_pitch(&self) -> f32 {
        self.cell_height + GAP
    }

    pub fn rows(&self, count: usize) -> usize {
        count.div_ceil(self.columns)
    }

    pub fn content_height(&self, count: usize) -> f32 {
        GAP + self.rows(count) as f32 * self.row_pitch()
    }

    /// Top-left of the cell for photo `index`, in content coordinates.
    pub fn cell_origin(&self, index: usize) -> (f32, f32) {
        let column = index % self.columns;
        let row = index / self.columns;
        (
            GAP + column as f32 * (self.cell_width + GAP),
            GAP + row as f32 * self.row_pitch(),
        )
    }

    /// Rows fully or partly visible in a viewport, without overscan.
    fn visible_rows(&self, scroll_y: f32, viewport_height: f32, count: usize) -> Range<usize> {
        let rows = self.rows(count);
        let pitch = self.row_pitch();
        let top = (scroll_y - GAP).max(0.0);
        let first = ((top / pitch).floor() as usize).min(rows);
        let bottom = (scroll_y + viewport_height.max(0.0) - GAP).max(0.0);
        let last = ((bottom / pitch).ceil() as usize).clamp(first, rows);
        first..last.max((first + 1).min(rows))
    }

    /// Photo indices that need tiles: the visible rows plus `overscan` rows
    /// on each side.
    pub fn visible_range(
        &self,
        scroll_y: f32,
        viewport_height: f32,
        count: usize,
        overscan: usize,
    ) -> Range<usize> {
        let rows = self.visible_rows(scroll_y, viewport_height, count);
        let first_row = rows.start.saturating_sub(overscan);
        let last_row = (rows.end + overscan).min(self.rows(count));
        (first_row * self.columns).min(count)..(last_row * self.columns).min(count)
    }

    /// Photo indices just past [`Self::visible_range`] in the direction of
    /// scrolling: one screen of rows, so their thumbnails can be made before
    /// they come into view (#518).
    pub fn ahead_range(
        &self,
        scroll_y: f32,
        viewport_height: f32,
        count: usize,
        overscan: usize,
        upward: bool,
    ) -> Range<usize> {
        let shown = self.visible_range(scroll_y, viewport_height, count, overscan);
        if shown.is_empty() {
            return 0..0;
        }
        let page = self.rows_per_page(viewport_height) * self.columns;
        if upward {
            shown.start.saturating_sub(page)..shown.start
        } else {
            shown.end..(shown.end + page).min(count)
        }
    }

    /// How many tile slots the grid needs at most for this viewport, so the
    /// tile model only changes length on resize.
    pub fn slot_count(&self, viewport_height: f32, overscan: usize) -> usize {
        let rows = (viewport_height.max(0.0) / self.row_pitch()).ceil() as usize + 1;
        (rows + 2 * overscan) * self.columns
    }

    /// Rows that fit fully in the viewport, at least one: the PageUp and
    /// PageDown step.
    pub fn rows_per_page(&self, viewport_height: f32) -> usize {
        ((viewport_height / self.row_pitch()).floor() as usize).max(1)
    }

    /// The scroll offset that keeps `scroll_y` if `index` is already fully
    /// visible, and otherwise moves the least to reveal its cell.
    pub fn scroll_to_reveal(
        &self,
        index: usize,
        scroll_y: f32,
        viewport_height: f32,
        count: usize,
    ) -> f32 {
        let (_, top) = self.cell_origin(index);
        let cell_top = top - GAP;
        let cell_bottom = top + self.cell_height + GAP;
        let scroll = if cell_top < scroll_y {
            cell_top
        } else if cell_bottom > scroll_y + viewport_height {
            cell_bottom - viewport_height
        } else {
            scroll_y
        };
        self.clamp_scroll(scroll, viewport_height, count)
    }

    pub fn clamp_scroll(&self, scroll_y: f32, viewport_height: f32, count: usize) -> f32 {
        let max = (self.content_height(count) - viewport_height).max(0.0);
        scroll_y.clamp(0.0, max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn four_columns() -> GridLayout {
        let layout = GridLayout::for_width(4.0 * (MIN_CELL_WIDTH + GAP) + GAP);
        assert_eq!(layout.columns, 4);
        layout
    }

    #[test]
    fn columns_reflow_with_width_and_cells_fill_the_row() {
        assert_eq!(GridLayout::for_width(0.0).columns, 1);
        assert_eq!(GridLayout::for_width(100.0).columns, 1);
        for width in [400.0, 860.0, 1120.0, 2560.0] {
            let layout = GridLayout::for_width(width);
            assert!(layout.cell_width >= MIN_CELL_WIDTH, "{width}: {layout:?}");
            let used = GAP + layout.columns as f32 * (layout.cell_width + GAP);
            assert!((used - width).abs() < 0.01, "{width}: fills the row");
        }
        assert!(GridLayout::for_width(2560.0).columns > GridLayout::for_width(860.0).columns);
    }

    #[test]
    fn rows_and_cell_origins_follow_the_column_count() {
        let layout = four_columns();
        assert_eq!(layout.rows(0), 0);
        assert_eq!(layout.rows(4), 1);
        assert_eq!(layout.rows(5), 2);
        assert_eq!(layout.cell_origin(0), (GAP, GAP));
        let (x, y) = layout.cell_origin(5);
        assert_eq!(x, GAP + layout.cell_width + GAP);
        assert_eq!(y, GAP + layout.row_pitch());
        assert_eq!(layout.content_height(5), GAP + 2.0 * layout.row_pitch());
    }

    #[test]
    fn only_rows_in_the_viewport_plus_overscan_get_tiles() {
        let layout = four_columns();
        let pitch = layout.row_pitch();
        let count = 1_000;
        // Two and a half rows visible at the top.
        assert_eq!(layout.visible_range(0.0, 2.5 * pitch, count, 0), 0..12);
        assert_eq!(layout.visible_range(0.0, 2.5 * pitch, count, 1), 0..16);
        // Scrolled to row 10 exactly.
        let range = layout.visible_range(GAP + 10.0 * pitch, 2.0 * pitch, count, 1);
        assert_eq!(range, 36..52);
        // At the end, the range stops at the last photo.
        let end = layout.content_height(count) - 2.0 * pitch;
        let range = layout.visible_range(end, 2.0 * pitch, count, 1);
        assert_eq!(range.end, count);
        assert!(range.len() <= layout.slot_count(2.0 * pitch, 1));
        // Nothing to show.
        assert_eq!(layout.visible_range(0.0, 500.0, 0, 1), 0..0);
    }

    #[test]
    fn the_rows_ahead_follow_the_scroll_direction() {
        let layout = four_columns();
        let pitch = layout.row_pitch();
        let count = 1_000;
        // Rows 10 and 11 in view, one overscan row each side: 36..52.
        let scroll = GAP + 10.0 * pitch;
        let viewport = 2.0 * pitch;
        assert_eq!(
            layout.ahead_range(scroll, viewport, count, 1, false),
            52..60
        );
        assert_eq!(layout.ahead_range(scroll, viewport, count, 1, true), 28..36);
        // Nothing past either end.
        assert_eq!(layout.ahead_range(0.0, viewport, count, 1, true), 0..0);
        let end = layout.content_height(count) - viewport;
        let ahead = layout.ahead_range(end, viewport, count, 1, false);
        assert!(ahead.is_empty(), "{ahead:?}");
        assert_eq!(layout.ahead_range(0.0, viewport, 0, 1, false), 0..0);
    }

    #[test]
    fn slots_cover_every_scroll_position() {
        for width in [500.0, 1120.0, 1900.0] {
            let layout = GridLayout::for_width(width);
            for viewport in [180.0, 700.0, 1333.0] {
                let count = 1_000;
                let slots = layout.slot_count(viewport, OVERSCAN_ROWS);
                let mut scroll = 0.0;
                while scroll < layout.content_height(count) {
                    let range = layout.visible_range(scroll, viewport, count, OVERSCAN_ROWS);
                    assert!(range.len() <= slots, "{scroll}: {range:?} > {slots}");
                    scroll += 7.3;
                }
            }
        }
    }

    #[test]
    fn reveal_scrolls_the_least_and_clamps_to_the_content() {
        let layout = four_columns();
        let pitch = layout.row_pitch();
        let viewport = 3.0 * pitch;
        let count = 100;
        // Already visible: unchanged.
        assert_eq!(layout.scroll_to_reveal(5, 0.0, viewport, count), 0.0);
        // Below: its bottom edge (plus gap) meets the viewport bottom.
        let scroll = layout.scroll_to_reveal(40, 0.0, viewport, count);
        let (_, top) = layout.cell_origin(40);
        assert!((scroll + viewport - (top + layout.cell_height + GAP)).abs() < 0.01);
        // Above: its top edge meets the viewport top (clamped at zero).
        assert_eq!(
            layout.scroll_to_reveal(0, 5.0 * pitch, viewport, count),
            0.0
        );
        let scroll = layout.scroll_to_reveal(24, 20.0 * pitch, viewport, count);
        assert!((scroll - (layout.cell_origin(24).1 - GAP)).abs() < 0.01);
        assert_eq!(layout.rows_per_page(viewport), 3);
        assert_eq!(layout.rows_per_page(1.0), 1);
        assert_eq!(
            layout.clamp_scroll(1e9, viewport, count),
            layout.content_height(count) - viewport
        );
    }
}
