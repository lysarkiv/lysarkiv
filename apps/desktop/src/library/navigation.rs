//! Keyboard navigation in the Library grid, as pure index arithmetic.

/// A navigation key, already decoded from the platform key text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NavKey {
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
}

impl NavKey {
    /// Decodes Slint key text (`slint::platform::Key` values).
    pub fn from_key_text(text: &str) -> Option<Self> {
        use slint::platform::Key;
        let key = |key: Key| slint::SharedString::from(key);
        Some(match text {
            text if key(Key::LeftArrow) == text => Self::Left,
            text if key(Key::RightArrow) == text => Self::Right,
            text if key(Key::UpArrow) == text => Self::Up,
            text if key(Key::DownArrow) == text => Self::Down,
            text if key(Key::Home) == text => Self::Home,
            text if key(Key::End) == text => Self::End,
            text if key(Key::PageUp) == text => Self::PageUp,
            text if key(Key::PageDown) == text => Self::PageDown,
            _ => return None,
        })
    }
}

/// The index selected after pressing `key` with `current` selected in a
/// grid of `count` photos laid out in `columns`, where a page is
/// `page_rows` rows. With nothing selected any key selects the first photo
/// (End the last). Up and Down keep the column and stop at the edges;
/// Left and Right wrap across rows; paging clamps to the first and last.
pub fn navigate(
    current: Option<usize>,
    count: usize,
    columns: usize,
    page_rows: usize,
    key: NavKey,
) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let last = count - 1;
    let columns = columns.max(1);
    let Some(current) = current.map(|index| index.min(last)) else {
        return Some(if key == NavKey::End { last } else { 0 });
    };
    let page = columns * page_rows.max(1);
    Some(match key {
        NavKey::Left => current.saturating_sub(1),
        NavKey::Right => (current + 1).min(last),
        NavKey::Up if current >= columns => current - columns,
        NavKey::Up => current,
        NavKey::Down if current + columns <= last => current + columns,
        // On the last full row, Down goes to the last photo of a shorter
        // final row rather than doing nothing.
        NavKey::Down if current / columns < last / columns => last,
        NavKey::Down => current,
        NavKey::Home => 0,
        NavKey::End => last,
        NavKey::PageUp => current.saturating_sub(page),
        NavKey::PageDown => (current + page).min(last),
    })
}

#[cfg(test)]
mod tests {
    use super::NavKey::*;
    use super::*;

    #[test]
    fn decodes_slint_navigation_keys() {
        use slint::platform::Key;
        let text = |key: Key| slint::SharedString::from(key);
        assert_eq!(NavKey::from_key_text(&text(Key::LeftArrow)), Some(Left));
        assert_eq!(NavKey::from_key_text(&text(Key::PageDown)), Some(PageDown));
        assert_eq!(NavKey::from_key_text(&text(Key::End)), Some(End));
        assert_eq!(NavKey::from_key_text("g"), None);
        assert_eq!(NavKey::from_key_text(&text(Key::Return)), None);
    }

    #[test]
    fn arrows_move_within_the_grid_and_stop_at_edges() {
        // 10 photos in 4 columns: rows 0-3, 4-7, 8-9.
        let go = |from, key| navigate(Some(from), 10, 4, 2, key);
        assert_eq!(go(0, Left), Some(0));
        assert_eq!(go(0, Right), Some(1));
        assert_eq!(go(3, Right), Some(4), "right wraps to the next row");
        assert_eq!(go(4, Left), Some(3), "left wraps to the previous row");
        assert_eq!(go(9, Right), Some(9));
        assert_eq!(go(1, Up), Some(1));
        assert_eq!(go(5, Up), Some(1));
        assert_eq!(go(1, Down), Some(5));
        assert_eq!(go(5, Down), Some(9));
        assert_eq!(go(6, Down), Some(9), "short last row");
        assert_eq!(go(9, Down), Some(9));
        assert_eq!(go(8, Down), Some(8));
    }

    #[test]
    fn home_end_and_paging() {
        let go = |from, key| navigate(Some(from), 100, 4, 3, key);
        assert_eq!(go(50, Home), Some(0));
        assert_eq!(go(50, End), Some(99));
        assert_eq!(go(50, PageDown), Some(62));
        assert_eq!(go(50, PageUp), Some(38));
        assert_eq!(go(95, PageDown), Some(99));
        assert_eq!(go(5, PageUp), Some(0));
    }

    #[test]
    fn empty_or_unselected_grids() {
        assert_eq!(navigate(None, 0, 4, 2, Down), None);
        assert_eq!(navigate(Some(3), 0, 4, 2, Down), None);
        assert_eq!(navigate(None, 10, 4, 2, Right), Some(0));
        assert_eq!(navigate(None, 10, 4, 2, End), Some(9));
        // A stale index past the end is clamped first.
        assert_eq!(navigate(Some(40), 10, 4, 2, Left), Some(8));
        // A zero column count is treated as one column.
        assert_eq!(navigate(Some(0), 3, 0, 1, Down), Some(1));
    }
}
