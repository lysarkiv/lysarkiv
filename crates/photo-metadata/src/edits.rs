//! Catalog-side edits of descriptive metadata (#191, phase 2).
//!
//! [`DescriptiveEdits`] holds the user's overrides of a photo's descriptive
//! fields. They live in the catalog only and are never written into the
//! original: what the file says ([`Descriptive`]) stays as read, and the
//! effective value is the edit over it ([`DescriptiveEdits::apply`]). A
//! field without an edit shows the file's value; an edit to an empty text or
//! an empty keyword list clears the field.

use serde::{Deserialize, Serialize};

use crate::Descriptive;

/// The version of the [`DescriptiveEdits`] JSON document. A document with a
/// newer schema than this build knows decodes as absent.
pub const EDITS_SCHEMA: u32 = 1;

/// One editable descriptive field.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum EditField {
    Title,
    Caption,
    Keywords,
    Creator,
    Copyright,
    Sublocation,
    City,
    State,
    Country,
    CountryCode,
}

impl EditField {
    /// Every field, in the Info panel's order.
    pub const ALL: [Self; 10] = [
        Self::Title,
        Self::Caption,
        Self::Keywords,
        Self::Creator,
        Self::Copyright,
        Self::Sublocation,
        Self::City,
        Self::State,
        Self::Country,
        Self::CountryCode,
    ];

    /// The stable id commands and the UI use.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Caption => "caption",
            Self::Keywords => "keywords",
            Self::Creator => "creator",
            Self::Copyright => "copyright",
            Self::Sublocation => "sublocation",
            Self::City => "city",
            Self::State => "state",
            Self::Country => "country",
            Self::CountryCode => "country_code",
        }
    }

    /// The English label the Info panel shows.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Title => "Title",
            Self::Caption => "Caption",
            Self::Keywords => "Keywords",
            Self::Creator => "Creator",
            Self::Copyright => "Copyright",
            Self::Sublocation => "Sublocation",
            Self::City => "City",
            Self::State => "State",
            Self::Country => "Country",
            Self::CountryCode => "Country code",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|field| field.id() == id)
    }

    /// `descriptive`'s value of this field as one line of text: keywords
    /// and creators joined with `, ` and `; `.
    pub fn text(self, descriptive: &Descriptive) -> String {
        let location = &descriptive.location;
        let single = |value: &Option<String>| value.clone().unwrap_or_default();
        match self {
            Self::Title => single(&descriptive.title),
            Self::Caption => single(&descriptive.caption),
            Self::Keywords => descriptive.keywords.join(", "),
            Self::Creator => descriptive.creators.join("; "),
            Self::Copyright => single(&descriptive.copyright),
            Self::Sublocation => single(&location.sublocation),
            Self::City => single(&location.city),
            Self::State => single(&location.state),
            Self::Country => single(&location.country),
            Self::CountryCode => single(&location.country_code),
        }
    }
}

/// The catalog's overrides of a photo's descriptive metadata. `None` keeps
/// the file's value; `Some` replaces it, and an empty value clears it.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DescriptiveEdits {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keywords: Option<Vec<String>>,
    /// Replaces the file's creator list with this one entry.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub creator: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub copyright: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sublocation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub city: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub country_code: Option<String>,
}

#[derive(Deserialize)]
struct Document {
    schema: u32,
    edits: DescriptiveEdits,
}

#[derive(Serialize)]
struct DocumentRef<'a> {
    schema: u32,
    edits: &'a DescriptiveEdits,
}

impl DescriptiveEdits {
    /// Whether no field is overridden.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// `file` with every override applied.
    pub fn apply(&self, file: &Descriptive) -> Descriptive {
        fn text(edit: &Option<String>, value: &mut Option<String>) {
            if let Some(edit) = edit {
                *value = non_empty(edit);
            }
        }
        let mut out = file.clone();
        text(&self.title, &mut out.title);
        text(&self.caption, &mut out.caption);
        if let Some(keywords) = &self.keywords {
            out.keywords = normalize_keywords(keywords.iter().map(String::as_str));
        }
        if let Some(creator) = &self.creator {
            out.creators = non_empty(creator).into_iter().collect();
        }
        text(&self.copyright, &mut out.copyright);
        text(&self.sublocation, &mut out.location.sublocation);
        text(&self.city, &mut out.location.city);
        text(&self.state, &mut out.location.state);
        text(&self.country, &mut out.location.country);
        text(&self.country_code, &mut out.location.country_code);
        out
    }

