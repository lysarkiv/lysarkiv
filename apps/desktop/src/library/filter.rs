//! The Library filter bar (#47): what each control does to the folder's
//! [`PhotoFilter`], including the search field and its keywords (#191,
//! the keyword tree's ids since #228 step 2). The catalog defines what a filter matches
//! ([`PhotoFilter::matches`] agrees with [`catalog_sqlite::Library::photos_under`]).

use std::rc::Rc;

use catalog_sqlite::{ColorLabel, Flag, KeywordId, PhotoFilter};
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
    /// Show only photos with this keyword or one below it (#228 step 2);
    /// several are all required.
    Keyword(KeywordId, Option<bool>),
    /// Show only photos this available (#227 step 3), or every photo.
    /// The controller keeps it (it needs the volumes and the offline
    /// previews), beside the [`PhotoFilter`].
    Availability(Option<AvailabilityChoice>),
    Clear,
}

/// The filter bar's availability menu (#227): where the original is, and
/// what can be looked at while it is away.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AvailabilityChoice {
    Online,
    Offline,
    Missing,
    /// An offline preview is kept, or the photo is on this Mac.
    AvailableOffline,
    /// On a network or external volume without an offline preview: away,
    /// it shows only its thumbnail (or nothing).
    ThumbnailOnly,
}

impl AvailabilityChoice {
    pub const ALL: [Self; 5] = [
        Self::Online,
        Self::Offline,
        Self::Missing,
        Self::AvailableOffline,
        Self::ThumbnailOnly,
    ];

    /// `library.filter`'s `availability` and the menu items' ids.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Online => "online",
            Self::Offline => "offline",
            Self::Missing => "missing",
            Self::AvailableOffline => "available_offline",
            Self::ThumbnailOnly => "thumbnail_only",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Online => "Online",
            Self::Offline => "Offline",
            Self::Missing => "Missing",
            Self::AvailableOffline => "Available offline",
            Self::ThumbnailOnly => "Thumbnail only",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|choice| choice.name() == name)
    }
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
            Self::Keyword(keyword, on) => set(&mut filter.keywords, keyword, on),
            Self::Availability(_) => {}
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

/// The availability `changes` leave, from `availability`.
pub fn availability_after(
    availability: Option<AvailabilityChoice>,
    changes: &[FilterChange],
) -> Option<AvailabilityChoice> {
    changes
        .iter()
        .fold(availability, |availability, change| match change {
            FilterChange::Availability(choice) => *choice,
            FilterChange::Clear => None,
            _ => availability,
        })
}

/// The filter bar's state; `label` names a keyword chip.
pub fn filter_info(
    filter: &PhotoFilter,
    availability: Option<AvailabilityChoice>,
    keyword: impl Fn(KeywordId) -> String,
) -> LibraryFilter {
    let flag = |flag| filter.flags.contains(&flag);
    let label = |label| filter.color_labels.contains(&label);
    LibraryFilter {
        active: !filter.is_empty() || availability.is_some(),
        availability: availability.map_or("", AvailabilityChoice::name).into(),
        availability_label: availability
            .map_or("Any availability", AvailabilityChoice::label)
            .into(),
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
                .map(|id| SharedString::from(keyword(*id)))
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

        let info = filter_info(&filter, None, |id| format!("#{}", id.value()));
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
        assert!(!filter_info(&filter, None, |id| format!("#{}", id.value())).active);
    }

    #[test]
    fn the_search_text_and_keywords_are_part_of_the_filter() {
        use slint::Model;

        let filter = FilterChange::Text("  lisbon tram ".into()).apply(&PhotoFilter::default());
        assert_eq!(filter.text, "lisbon tram");
        assert!(filter_info(&filter, None, |id| format!("#{}", id.value())).active);
        assert_eq!(
            filter_info(&filter, None, |id| format!("#{}", id.value())).text,
            "lisbon tram"
        );

        let (street, night) = (KeywordId::from_catalog(4), KeywordId::from_catalog(9));
        let filter = FilterChange::Keyword(street, None).apply(&filter);
        let filter = FilterChange::Keyword(night, Some(true)).apply(&filter);
        let same = FilterChange::Keyword(street, Some(true)).apply(&filter);
        assert_eq!(same, filter);
        assert_eq!(filter.keywords, [street, night]);
        let label = |id: KeywordId| format!("#{}", id.value());
        let keywords: Vec<SharedString> =
            filter_info(&filter, None, label).keywords.iter().collect();
        assert_eq!(keywords, ["#4", "#9"]);
        let filter = FilterChange::Keyword(street, None).apply(&filter);
        assert_eq!(filter.keywords, [night], "toggled off");

        let filter = FilterChange::Text(String::new()).apply(&filter);
        let filter = FilterChange::Keyword(night, Some(false)).apply(&filter);
        assert!(filter.is_empty());
    }

    #[test]
    fn the_availability_choice_is_kept_beside_the_filter() {
        for choice in AvailabilityChoice::ALL {
            assert_eq!(AvailabilityChoice::parse(choice.name()), Some(choice));
        }
        let offline = Some(AvailabilityChoice::AvailableOffline);
        assert_eq!(
            availability_after(None, &[FilterChange::Availability(offline)]),
            offline
        );
        assert_eq!(
            availability_after(offline, &[FilterChange::Unreviewed(Some(true))]),
            offline
        );
        assert_eq!(availability_after(offline, &[FilterChange::Clear]), None);
        let info = filter_info(&PhotoFilter::default(), offline, |_| String::new());
        assert!(info.active);
        assert_eq!(info.availability, "available_offline");
        assert_eq!(info.availability_label, "Available offline");
        assert!(!filter_info(&PhotoFilter::default(), None, |_| String::new()).active);
    }
}
