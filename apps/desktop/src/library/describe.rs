//! Editing descriptive metadata in the catalog (#191, phase 2): Title,
//! Caption, Keywords, Creator, Copyright and the location, for the photo
//! the Info panel shows or every selected photo at once.
//!
//! The edits are [`DescriptiveEdits`] over what each file says; they live
//! in the catalog only and never touch the originals. One commit of a field
//! is one step on the Library's undo stack ([`MetadataStep`]), holding every
//! changed photo's complete edits before and after. With several photos a
//! field whose value differs shows empty with a "Mixed" placeholder; typing
//! a value sets it on all of them, and committing it empty changes nothing.
//! Keywords are merged instead: the field shows the keywords every photo
//! has, and adding or removing one there adds it to or removes it from all
//! of them, leaving the keywords only some have alone.
//!
//! Writing `.xmp` sidecars is out of scope until the Settings window
//! (#171) can switch it on per catalog: [`SidecarWriter`] is the hook the
//! Library calls after every change.

use std::path::Path;

use catalog_sqlite::{LibraryPhoto, PhotoId};
use photo_metadata::{Descriptive, DescriptiveEdits, EditField, parse_keywords, same_keyword};
use serde_json::{Value, json};

use crate::InfoField;

/// Keyword suggestions under the Info panel's Keywords field.
pub const SUGGESTIONS: usize = 6;
/// Keyword suggestions in the filter bar.
pub const FILTER_SUGGESTIONS: usize = 3;
/// Keywords only some photos have, listed under the Keywords field.
const HINT_KEYWORDS: usize = 8;

/// One field as the Info panel shows it for the edit targets.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldState {
    pub field: EditField,
    /// The value every target shares; for keywords, those they all have.
    /// Empty when the values differ.
    pub value: String,
    /// Whether the targets' values differ.
    pub mixed: bool,
    /// For keywords that only some targets have: which.
    pub hint: String,
}

impl FieldState {
    /// The field's placeholder text.
    pub fn placeholder(&self) -> &'static str {
        match self.field {
            _ if self.mixed && self.field != EditField::Keywords => "Mixed",
            EditField::Keywords if self.mixed => "Add to all",
            EditField::Keywords => "Comma-separated",
            EditField::CountryCode => "e.g. DK",
            _ => "",
        }
    }
}

/// A photo to edit: what its file says and its catalog edits.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub id: PhotoId,
    pub file: Descriptive,
    pub edits: DescriptiveEdits,
}

impl Target {
    pub fn of(photo: &LibraryPhoto) -> Self {
        let (file, edits) = photo
            .descriptive
            .as_deref()
            .map_or_else(Default::default, |record| {
                (record.file().clone(), record.edits().clone())
            });
        Self {
            id: photo.id.clone(),
            file,
            edits,
        }
    }

    fn effective(&self) -> Descriptive {
        self.edits.apply(&self.file)
    }
}

/// One commit of a field to several photos: their complete edits before
/// and after.
#[derive(Clone, Debug, PartialEq)]
pub struct MetadataStep {
    pub label: String,
    pub before: Vec<(PhotoId, DescriptiveEdits)>,
    pub after: Vec<(PhotoId, DescriptiveEdits)>,
}

/// Writes descriptive metadata to `.xmp` sidecars beside the originals.
/// Unused until #171's Settings window lets a catalog switch it on (off by
/// default; the originals themselves are never written): the Library calls
/// it with each photo's effective metadata after an edit, an undo or a redo.
pub trait SidecarWriter {
    fn descriptive_changed(&mut self, photos: &[(&Path, &Descriptive)]) -> Result<(), String>;
}

/// The Info panel's row for a field.
pub fn info_field(state: &FieldState) -> InfoField {
    InfoField {
        id: state.field.id().into(),
        label: state.field.label().into(),
        value: state.value.as_str().into(),
        placeholder: state.placeholder().into(),
        hint: state.hint.as_str().into(),
        mixed: state.mixed,
    }
}

/// `ui.inspect`'s `info.edit.fields`.
pub fn report(states: &[FieldState]) -> Vec<Value> {
    states
        .iter()
        .map(|state| {
            json!({
                "id": state.field.id(),
                "value": state.value,
                "mixed": state.mixed,
                "hint": state.hint,
            })
        })
        .collect()
}

/// Every field's state for `targets`.
pub fn field_states(targets: &[Target]) -> Vec<FieldState> {
    let effective: Vec<Descriptive> = targets.iter().map(Target::effective).collect();
    EditField::ALL
        .into_iter()
        .map(|field| field_state(&effective, field))
        .collect()
}