    /// Whether `field` is overridden.
    pub fn has(&self, field: EditField) -> bool {
        match field {
            EditField::Keywords => self.keywords.is_some(),
            _ => self.text_slot(field).is_some_and(Option::is_some),
        }
    }

    /// Overrides a text field with `value` (trimmed; empty clears it). For
    /// [`EditField::Keywords`] the value is parsed as a comma-separated list.
    pub fn set_text(&mut self, field: EditField, value: &str) {
        match field {
            EditField::Keywords => self.keywords = Some(parse_keywords(value)),
            _ => {
                if let Some(slot) = self.text_slot_mut(field) {
                    *slot = Some(value.trim().to_owned());
                }
            }
        }
    }

    pub fn set_keywords(&mut self, keywords: Vec<String>) {
        self.keywords = Some(normalize_keywords(keywords.iter().map(String::as_str)));
    }

    /// Drops the override of `field`, so the file's value shows again.
    pub fn revert(&mut self, field: EditField) {
        match field {
            EditField::Keywords => self.keywords = None,
            _ => {
                if let Some(slot) = self.text_slot_mut(field) {
                    *slot = None;
                }
            }
        }
    }

    /// These edits without the overrides that merely restate `file`'s
    /// value, so editing a field back to what the file says stores nothing.
    pub fn normalized(mut self, file: &Descriptive) -> Self {
        for field in EditField::ALL {
            if self.has(field) {
                let mut without = self.clone();
                without.revert(field);
                if without.apply(file) == self.apply(file) {
                    self = without;
                }
            }
        }
        self
    }

    /// The catalog's JSON document.
    pub fn encode(&self) -> String {
        serde_json::to_string(&DocumentRef {
            schema: EDITS_SCHEMA,
            edits: self,
        })
        .unwrap_or_default()
    }

    /// Decodes [`Self::encode`]'s document; anything else, including a newer
    /// schema, is `None`.
    pub fn decode(json: &str) -> Option<Self> {
        let document: Document = serde_json::from_str(json).ok()?;
        (document.schema <= EDITS_SCHEMA).then_some(document.edits)
    }

    fn text_slot(&self, field: EditField) -> Option<&Option<String>> {
        Some(match field {
            EditField::Title => &self.title,
            EditField::Caption => &self.caption,
            EditField::Keywords => return None,
            EditField::Creator => &self.creator,
            EditField::Copyright => &self.copyright,
            EditField::Sublocation => &self.sublocation,
            EditField::City => &self.city,
            EditField::State => &self.state,
            EditField::Country => &self.country,
            EditField::CountryCode => &self.country_code,
        })
    }

    fn text_slot_mut(&mut self, field: EditField) -> Option<&mut Option<String>> {
        Some(match field {
            EditField::Title => &mut self.title,
            EditField::Caption => &mut self.caption,
            EditField::Keywords => return None,
            EditField::Creator => &mut self.creator,
            EditField::Copyright => &mut self.copyright,
            EditField::Sublocation => &mut self.sublocation,
            EditField::City => &mut self.city,
            EditField::State => &mut self.state,
            EditField::Country => &mut self.country,
            EditField::CountryCode => &mut self.country_code,
        })
    }
}

/// A photo's descriptive metadata as the catalog holds it: what the file
/// says, the user's edits, and the effective result.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DescriptiveRecord {
    file: Descriptive,
    edits: DescriptiveEdits,
    effective: Descriptive,
}

impl DescriptiveRecord {
    pub fn new(file: Descriptive, edits: DescriptiveEdits) -> Self {
        let effective = edits.apply(&file);
        Self {
            file,
            edits,
            effective,
        }
    }

    /// The original's own descriptive metadata (sidecar over embedded).
    pub fn file(&self) -> &Descriptive {
        &self.file
    }

    pub fn edits(&self) -> &DescriptiveEdits {
        &self.edits
    }

    /// What the Info panel shows, search matches and exports embed.
    pub fn effective(&self) -> &Descriptive {
        &self.effective
    }

    /// Replaces the effective keywords with the catalog's keyword tree's
    /// (#228): `keywords` are the names, `hierarchical` the `|`-separated
    /// paths. The file's own lists and the edits stay as they are.
    pub fn set_keywords(&mut self, keywords: Vec<String>, hierarchical: Vec<String>) {
        self.effective.keywords = keywords;
        self.effective.hierarchical_keywords = hierarchical;
    }

    /// Replaces the effective metadata with `effective`, newer than the
    /// record's own (a copy kept apart from it, as the desktop Library's
    /// rows keep theirs). The file's own and the edits stay as they are.
    pub fn set_effective(&mut self, effective: Descriptive) {
        self.effective = effective;
    }

