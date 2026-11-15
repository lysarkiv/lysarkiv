//! The Library filter bar (#47): what each control does to the folder's
//! [`PhotoFilter`]. The catalog defines what a filter matches
//! ([`PhotoFilter::matches`] agrees with [`catalog_sqlite::Library::photos_under`]).

use catalog_sqlite::{ColorLabel, Flag, PhotoFilter};

use super::culling::{flag_value, label_value};
use crate::LibraryFilter;

/// One click in the filter bar.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FilterChange {
    /// Show or stop showing photos with this flag. No flag chosen shows
    /// every flag.
    Flag(Flag),
    /// Show photos with at least this many stars; the same value again
    /// turns the minimum off.
    MinRating(u8),
    /// Show or stop showing photos with this label. No label chosen shows
    /// every photo.
    Label(ColorLabel),
    Unreviewed,
    Clear,
}

impl FilterChange {
    /// The Slint values: `kind` is "flag" (-1, 0, 1), "rating" (0–5),
    /// "label" (1–4), "unreviewed" or "clear".
    pub fn from_ui(kind: &str, value: i32) -> Option<Self> {
        match kind {
            "flag" => match value {
                -1 => Some(Self::Flag(Flag::Rejected)),
                0 => Some(Self::Flag(Flag::Unflagged)),
                1 => Some(Self::Flag(Flag::Picked)),
                _ => None,
            },
            "rating" => u8::try_from(value)
                .ok()
                .filter(|stars| *stars <= 5)
                .map(Self::MinRating),
            "label" => usize::try_from(value)
                .ok()
                .filter(|index| *index > 0)
                .and_then(|index| ColorLabel::ALL.get(index))
                .map(|label| Self::Label(*label)),
            "unreviewed" => Some(Self::Unreviewed),
            "clear" => Some(Self::Clear),
            _ => None,
        }
    }

    pub fn apply(self, filter: &PhotoFilter) -> PhotoFilter {
        let mut filter = filter.clone();
        match self {
            Self::Flag(flag) => {
                toggle(&mut filter.flags, flag);
                filter.flags.sort_by_key(|flag| flag_value(*flag));
            }
            Self::MinRating(stars) => {
                filter.min_rating = if filter.min_rating == stars { 0 } else { stars };
            }
            Self::Label(label) => {
                toggle(&mut filter.color_labels, label);
                filter.color_labels.sort_by_key(|label| label_value(*label));
            }
            Self::Unreviewed => filter.unreviewed_only = !filter.unreviewed_only,
            Self::Clear => filter = PhotoFilter::default(),
        }
        filter
    }
}

fn toggle<T: PartialEq>(values: &mut Vec<T>, value: T) {
    if let Some(index) = values.iter().position(|candidate| *candidate == value) {
        values.remove(index);
    } else {
        values.push(value);
    }
}

/// The filter bar's state.
pub fn filter_info(filter: &PhotoFilter) -> LibraryFilter {
    let flag = |flag| filter.flags.contains(&flag);
    let label = |label| filter.color_labels.contains(&label);
    LibraryFilter {
        active: !filter.is_empty(),
        picked: flag(Flag::Picked),
        unflagged: flag(Flag::Unflagged),
        rejected: flag(Flag::Rejected),
        min_rating: i32::from(filter.min_rating),
        red: label(ColorLabel::Red),
        yellow: label(ColorLabel::Yellow),
        green: label(ColorLabel::Green),
        blue: label(ColorLabel::Blue),
        unreviewed: filter.unreviewed_only,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_toggle_their_part_of_the_filter() {
        let change = |filter: &PhotoFilter, kind, value| {
            FilterChange::from_ui(kind, value)
                .expect("known control")
                .apply(filter)
        };
        let filter = change(&PhotoFilter::default(), "flag", 1);
        let filter = change(&filter, "flag", -1);
        assert_eq!(filter.flags, [Flag::Rejected, Flag::Picked]);
        let filter = change(&filter, "rating", 3);
        assert_eq!(filter.min_rating, 3);
        let filter = change(&filter, "label", 3);
        let filter = change(&filter, "label", 1);
        assert_eq!(filter.color_labels, [ColorLabel::Red, ColorLabel::Green]);
        let filter = change(&filter, "unreviewed", 0);
        assert!(filter.unreviewed_only);

        let info = filter_info(&filter);
        assert!(info.active && info.picked && info.rejected && !info.unflagged);
        assert!(info.red && info.green && !info.yellow && !info.blue);
        assert_eq!(info.min_rating, 3);

        let filter = change(&filter, "rating", 3);
        assert_eq!(filter.min_rating, 0, "the same minimum again turns it off");
        let filter = change(&filter, "flag", 1);
        assert_eq!(filter.flags, [Flag::Rejected]);
        let filter = change(&filter, "clear", 0);
        assert!(filter.is_empty());
        assert!(!filter_info(&filter).active);

        assert_eq!(FilterChange::from_ui("flag", 2), None);
        assert_eq!(FilterChange::from_ui("rating", 6), None);
        assert_eq!(FilterChange::from_ui("label", 0), None);
        assert_eq!(FilterChange::from_ui("label", 9), None);
        assert_eq!(FilterChange::from_ui("sort", 0), None);
    }
}
