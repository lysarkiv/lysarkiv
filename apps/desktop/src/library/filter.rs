//! The Library filter bar (#47): what each control does to the folder's
//! [`PhotoFilter`], including the search field and its keywords (#191). The catalog defines what a filter matches
//! ([`PhotoFilter::matches`] agrees with [`catalog_sqlite::Library::photos_under`]).

use std::rc::Rc;

use catalog_sqlite::{ColorLabel, Flag, PhotoFilter};
use photo_metadata::same_keyword;
use slint::{SharedString, VecModel};

use super::culling::{flag_value, label_value};
use crate::LibraryFilter;

/// One change to the filter, from `library.filter` (the filter bar's
/// chips, the View > Filter menu and the control channel). `Some(on)`
/// sets a part; `None` toggles it, as a chip click does.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FilterChange {
    /// Show or stop showing photos with this flag. No flag chosen shows
    /// every flag.
    Flag(Flag, Option<bool>),
    /// Show photos with at least this many stars. Toggling the same value
    /// again, turning it off, or 0 turns the minimum off.
    MinRating(u8, Option<bool>),
    /// Show or stop showing photos with this label. No label chosen shows
    /// every photo.
    Label(ColorLabel, Option<bool>),
    /// Show only photos not yet reviewed.
    Unreviewed(Option<bool>),
    /// The search field's text: every word must be in the file name, the
    /// title, the caption or a keyword. Empty searches nothing.
    Text(String),
    /// Show only photos with this keyword (any case); several are all
    /// required.
    Keyword(String, Option<bool>),
    Clear,
}

/// `library.filter`'s flag names, as the chips' accessible ids.
pub const FLAG_NAMES: [(&str, Flag); 3] = [
    ("pick", Flag::Picked),
    ("unflagged", Flag::Unflagged),
    ("reject", Flag::Rejected),
];

/// `library.filter`'s label names, as `cull.label`'s.
pub const LABELS: [ColorLabel; 4] = [
    ColorLabel::Red,
    ColorLabel::Yellow,
    ColorLabel::Green,
    ColorLabel::Blue,
];

impl FilterChange {
    pub fn apply(&self, filter: &PhotoFilter) -> PhotoFilter {
        let mut filter = filter.clone();
        match *self {
            Self::Flag(flag, on) => {
                set(&mut filter.flags, flag, on);
                filter.flags.sort_by_key(|flag| flag_value(*flag));
            }
            Self::MinRating(stars, on) => {
                let on = on.unwrap_or(filter.min_rating != stars);
                filter.min_rating = if on { stars } else { 0 };
            }
            Self::Label(label, on) => {
                set(&mut filter.color_labels, label, on);
                filter.color_labels.sort_by_key(|label| label_value(*label));
            }
            Self::Unreviewed(on) => {
                filter.unreviewed_only = on.unwrap_or(!filter.unreviewed_only);
            }
            Self::Text(ref text) => text.trim().clone_into(&mut filter.text),
            Self::Keyword(ref keyword, on) => {
                let keyword = keyword.trim();
                let present = filter
                    .keywords
                    .iter()
                    .position(|candidate| same_keyword(candidate, keyword));
                match (on.unwrap_or(present.is_none()), present) {
                    (true, None) if !keyword.is_empty() => filter.keywords.push(keyword.to_owned()),
                    (false, Some(index)) => {
                        filter.keywords.remove(index);
                    }
                    _ => {}
                }
            }
            Self::Clear => filter = PhotoFilter::default(),
        }
        filter
    }
}