    /// This record with other edits, keeping the effective keywords.
    pub fn with_edits(&self, edits: DescriptiveEdits) -> Self {
        let mut record = Self::new(self.file.clone(), edits);
        record.set_keywords(
            self.effective.keywords.clone(),
            self.effective.hierarchical_keywords.clone(),
        );
        record
    }
}

/// Splits a comma- or semicolon-separated keyword field.
pub fn parse_keywords(text: &str) -> Vec<String> {
    normalize_keywords(text.split([',', ';', '\n']))
}

/// Trims keywords, drops empty ones and later case-insensitive duplicates,
/// keeping the first spelling and the order.
pub fn normalize_keywords<'a>(keywords: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for keyword in keywords {
        let keyword = keyword.trim();
        if !keyword.is_empty() && !out.iter().any(|seen| same_keyword(seen, keyword)) {
            out.push(keyword.to_owned());
        }
    }
    out
}

/// Whether two keywords are the same, ignoring case.
pub fn same_keyword(left: &str, right: &str) -> bool {
    left.to_lowercase() == right.to_lowercase()
}

fn non_empty(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Location;

    fn file() -> Descriptive {
        Descriptive {
            title: Some("Harbour".into()),
            caption: Some("Morning light".into()),
            keywords: vec!["sea".into(), "boats".into()],
            creators: vec!["A. Person".into(), "B. Person".into()],
            copyright: Some("© A. Person".into()),
            location: Location {
                city: Some("Aarhus".into()),
                country: Some("Denmark".into()),
                ..Location::default()
            },
            rating: Some(3),
            ..Descriptive::default()
        }
    }

    #[test]
    fn no_edits_show_the_file() {
        assert_eq!(DescriptiveEdits::default().apply(&file()), file());
    }

    #[test]
    fn edits_override_and_clear_fields() {
        let mut edits = DescriptiveEdits::default();
        edits.set_text(EditField::Title, "  Quay  ");
        edits.set_text(EditField::Caption, "");
        edits.set_text(EditField::Keywords, "harbour, Sea, , sea; dusk");
        edits.set_text(EditField::Creator, "C. Person");
        edits.set_text(EditField::CountryCode, "DK");
        let effective = edits.apply(&file());
        assert_eq!(effective.title.as_deref(), Some("Quay"));
        assert_eq!(effective.caption, None);
        assert_eq!(effective.keywords, ["harbour", "Sea", "dusk"]);
        assert_eq!(effective.creators, ["C. Person"]);
        assert_eq!(effective.location.city.as_deref(), Some("Aarhus"));
        assert_eq!(effective.location.country_code.as_deref(), Some("DK"));
        assert_eq!(effective.rating, Some(3));
        assert!(edits.has(EditField::Caption));
        edits.revert(EditField::Caption);
        assert_eq!(
            edits.apply(&file()).caption.as_deref(),
            Some("Morning light")
        );
    }

    #[test]
    fn normalizing_drops_edits_that_restate_the_file() {
        let mut edits = DescriptiveEdits::default();
        edits.set_text(EditField::Title, "Harbour");
        edits.set_text(EditField::Keywords, "sea, boats");
        edits.set_text(EditField::City, "Odense");
        let normalized = edits.normalized(&file());
        assert_eq!(normalized.title, None);
        assert_eq!(normalized.keywords, None);
        assert_eq!(normalized.city.as_deref(), Some("Odense"));
    }

    #[test]
    fn documents_round_trip_and_newer_schemas_are_absent() {
        let mut edits = DescriptiveEdits::default();
        edits.set_text(EditField::Title, "Æblehøst");
        edits.set_keywords(vec!["a".into(), "b".into()]);
        let json = edits.encode();
        assert!(!json.contains("caption"), "{json}");
        assert_eq!(DescriptiveEdits::decode(&json), Some(edits));
        assert_eq!(
            DescriptiveEdits::decode(r#"{"schema":99,"edits":{"title":"x"}}"#),
            None
        );
        assert_eq!(DescriptiveEdits::decode("not json"), None);
    }

    #[test]
    fn fields_have_stable_ids_and_text() {
        for field in EditField::ALL {
            assert_eq!(EditField::from_id(field.id()), Some(field));
        }
        assert_eq!(EditField::Keywords.text(&file()), "sea, boats");
        assert_eq!(EditField::Creator.text(&file()), "A. Person; B. Person");
        let record = DescriptiveRecord::new(file(), DescriptiveEdits::default());
        assert_eq!(record.effective(), record.file());
    }
}