fn field_state(effective: &[Descriptive], field: EditField) -> FieldState {
    if field == EditField::Keywords {
        let (common, some) = keyword_split(effective);
        let hint = if some.is_empty() {
            String::new()
        } else {
            let mut hint = format!(
                "On some: {}",
                some.iter()
                    .take(HINT_KEYWORDS)
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            if some.len() > HINT_KEYWORDS {
                hint.push_str(", …");
            }
            hint
        };
        return FieldState {
            field,
            value: common.join(", "),
            mixed: !some.is_empty(),
            hint,
        };
    }
    let mut values = effective.iter().map(|descriptive| field.text(descriptive));
    let first = values.next().unwrap_or_default();
    let mixed = values.any(|value| value != first);
    FieldState {
        field,
        value: if mixed { String::new() } else { first },
        mixed,
        hint: String::new(),
    }
}

/// The keywords every photo has (in the first photo's order and spelling)
/// and those only some have.
fn keyword_split(effective: &[Descriptive]) -> (Vec<String>, Vec<String>) {
    let Some((first, rest)) = effective.split_first() else {
        return (Vec::new(), Vec::new());
    };
    let has = |descriptive: &Descriptive, keyword: &str| {
        descriptive
            .keywords
            .iter()
            .any(|candidate| same_keyword(candidate, keyword))
    };
    let common: Vec<String> = first
        .keywords
        .iter()
        .filter(|keyword| rest.iter().all(|other| has(other, keyword)))
        .cloned()
        .collect();
    let mut some: Vec<String> = Vec::new();
    for keyword in effective
        .iter()
        .flat_map(|descriptive| &descriptive.keywords)
    {
        let listed = |list: &[String]| list.iter().any(|seen| same_keyword(seen, keyword));
        if !listed(&common) && !listed(&some) {
            some.push(keyword.clone());
        }
    }
    (common, some)
}

/// Each target whose edits change when `field` is committed as `text`,
/// with its edits before and after. Empty when nothing changes.
pub fn edit(
    targets: &[Target],
    field: EditField,
    text: &str,
) -> Vec<(PhotoId, DescriptiveEdits, DescriptiveEdits)> {
    let text = text.trim();
    let effective: Vec<Descriptive> = targets.iter().map(Target::effective).collect();
    let state = field_state(&effective, field);
    let edit_one = |target: &Target, effective: &Descriptive| -> DescriptiveEdits {
        let mut edits = target.edits.clone();
        if field == EditField::Keywords {
            let typed = parse_keywords(text);
            let keywords = if state.mixed {
                merge_keywords(&effective.keywords, &parse_keywords(&state.value), &typed)
            } else {
                typed
            };
            edits.set_keywords(keywords);
        } else {
            edits.set_text(field, text);
        }
        edits.normalized(&target.file)
    };
    let unchanged = if field == EditField::Keywords {
        parse_keywords(text) == parse_keywords(&state.value)
    } else if state.mixed {
        text.is_empty()
    } else {
        text == state.value
    };
    if unchanged {
        return Vec::new();
    }
    targets
        .iter()
        .zip(&effective)
        .filter_map(|(target, effective)| {
            let after = edit_one(target, effective);
            (after != target.edits).then(|| (target.id.clone(), target.edits.clone(), after))
        })
        .collect()
}

/// A photo's `own` keywords after the shared ones changed from `shared` to
/// `typed`: those removed from the shared list go, the new ones are added.
fn merge_keywords(own: &[String], shared: &[String], typed: &[String]) -> Vec<String> {
    let listed =
        |list: &[String], keyword: &str| list.iter().any(|seen| same_keyword(seen, keyword));
    let mut keywords: Vec<String> = own
        .iter()
        .filter(|keyword| !listed(shared, keyword) || listed(typed, keyword))
        .cloned()
        .collect();
    for keyword in typed {
        if !listed(&keywords, keyword) {
            keywords.push(keyword.clone());
        }
    }
    keywords
}

/// The undo step's label, e.g. "Edit Title (3 Photos)".
pub fn step_label(field: EditField, photos: usize) -> String {
    match photos {
        1 => format!("Edit {}", field.label()),
        count => format!("Edit {} ({count} Photos)", field.label()),
    }
}

/// The keyword being typed at the end of a keyword list.
fn last_keyword(text: &str) -> &str {
    text.rsplit([',', ';', '\n'])
        .next()
        .unwrap_or_default()
        .trim()
}

/// Keywords from `known` that complete the last keyword typed in the
/// comma-separated `text`: those starting with it first, then those
/// containing it, leaving out the ones already listed.
pub fn keyword_suggestions(known: &[String], text: &str, limit: usize) -> Vec<String> {
    let typed = last_keyword(text);
    let listed = parse_keywords(text);
    let exclude = |keyword: &str| listed.iter().any(|seen| same_keyword(seen, keyword));
    matching(known, typed, &exclude, limit)
}

/// Keywords from `known` matching the search text, for the filter bar,
/// leaving out those already filtered on.
pub fn filter_suggestions(known: &[String], text: &str, chosen: &[String]) -> Vec<String> {
    let exclude = |keyword: &str| chosen.iter().any(|seen| same_keyword(seen, keyword));
    matching(known, text.trim(), &exclude, FILTER_SUGGESTIONS)
}

fn matching(
    known: &[String],
    typed: &str,
    exclude: &dyn Fn(&str) -> bool,
    limit: usize,
) -> Vec<String> {
    if typed.is_empty() {
        return Vec::new();
    }
    let typed = typed.to_lowercase();
    let lowered: Vec<(String, &String)> = known
        .iter()
        .filter(|keyword| !exclude(keyword))
        .map(|keyword| (keyword.to_lowercase(), keyword))
        .filter(|(lower, _)| *lower != typed)
        .collect();
    let starting = lowered
        .iter()
        .filter(|(lower, _)| lower.starts_with(&typed));
    let containing = lowered
        .iter()
        .filter(|(lower, _)| !lower.starts_with(&typed) && lower.contains(&typed));
    starting
        .chain(containing)
        .take(limit)
        .map(|(_, keyword)| (*keyword).clone())
        .collect()
}

/// `text` with its last keyword replaced by `keyword`, ready for the next.
pub fn complete_keyword(text: &str, keyword: &str) -> String {
    let head = text
        .rfind([',', ';', '\n'])
        .map_or("", |end| text[..=end].trim_end());
    if head.is_empty() {
        format!("{keyword}, ")
    } else {
        format!("{head} {keyword}, ")
    }
}

#[cfg(test)]
mod tests {
    use photo_metadata::{DescriptiveRecord, Location};

    use super::*;

    fn target(id: &str, file: Descriptive) -> Target {
        Target {
            id: PhotoId::from_catalog(id),
            file,
            edits: DescriptiveEdits::default(),
        }
    }

    fn with_keywords(keywords: &[&str]) -> Descriptive {
        Descriptive {
            keywords: keywords
                .iter()
                .map(|keyword| (*keyword).to_owned())
                .collect(),
            ..Descriptive::default()
        }
    }

    fn apply(targets: &mut [Target], field: EditField, text: &str) -> usize {
        let changes = edit(targets, field, text);
        for (id, _, after) in &changes {
            let target = targets.iter_mut().find(|target| target.id == *id).unwrap();
            target.edits = after.clone();
        }
        changes.len()
    }

    fn state(targets: &[Target], field: EditField) -> FieldState {
        field_states(targets)
            .into_iter()
            .find(|state| state.field == field)
            .unwrap()
    }

    #[test]
    fn one_photo_shows_and_edits_its_values() {
        let file = Descriptive {
            title: Some("Harbour".into()),
            creators: vec!["A".into(), "B".into()],
            location: Location {
                city: Some("Lisbon".into()),
                ..Location::default()
            },
            ..with_keywords(&["Street", "Tram"])
        };
        let mut targets = [target("a", file)];
        let states = field_states(&targets);
        assert_eq!(states.len(), EditField::ALL.len());
        assert_eq!(state(&targets, EditField::Title).value, "Harbour");
        assert_eq!(state(&targets, EditField::Creator).value, "A; B");
        assert_eq!(state(&targets, EditField::Keywords).value, "Street, Tram");
        assert!(states.iter().all(|state| !state.mixed));

        // The same value again, or the joined creators, change nothing.
        assert_eq!(apply(&mut targets, EditField::Title, " Harbour "), 0);
        assert_eq!(apply(&mut targets, EditField::Creator, "A; B"), 0);
        assert_eq!(apply(&mut targets, EditField::Keywords, "Street,Tram"), 0);

        assert_eq!(apply(&mut targets, EditField::Title, "Quay"), 1);
        assert_eq!(targets[0].edits.title.as_deref(), Some("Quay"));
        assert_eq!(apply(&mut targets, EditField::Keywords, "Tram, night"), 1);
        assert_eq!(state(&targets, EditField::Keywords).value, "Tram, night");
        // Typing the file's value back drops the edit.
        assert_eq!(apply(&mut targets, EditField::Title, "Harbour"), 1);
        assert_eq!(targets[0].edits.title, None);
        // Empty clears it.
        assert_eq!(apply(&mut targets, EditField::City, ""), 1);
        assert_eq!(state(&targets, EditField::City).value, "");
        assert_eq!(targets[0].edits.city.as_deref(), Some(""));
    }

    #[test]
    fn several_photos_show_mixed_values_and_edit_them_all() {
        let mut targets = [
            target(
                "a",
                Descriptive {
                    title: Some("One".into()),
                    copyright: Some("© T".into()),
                    ..with_keywords(&["Lisbon", "Street", "Tram"])
                },
            ),
            target(
                "b",
                Descriptive {
                    title: Some("Two".into()),
                    copyright: Some("© T".into()),
                    ..with_keywords(&["lisbon", "Night"])
                },
            ),
        ];
        let title = state(&targets, EditField::Title);
        assert!(title.mixed && title.value.is_empty());
        assert_eq!(title.placeholder(), "Mixed");
        let copyright = state(&targets, EditField::Copyright);
        assert!(!copyright.mixed);
        assert_eq!(copyright.value, "© T");
        let keywords = state(&targets, EditField::Keywords);
        assert!(keywords.mixed);
        assert_eq!(keywords.value, "Lisbon");
        assert_eq!(keywords.hint, "On some: Street, Tram, Night");

        // Committing a mixed field empty leaves it alone.
        assert_eq!(apply(&mut targets, EditField::Title, "  "), 0);
        assert_eq!(apply(&mut targets, EditField::Keywords, "Lisbon"), 0);

        // A keyword added to the shared ones goes to both; one removed
        // goes from both; the others stay.
        assert_eq!(
            apply(&mut targets, EditField::Keywords, "Lisbon, Portugal"),
            2
        );
        assert_eq!(
            targets[0].edits.apply(&targets[0].file).keywords,
            ["Lisbon", "Street", "Tram", "Portugal"]
        );
        assert_eq!(
            targets[1].edits.apply(&targets[1].file).keywords,
            ["lisbon", "Night", "Portugal"]
        );
        assert_eq!(apply(&mut targets, EditField::Keywords, "Portugal"), 2);
        assert_eq!(
            targets[1].edits.apply(&targets[1].file).keywords,
            ["Night", "Portugal"]
        );

        assert_eq!(apply(&mut targets, EditField::Title, "Both"), 2);
        let title = state(&targets, EditField::Title);
        assert!(!title.mixed);
        assert_eq!(title.value, "Both");
        assert_eq!(step_label(EditField::Title, 2), "Edit Title (2 Photos)");
        assert_eq!(step_label(EditField::Caption, 1), "Edit Caption");
    }

    #[test]
    fn a_target_comes_from_its_catalog_record() {
        let edits = DescriptiveEdits {
            title: Some("Edited".into()),
            ..DescriptiveEdits::default()
        };
        let photo_file = with_keywords(&["Street"]);
        let record = DescriptiveRecord::new(photo_file.clone(), edits.clone());
        let mut photo = crate::library::info::tests::photo(catalog_sqlite::IndexState::Indexed);
        photo.descriptive = Some(Box::new(record));
        let target = Target::of(&photo);
        assert_eq!((target.file, target.edits), (photo_file, edits));
        photo.descriptive = None;
        assert_eq!(Target::of(&photo).edits, DescriptiveEdits::default());
    }

    #[test]
    fn keywords_are_suggested_and_completed() {
        let known: Vec<String> = [
            "Lisbon",
            "Night",
            "Portugal",
            "Street",
            "Street art",
            "Tram",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            keyword_suggestions(&known, "Night, st", SUGGESTIONS),
            ["Street", "Street art"]
        );
        // Starting with it before containing it; listed ones left out.
        assert_eq!(
            keyword_suggestions(&known, "Street, t", SUGGESTIONS),
            ["Tram", "Night", "Portugal", "Street art"]
        );
        assert!(keyword_suggestions(&known, "Night, ", SUGGESTIONS).is_empty());
        assert_eq!(
            keyword_suggestions(&known, "night", SUGGESTIONS),
            Vec::<String>::new()
        );
        assert_eq!(
            filter_suggestions(&known, " str ", &["street".into()]),
            ["Street art"]
        );
        assert_eq!(complete_keyword("Night, st", "Street"), "Night, Street, ");
        assert_eq!(complete_keyword("st", "Street"), "Street, ");
        assert_eq!(complete_keyword("Night;  st", "Street"), "Night; Street, ");
    }
}
