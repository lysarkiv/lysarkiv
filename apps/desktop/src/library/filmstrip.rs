//! The filmstrip under Develop and Compare: one row of thumbnails of the
//! Library's sequence (the filtered grid), virtualised like the grid. Its
//! thumbnails grow with its height (#160).

use std::ops::Range;

/// The thumbnails' size at the strip's default height (logical pixels):
/// `LibraryMetrics.strip-thumb-size`.
pub const THUMB: f32 = 56.0;
/// Space before the first thumbnail and between two.
pub const PAD: f32 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StripLayout {
    /// The visible width.
    pub width: f32,
    /// How far the strip is scrolled (zero or positive).
    pub scroll: f32,
    /// Each thumbnail's width (and height): the strip's height less its
    /// margins.
    pub thumb: f32,
}

impl Default for StripLayout {
    fn default() -> Self {
        Self {
            width: 0.0,
            scroll: 0.0,
            thumb: THUMB,
        }
    }
}

impl StripLayout {
    /// Horizontal distance from one thumbnail to the next.
    pub fn cell(&self) -> f32 {
        self.thumb.max(1.0) + PAD
    }

    pub fn x(&self, index: usize) -> f32 {
        PAD + index as f32 * self.cell()
    }

    /// Each thumbnail is `cell - PAD` wide, so the strip ends with `PAD`.
    pub fn content_width(&self, count: usize) -> f32 {
        if count == 0 { 0.0 } else { self.x(count) }
    }

    /// Tile slots needed to cover the width at any scroll position.
    pub fn slot_count(&self) -> usize {
        if self.width <= 0.0 {
            0
        } else {
            (self.width / self.cell()).ceil() as usize + 1
        }
    }

    /// The thumbnails at least partly visible.
    pub fn visible_range(&self, count: usize) -> Range<usize> {
        let start = (((self.scroll - PAD) / self.cell()).floor().max(0.0) as usize).min(count);
        let end = (start + self.slot_count()).min(count);
        start..end
    }

    pub fn clamp(&self, scroll: f32, count: usize) -> f32 {
        scroll.clamp(0.0, (self.content_width(count) - self.width).max(0.0))
    }

    /// The scroll position that shows `index`: unchanged when it is fully
    /// visible, otherwise centred on it.
    pub fn reveal(&self, index: usize, count: usize) -> f32 {
        let left = self.x(index) - PAD;
        let right = self.x(index) + self.cell();
        if left >= self.scroll && right <= self.scroll + self.width {
            return self.scroll;
        }
        self.clamp(self.x(index) + self.cell() / 2.0 - self.width / 2.0, count)
    }

    /// The scroll position that keeps the thumbnail at the strip's left
    /// edge at its place when the thumbnails become `thumb` wide.
    pub fn rescaled_scroll(&self, thumb: f32) -> f32 {
        let at = (self.scroll - PAD).max(0.0) / self.cell();
        PAD.min(self.scroll) + at * (thumb.max(1.0) + PAD)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_visible_thumbnails_get_slots() {
        let layout = StripLayout {
            width: 400.0,
            ..StripLayout::default()
        };
        let cell = layout.cell();
        assert_eq!(cell, 62.0);
        assert_eq!(layout.slot_count(), 8);
        assert_eq!(layout.visible_range(3), 0..3);
        assert_eq!(layout.visible_range(1_000), 0..8);
        let scrolled = StripLayout {
            scroll: 10.0 * cell + PAD,
            ..layout
        };
        assert_eq!(scrolled.visible_range(1_000), 10..18);
        assert_eq!(StripLayout::default().visible_range(10), 0..0);
        assert_eq!(layout.content_width(0), 0.0);
        assert_eq!(layout.content_width(2), 2.0 * cell + PAD);
    }

    #[test]
    fn revealing_centres_a_thumbnail_out_of_view_and_clamps() {
        let layout = StripLayout {
            width: 400.0,
            ..StripLayout::default()
        };
        assert_eq!(layout.reveal(2, 100), 0.0, "already visible");
        let centred = layout.reveal(50, 100);
        let centre = layout.x(50) + layout.cell() / 2.0;
        assert!((centred + 200.0 - centre).abs() < 0.01);
        let end = layout.reveal(99, 100);
        assert_eq!(end, layout.content_width(100) - 400.0);
        assert_eq!(layout.reveal(0, 2), 0.0, "short strips never scroll");
        let back = StripLayout {
            scroll: end,
            ..layout
        };
        assert_eq!(back.reveal(0, 100), 0.0);
    }

    #[test]
    fn larger_thumbnails_need_fewer_slots_and_keep_the_left_one_in_place() {
        let small = StripLayout {
            width: 620.0,
            scroll: 6.0 + 20.0 * 62.0,
            ..StripLayout::default()
        };
        assert_eq!(small.visible_range(1_000).start, 20);
        let thumb = 194.0;
        let large = StripLayout {
            scroll: small.rescaled_scroll(thumb),
            thumb,
            ..small
        };
        assert_eq!(large.cell(), 200.0);
        assert_eq!(large.slot_count(), 5);
        assert_eq!(large.visible_range(1_000), 20..25);
        assert_eq!(large.x(20) - large.scroll, small.x(20) - small.scroll);
        assert_eq!(large.content_width(3), 606.0);
        let start = StripLayout::default();
        assert_eq!(start.rescaled_scroll(thumb), 0.0);
    }
}
