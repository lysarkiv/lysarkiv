//! The filmstrip under Develop and Compare: one row of thumbnails of the
//! Library's sequence (the filtered grid), virtualised like the grid.

use std::ops::Range;

/// Horizontal distance from one thumbnail to the next (logical pixels).
pub const CELL: f32 = 62.0;
/// Space before the first thumbnail.
pub const PAD: f32 = 6.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StripLayout {
    /// The visible width.
    pub width: f32,
    /// How far the strip is scrolled (zero or positive).
    pub scroll: f32,
}

impl StripLayout {
    pub fn x(index: usize) -> f32 {
        PAD + index as f32 * CELL
    }

    /// Each thumbnail is `CELL - PAD` wide, so the strip ends with `PAD`.
    pub fn content_width(count: usize) -> f32 {
        if count == 0 { 0.0 } else { Self::x(count) }
    }

    /// Tile slots needed to cover the width at any scroll position.
    pub fn slot_count(&self) -> usize {
        if self.width <= 0.0 {
            0
        } else {
            (self.width / CELL).ceil() as usize + 1
        }
    }

    /// The thumbnails at least partly visible.
    pub fn visible_range(&self, count: usize) -> Range<usize> {
        let start = (((self.scroll - PAD) / CELL).floor().max(0.0) as usize).min(count);
        let end = (start + self.slot_count()).min(count);
        start..end
    }

    pub fn clamp(&self, scroll: f32, count: usize) -> f32 {
        scroll.clamp(0.0, (Self::content_width(count) - self.width).max(0.0))
    }

    /// The scroll position that shows `index`: unchanged when it is fully
    /// visible, otherwise centred on it.
    pub fn reveal(&self, index: usize, count: usize) -> f32 {
        let left = Self::x(index) - PAD;
        let right = Self::x(index) + CELL;
        if left >= self.scroll && right <= self.scroll + self.width {
            return self.scroll;
        }
        self.clamp(Self::x(index) + CELL / 2.0 - self.width / 2.0, count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_visible_thumbnails_get_slots() {
        let layout = StripLayout {
            width: 400.0,
            scroll: 0.0,
        };
        assert_eq!(layout.slot_count(), 8);
        assert_eq!(layout.visible_range(3), 0..3);
        assert_eq!(layout.visible_range(1_000), 0..8);
        let scrolled = StripLayout {
            scroll: 10.0 * CELL + PAD,
            ..layout
        };
        assert_eq!(scrolled.visible_range(1_000), 10..18);
        assert_eq!(StripLayout::default().visible_range(10), 0..0);
        assert_eq!(StripLayout::content_width(0), 0.0);
        assert_eq!(StripLayout::content_width(2), 2.0 * CELL + PAD);
    }

    #[test]
    fn revealing_centres_a_thumbnail_out_of_view_and_clamps() {
        let layout = StripLayout {
            width: 400.0,
            scroll: 0.0,
        };
        assert_eq!(layout.reveal(2, 100), 0.0, "already visible");
        let centred = layout.reveal(50, 100);
        let centre = StripLayout::x(50) + CELL / 2.0;
        assert!((centred + 200.0 - centre).abs() < 0.01);
        let end = layout.reveal(99, 100);
        assert_eq!(end, StripLayout::content_width(100) - 400.0);
        assert_eq!(layout.reveal(0, 2), 0.0, "short strips never scroll");
        let back = StripLayout {
            scroll: end,
            ..layout
        };
        assert_eq!(back.reveal(0, 100), 0.0);
    }
}