/// Adds or removes `value`; `None` toggles it.
fn set<T: PartialEq>(values: &mut Vec<T>, value: T, on: Option<bool>) {
    let present = values.contains(&value);
    if on.unwrap_or(!present) != present {
        toggle(values, value);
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
        text: filter.text.as_str().into(),
        keywords: Rc::new(VecModel::from(
            filter
                .keywords
                .iter()
                .map(|keyword| SharedString::from(keyword.as_str()))
                .collect::<Vec<_>>(),
        ))
        .into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_toggle_or_set_their_part_of_the_filter() {
        let change = |filter: &PhotoFilter, change: FilterChange| change.apply(filter);
        let filter = change(
            &PhotoFilter::default(),
            FilterChange::Flag(Flag::Picked, None),
        );
        let filter = change(&filter, FilterChange::Flag(Flag::Rejected, None));
        assert_eq!(filter.flags, [Flag::Rejected, Flag::Picked]);
        let filter = change(&filter, FilterChange::MinRating(3, None));
        assert_eq!(filter.min_rating, 3);
        let filter = change(&filter, FilterChange::Label(ColorLabel::Green, None));
        let filter = change(&filter, FilterChange::Label(ColorLabel::Red, None));
        assert_eq!(filter.color_labels, [ColorLabel::Red, ColorLabel::Green]);
        let filter = change(&filter, FilterChange::Unreviewed(None));
        assert!(filter.unreviewed_only);

        let info = filter_info(&filter);
        assert!(info.active && info.picked && info.rejected && !info.unflagged);
        assert!(info.red && info.green && !info.yellow && !info.blue);
        assert_eq!(info.min_rating, 3);

        // Setting is idempotent; toggling flips.
        let same = change(&filter, FilterChange::Flag(Flag::Picked, Some(true)));
        assert_eq!(same, filter);
        let same = change(&filter, FilterChange::MinRating(3, Some(true)));
        assert_eq!(same.min_rating, 3);
        let same = change(&filter, FilterChange::Unreviewed(Some(true)));
        assert!(same.unreviewed_only);
        let filter = change(&filter, FilterChange::Label(ColorLabel::Red, Some(false)));
        assert_eq!(filter.color_labels, [ColorLabel::Green]);
        let filter = change(&filter, FilterChange::Label(ColorLabel::Red, Some(false)));
        assert_eq!(filter.color_labels, [ColorLabel::Green]);

        let filter = change(&filter, FilterChange::MinRating(3, None));
        assert_eq!(filter.min_rating, 0, "the same minimum again turns it off");
        let filter = change(&filter, FilterChange::MinRating(4, None));
        let filter = change(&filter, FilterChange::MinRating(0, None));
        assert_eq!(filter.min_rating, 0, "0 turns it off");
        let filter = change(&filter, FilterChange::MinRating(2, Some(false)));
        assert_eq!(filter.min_rating, 0);
        let filter = change(&filter, FilterChange::Flag(Flag::Picked, None));
        assert_eq!(filter.flags, [Flag::Rejected]);
        let filter = change(&filter, FilterChange::Clear);
        assert!(filter.is_empty());
        assert!(!filter_info(&filter).active);
    }

    #[test]
    fn the_search_text_and_keywords_are_part_of_the_filter() {
        use slint::Model;

        let filter = FilterChange::Text("  lisbon tram ".into()).apply(&PhotoFilter::default());
        assert_eq!(filter.text, "lisbon tram");
        assert!(filter_info(&filter).active);
        assert_eq!(filter_info(&filter).text, "lisbon tram");

        let filter = FilterChange::Keyword("Street".into(), None).apply(&filter);
        let filter = FilterChange::Keyword("Night".into(), Some(true)).apply(&filter);
        // The same keyword in another case is the same keyword.
        let same = FilterChange::Keyword("street".into(), Some(true)).apply(&filter);
        assert_eq!(same, filter);
        assert_eq!(filter.keywords, ["Street", "Night"]);
        let keywords: Vec<SharedString> = filter_info(&filter).keywords.iter().collect();
        assert_eq!(keywords, ["Street", "Night"]);
        let filter = FilterChange::Keyword("STREET".into(), None).apply(&filter);
        assert_eq!(filter.keywords, ["Night"], "toggled off in any case");
        let filter = FilterChange::Keyword(" ".into(), Some(true)).apply(&filter);
        assert_eq!(filter.keywords, ["Night"], "an empty keyword is no keyword");

        let filter = FilterChange::Text(String::new()).apply(&filter);
        let filter = FilterChange::Keyword("night".into(), Some(false)).apply(&filter);
        assert!(filter.is_empty());
    }
}
