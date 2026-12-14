//! Smart collections (#228 step 5): rules stored as versioned JSON in
//! `collections.rules_json`, translated to one SQL condition each time a
//! smart collection is shown or counted. Membership is never stored, so it
//! is never out of date.
//!
//! The JSON is this app's own format:
//!
//! ```json
//! {"version": 1, "match": "all", "rules": [
//!     {"field": "rating", "op": "gte", "value": 5},
//!     {"field": "capture_date", "op": "in_last", "value": 12, "unit": "months"},
//!     {"match": "any", "rules": [
//!         {"field": "keyword", "op": "has", "value": 12},
//!         {"field": "keyword", "op": "has", "value": 14}]}]}
//! ```
//!
//! Groups nest one level. Rules naming catalog items (keywords,
//! collections, folders, volumes) hold their ids, so a rename does not
//! break them; an item deleted since matches no photo.

use std::collections::{HashMap, HashSet};

use rusqlite::types::ToSql;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use serde_json::{Map, Value, json};

use crate::collections::{CollectionId, CollectionKind};
use crate::keywords::{KeywordId, KeywordTree, nfc, read_tree};
use crate::library::{AVAILABILITY_SQL, Library, LibraryPhoto, PhotoFilter};
use crate::versions::Version;
use crate::volumes::relative_subtree_bounds;
use crate::{CatalogError, PhotoId};

/// The rules format this build writes and reads.
pub const RULES_VERSION: u64 = 1;

/// Every photo, with what smart rules read: the photo, its folder and
/// volume, its metadata and its descriptive edits.
pub(crate) const SMART_FROM: &str = "photos p
    JOIN folders f ON f.id = p.folder_id
    JOIN volumes v ON v.id = f.volume_id
    LEFT JOIN photo_metadata m ON m.photo_id = p.id
    LEFT JOIN photo_descriptive_edits e ON e.photo_id = p.id";

/// [`SMART_FROM`] without the folder and volume, for counts of rules that
/// do not read them: their joins make SQLite walk the photos in folder
/// order with a lookup of each row, several times slower at 100,000
/// photos when the metadata is read too. (The left joins cost nothing
/// when unused: SQLite leaves them out.)
const SMART_FROM_PHOTOS: &str = "photos p
    LEFT JOIN photo_metadata m ON m.photo_id = p.id
    LEFT JOIN photo_descriptive_edits e ON e.photo_id = p.id";

/// A compiled condition over [`SMART_FROM`]'s aliases, with its values.
pub(crate) struct Condition {
    pub(crate) sql: String,
    pub(crate) values: Vec<Box<dyn ToSql>>,
    /// Whether it reads `f` (folders) or `v` (volumes).
    place: bool,
}

/// What a version-level rule (#320 step 3) reads: one version of `p`,
/// aliased `ver`. A photo matches when one of its versions meets every
/// version-level rule together with the photo's own.
fn per_version(sql: String, version: bool) -> String {
    if version {
        format!("EXISTS (SELECT 1 FROM versions ver WHERE ver.photo_id = p.id AND ({sql}))")
    } else {
        sql
    }
}

impl Condition {
    /// The `FROM` clause it needs for a count or a list of ids.
    fn from(&self) -> &'static str {
        if self.place {
            SMART_FROM
        } else {
            SMART_FROM_PHOTOS
        }
    }

    /// The condition for the grid's row query (`PHOTO_COLUMNS`, which
    /// joins the folder and volume): the matching ids first, found
    /// without them, then only their rows. Several times faster for
    /// metadata rules on a large catalog.
    pub(crate) fn rows_sql(&self) -> String {
        if self.place {
            self.sql.clone()
        } else {
            format!(
                "p.id IN (SELECT p.id FROM {SMART_FROM_PHOTOS} WHERE {})",
                self.sql
            )
        }
    }
}

/// How a list of rules combines.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum RuleMatch {
    #[default]
    All,
    Any,
}

impl RuleMatch {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Any => "any",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "all" => Some(Self::All),
            "any" => Some(Self::Any),
            _ => None,
        }
    }
}

macro_rules! named_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident => $text:literal, $label:literal;)* }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
        pub enum $name {
            $($variant,)*
        }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant,)*];

            /// The name the rules JSON and the commands use.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text,)*
                }
            }

            /// What the editor shows.
            pub const fn label(self) -> &'static str {
                match self {
                    $(Self::$variant => $label,)*
                }
            }

            pub fn parse(value: &str) -> Option<Self> {
                match value {
                    $($text => Some(Self::$variant),)*
                    _ => None,
                }
            }
        }
    };
}

named_enum!(
    /// What a rule looks at.
    RuleField {
        Flag => "flag", "Flag";
        Rating => "rating", "Rating";
        Label => "label", "Colour label";
        Reviewed => "reviewed", "Reviewed";
        Keyword => "keyword", "Keyword";
        Collection => "collection", "Collection";
        Folder => "folder", "Folder";
        Volume => "volume", "Volume";
        Availability => "availability", "Availability";
        CaptureDate => "capture_date", "Capture date";
        Camera => "camera", "Camera";
        Lens => "lens", "Lens";
        Format => "format", "Format";
        Iso => "iso", "ISO";
        FocalLength => "focal_length", "Focal length";
        Aperture => "aperture", "Aperture";
        Shutter => "shutter", "Shutter speed";
        FileName => "file_name", "File name";
        Title => "title", "Title";
        Caption => "caption", "Caption";
        Creator => "creator", "Creator";
        Copyright => "copyright", "Copyright";
        City => "city", "City";
        Country => "country", "Country";
        HasLocation => "has_location", "Has location";
        Develop => "develop", "Develop settings (per version)";
        VersionName => "version_name", "Version name (per version)";
        HasVersions => "has_versions", "Has versions";
        Lightroom => "lightroom", "Lightroom link";
    }
);

named_enum!(
    /// How a rule compares.
    RuleOp {
        Is => "is", "is";
        IsNot => "is_not", "is not";
        AnyOf => "any_of", "is any of";
        Gte => "gte", "is at least";
        Lte => "lte", "is at most";
        Eq => "eq", "is";
        Ne => "ne", "is not";
        Between => "between", "is between";
        Has => "has", "has";
        HasNot => "has_not", "has not";
        None => "none", "has none";
        Any => "any", "has any";
        Contains => "contains", "contains";
        ContainsAll => "contains_all", "contains all of";
        NotContains => "not_contains", "does not contain";
        StartsWith => "starts_with", "starts with";
        EndsWith => "ends_with", "ends with";
        Empty => "empty", "is empty";
        NotEmpty => "not_empty", "is not empty";
        In => "in", "is in";
        NotIn => "not_in", "is not in";
        On => "on", "is on";
        NotOn => "not_on", "is not on";
        Before => "before", "is before";
        After => "after", "is after";
        InLast => "in_last", "is in the last";
        NotInLast => "not_in_last", "is not in the last";
        From => "from", "from the catalog";
    }
);

named_enum!(
    /// The unit of "in the last N …".
    DateUnit {
        Days => "days", "days";
        Weeks => "weeks", "weeks";
        Months => "months", "months";
        Years => "years", "years";
    }
);

/// The operators of the text fields.
const TEXT_OPS: &[RuleOp] = &[
    RuleOp::Contains,
    RuleOp::ContainsAll,
    RuleOp::NotContains,
    RuleOp::StartsWith,
    RuleOp::EndsWith,
    RuleOp::Is,
    RuleOp::IsNot,
    RuleOp::Empty,
    RuleOp::NotEmpty,
];

const NUMBER_OPS: &[RuleOp] = &[RuleOp::Gte, RuleOp::Lte, RuleOp::Eq, RuleOp::Between];

/// Flag values, as the rules name them.
pub const FLAG_VALUES: [&str; 3] = ["picked", "unflagged", "rejected"];
/// Colour label values, in the catalog's order (0 is none).
pub const LABEL_VALUES: [&str; 6] = ["none", "red", "yellow", "green", "blue", "purple"];
pub const AVAILABILITY_VALUES: [&str; 3] = ["online", "offline", "missing"];

impl RuleField {
    /// The operators this field takes, the editor's default first.
    pub fn ops(self) -> &'static [RuleOp] {
        match self {
            Self::Flag | Self::Availability | Self::Format => &[RuleOp::Is, RuleOp::IsNot],
            Self::Rating => &[RuleOp::Gte, RuleOp::Lte, RuleOp::Eq, RuleOp::Ne],
            Self::Label => &[RuleOp::Is, RuleOp::IsNot, RuleOp::AnyOf],
            Self::Reviewed | Self::Develop | Self::HasVersions | Self::HasLocation => &[RuleOp::Is],
            Self::Keyword => &[
                RuleOp::Has,
                RuleOp::HasNot,
                RuleOp::None,
                RuleOp::Any,
                RuleOp::Contains,
                RuleOp::ContainsAll,
                RuleOp::NotContains,
                RuleOp::StartsWith,
            ],
            Self::Collection | Self::Folder => &[RuleOp::In, RuleOp::NotIn],
            Self::Volume => &[RuleOp::On, RuleOp::NotOn],
            Self::CaptureDate => &[
                RuleOp::InLast,
                RuleOp::NotInLast,
                RuleOp::Before,
                RuleOp::After,
                RuleOp::On,
                RuleOp::Between,
            ],
            Self::Camera
            | Self::Lens
            | Self::FileName
            | Self::Title
            | Self::Caption
            | Self::Creator
            | Self::Copyright
            | Self::City
            | Self::Country
            | Self::VersionName => TEXT_OPS,
            Self::Iso | Self::FocalLength | Self::Aperture | Self::Shutter => NUMBER_OPS,
            Self::Lightroom => &[RuleOp::From, RuleOp::Any, RuleOp::None],
        }
    }
}

impl RuleOp {
    /// How many values the operator takes: none, one, or two (between).
    pub const fn values(self) -> usize {
        match self {
            Self::None | Self::Any | Self::Empty | Self::NotEmpty => 0,
            Self::Between => 2,
            _ => 1,
        }
    }

    /// The label for `field`: a few read differently there.
    pub const fn label_for(self, field: RuleField) -> &'static str {
        match (field, self) {
            (RuleField::Lightroom, Self::Any) => "from any catalog",
            (RuleField::Lightroom, Self::None) => "none",
            (RuleField::Keyword, Self::Contains) => "name contains",
            (RuleField::Keyword, Self::ContainsAll) => "names contain all of",
            (RuleField::Keyword, Self::NotContains) => "no name contains",
            (RuleField::Keyword, Self::StartsWith) => "name starts with",
            _ => self.label(),
        }
    }
}

/// One rule: a field, an operator and its values, as the JSON has them.
#[derive(Clone, Debug, PartialEq)]
pub struct CollectionRule {
    pub field: RuleField,
    pub op: RuleOp,
    pub value: Value,
    /// The second value of `between`.
    pub value2: Value,
    /// The unit of `in_last` and `not_in_last`.
    pub unit: Option<DateUnit>,
}

impl CollectionRule {
    pub fn new(field: RuleField, op: RuleOp, value: Value) -> Self {
        Self {
            field,
            op,
            value,
            value2: Value::Null,
            unit: None,
        }
    }

    fn to_value(&self) -> Value {
        let mut object = Map::new();
        object.insert("field".into(), self.field.as_str().into());
        object.insert("op".into(), self.op.as_str().into());
        if !self.value.is_null() {
            object.insert("value".into(), self.value.clone());
        }
        if !self.value2.is_null() {
            object.insert("value2".into(), self.value2.clone());
        }
        if let Some(unit) = self.unit {
            object.insert("unit".into(), unit.as_str().into());
        }
        Value::Object(object)
    }

    fn from_value(value: &Value) -> Result<Self, String> {
        let object = value
            .as_object()
            .ok_or_else(|| format!("a rule is an object, not {value}"))?;
        let field = object
            .get("field")
            .and_then(Value::as_str)
            .ok_or("a rule needs a `field`")?;
        let field = RuleField::parse(field).ok_or_else(|| {
            format!(
                "unknown field `{field}`; one of {}",
                names(RuleField::ALL.iter().map(|field| field.as_str()))
            )
        })?;
        let op = object
            .get("op")
            .and_then(Value::as_str)
            .ok_or("a rule needs an `op`")?;
        let op = RuleOp::parse(op)
            .filter(|op| field.ops().contains(op))
            .ok_or_else(|| {
                format!(
                    "`{}` takes the op {}, not `{op}`",
                    field.as_str(),
                    names(field.ops().iter().map(|op| op.as_str()))
                )
            })?;
        let unit = match object.get("unit") {
            None | Some(Value::Null) => None,
            Some(unit) => Some(
                unit.as_str()
                    .and_then(DateUnit::parse)
                    .ok_or("`unit` is days, weeks, months or years")?,
            ),
        };
        let rule = Self {
            field,
            op,
            value: object.get("value").cloned().unwrap_or(Value::Null),
            value2: object.get("value2").cloned().unwrap_or(Value::Null),
            unit: unit
                .or((matches!(op, RuleOp::InLast | RuleOp::NotInLast)).then_some(DateUnit::Months)),
        };
        rule.check()
            .map_err(|error| format!("{} {}: {error}", field.as_str(), op.as_str()))?;
        Ok(rule)
    }

    /// Checks the values' shapes (not whether named items exist).
    fn check(&self) -> Result<(), String> {
        let value = &self.value;
        if self.op.values() == 0 {
            return Ok(());
        }
        match self.field {
            RuleField::Flag => one_of(value, &FLAG_VALUES),
            RuleField::Availability => one_of(value, &AVAILABILITY_VALUES),
            RuleField::Rating => integer_in(value, 0, 5).map(drop),
            RuleField::Label if self.op == RuleOp::AnyOf => {
                let labels = list(value);
                if labels.is_empty() {
                    return Err("`value` lists one or more labels".into());
                }
                labels
                    .iter()
                    .try_for_each(|label| one_of(label, &LABEL_VALUES))
            }
            RuleField::Label => one_of(value, &LABEL_VALUES),
            RuleField::Reviewed
            | RuleField::Develop
            | RuleField::HasVersions
            | RuleField::HasLocation => value
                .is_boolean()
                .then_some(())
                .ok_or_else(|| "`value` is true or false".to_owned()),
            RuleField::Keyword if matches!(self.op, RuleOp::Has | RuleOp::HasNot) => {
                if value.as_i64().is_some_and(|id| id > 0)
                    || value.as_str().is_some_and(|path| !path.trim().is_empty())
                {
                    Ok(())
                } else {
                    Err("`value` is a keyword's id or path".into())
                }
            }
            RuleField::Collection | RuleField::Volume => integer_in(value, 1, i64::MAX).map(drop),
            RuleField::Folder => {
                let volume = value.get("volume").and_then(Value::as_i64);
                let path = value.get("path").and_then(Value::as_str);
                if volume.is_some() && path.is_some() {
                    Ok(())
                } else {
                    Err("`value` is {\"volume\": id, \"path\": \"relative/path\"}".into())
                }
            }
            RuleField::CaptureDate => match self.op {
                RuleOp::InLast | RuleOp::NotInLast => integer_in(value, 1, 100_000).map(drop),
                RuleOp::Between => {
                    date(value)?;
                    date(&self.value2)?;
                    Ok(())
                }
                _ => date(value).map(drop),
            },
            RuleField::Iso | RuleField::FocalLength | RuleField::Aperture | RuleField::Shutter => {
                number(value)?;
                if self.op == RuleOp::Between {
                    number(&self.value2)?;
                }
                Ok(())
            }
            RuleField::Keyword
            | RuleField::Camera
            | RuleField::Lens
            | RuleField::Format
            | RuleField::FileName
            | RuleField::Title
            | RuleField::Caption
            | RuleField::Creator
            | RuleField::Copyright
            | RuleField::City
            | RuleField::Country
            | RuleField::VersionName
            | RuleField::Lightroom => value
                .as_str()
                .is_some_and(|text| !text.trim().is_empty())
                .then_some(())
                .ok_or_else(|| "`value` is some text".to_owned()),
        }
    }
}

/// An entry of the top-level list: a rule, or a group of rules with its
/// own match.
#[derive(Clone, Debug, PartialEq)]
pub enum RuleEntry {
    Rule(CollectionRule),
    Group {
        matching: RuleMatch,
        rules: Vec<CollectionRule>,
    },
}

/// A smart collection's rules.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CollectionRules {
    pub matching: RuleMatch,
    pub entries: Vec<RuleEntry>,
}

impl CollectionRules {
    /// One rule, matching all.
    pub fn one(rule: CollectionRule) -> Self {
        Self {
            matching: RuleMatch::All,
            entries: vec![RuleEntry::Rule(rule)],
        }
    }

    /// Reads rules JSON, saying what is wrong with it for the user.
    pub fn from_value(value: &Value) -> Result<Self, String> {
        let object = value
            .as_object()
            .ok_or("rules are an object with `match` and `rules`")?;
        if let Some(version) = object.get("version")
            && version
                .as_u64()
                .is_none_or(|version| version > RULES_VERSION)
        {
            return Err(format!(
                "these rules are version {version}; this build reads version {RULES_VERSION}"
            ));
        }
        let matching = match_of(object)?;
        let rules = object
            .get("rules")
            .map(|rules| {
                rules
                    .as_array()
                    .cloned()
                    .ok_or("`rules` is a list".to_owned())
            })
            .transpose()?
            .unwrap_or_default();
        let mut entries = Vec::with_capacity(rules.len());
        for entry in &rules {
            if let Some(group) = entry
                .as_object()
                .filter(|group| group.contains_key("rules"))
            {
                let matching = match_of(group)?;
                let inner = group
                    .get("rules")
                    .and_then(Value::as_array)
                    .ok_or("a group's `rules` is a list")?;
                let rules = inner
                    .iter()
                    .map(|rule| {
                        if rule.get("rules").is_some() {
                            Err("groups nest one level only".to_owned())
                        } else {
                            CollectionRule::from_value(rule)
                        }
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                entries.push(RuleEntry::Group { matching, rules });
            } else {
                entries.push(RuleEntry::Rule(CollectionRule::from_value(entry)?));
            }
        }
        Ok(Self { matching, entries })
    }

    pub fn parse(json: &str) -> Result<Self, String> {
        let value: Value =
            serde_json::from_str(json).map_err(|error| format!("rules are not JSON: {error}"))?;
        Self::from_value(&value)
    }

    pub fn to_value(&self) -> Value {
        let entries: Vec<Value> = self
            .entries
            .iter()
            .map(|entry| match entry {
                RuleEntry::Rule(rule) => rule.to_value(),
                RuleEntry::Group { matching, rules } => json!({
                    "match": matching.as_str(),
                    "rules": rules.iter().map(CollectionRule::to_value).collect::<Vec<_>>(),
                }),
            })
            .collect();
        json!({
            "version": RULES_VERSION,
            "match": self.matching.as_str(),
            "rules": entries,
        })
    }

    pub fn encode(&self) -> String {
        self.to_value().to_string()
    }

    /// Every rule, those in groups included.
    pub fn rules(&self) -> impl Iterator<Item = &CollectionRule> {
        self.entries.iter().flat_map(|entry| match entry {
            RuleEntry::Rule(rule) => std::slice::from_ref(rule).iter(),
            RuleEntry::Group { rules, .. } => rules.iter(),
        })
    }

    fn rules_mut(&mut self) -> impl Iterator<Item = &mut CollectionRule> {
        self.entries.iter_mut().flat_map(|entry| match entry {
            RuleEntry::Rule(rule) => std::slice::from_mut(rule).iter_mut(),
            RuleEntry::Group { rules, .. } => rules.iter_mut(),
        })
    }
}

fn match_of(object: &Map<String, Value>) -> Result<RuleMatch, String> {
    match object.get("match") {
        None | Some(Value::Null) => Ok(RuleMatch::All),
        Some(value) => value
            .as_str()
            .and_then(RuleMatch::parse)
            .ok_or_else(|| "`match` is all or any".to_owned()),
    }
}

fn names<'a>(names: impl Iterator<Item = &'a str>) -> String {
    names.collect::<Vec<_>>().join(", ")
}

fn one_of(value: &Value, values: &[&str]) -> Result<(), String> {
    value
        .as_str()
        .filter(|value| values.contains(value))
        .map(drop)
        .ok_or_else(|| format!("`value` is one of {}", values.join(", ")))
}

fn integer_in(value: &Value, min: i64, max: i64) -> Result<i64, String> {
    value
        .as_i64()
        .filter(|value| (min..=max).contains(value))
        .ok_or_else(|| format!("`value` is a whole number from {min}"))
}

fn number(value: &Value) -> Result<f64, String> {
    value
        .as_f64()
        .filter(|value| value.is_finite() && *value >= 0.0)
        .ok_or_else(|| "values are numbers".to_owned())
}

/// A `YYYY-MM-DD` date.
fn date(value: &Value) -> Result<&str, String> {
    value
        .as_str()
        .filter(|text| is_date(text))
        .ok_or_else(|| "dates are written YYYY-MM-DD".to_owned())
}

/// Whether `text` is a real `YYYY-MM-DD` date.
pub fn is_date(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !text
            .bytes()
            .enumerate()
            .all(|(at, byte)| at == 4 || at == 7 || byte.is_ascii_digit())
    {
        return false;
    }
    let year: u32 = text[..4].parse().unwrap_or(0);
    let month: u32 = text[5..7].parse().unwrap_or(0);
    let day: u32 = text[8..].parse().unwrap_or(0);
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    year > 0 && (1..=days).contains(&day)
}

/// The values a list rule holds: an array, or one value.
fn list(value: &Value) -> Vec<&Value> {
    match value {
        Value::Array(values) => values.iter().collect(),
        Value::Null => Vec::new(),
        other => vec![other],
    }
}

/// Unicode case folding as the `pwl_fold` SQL function does it: NFC and
/// lower case, so `Ærø`, `ærø` and a decomposed `ærø` compare equal.
pub fn fold(text: &str) -> String {
    nfc(text).to_lowercase()
}

/// Registers `pwl_fold` on a connection.
pub(crate) fn register_functions(connection: &Connection) -> rusqlite::Result<()> {
    use rusqlite::functions::FunctionFlags;
    connection.create_scalar_function(
        "pwl_fold",
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |context| {
            let text = context.get_raw(0);
            Ok(match text {
                rusqlite::types::ValueRef::Text(bytes) => {
                    let text = String::from_utf8_lossy(bytes);
                    if text.is_ascii() {
                        text.to_ascii_lowercase()
                    } else {
                        fold(&text)
                    }
                }
                _ => String::new(),
            })
        },
    )
}

/// Translates rules into one SQL condition over [`SMART_FROM`]'s aliases.
struct Compiler<'a> {
    connection: &'a Connection,
    /// Saving: a named item that does not exist is an error. Showing or
    /// counting: it matches no photo.
    strict: bool,
    tree: Option<KeywordTree>,
    /// The smart collections being expanded, against cycles.
    visiting: Vec<i64>,
    values: Vec<Box<dyn ToSql>>,
    /// Whether the condition reads `f` or `v`.
    place: bool,
    /// Whether it reads `ver`, a version of the photo.
    version: bool,
}

impl<'a> Compiler<'a> {
    fn new(connection: &'a Connection, strict: bool, values: Vec<Box<dyn ToSql>>) -> Self {
        Self {
            connection,
            strict,
            tree: None,
            visiting: Vec::new(),
            values,
            place: false,
            version: false,
        }
    }

    fn bind(&mut self, value: impl ToSql + 'static) -> String {
        self.values.push(Box::new(value));
        format!("?{}", self.values.len())
    }

    fn tree(&mut self) -> Result<&KeywordTree, CatalogError> {
        if self.tree.is_none() {
            self.tree = Some(read_tree(self.connection)?);
        }
        Ok(self.tree.as_ref().expect("read above"))
    }

    fn rules(&mut self, rules: &CollectionRules) -> Result<String, CatalogError> {
        let mut parts = Vec::with_capacity(rules.entries.len());
        for entry in &rules.entries {
            parts.push(match entry {
                RuleEntry::Rule(rule) => self.rule(rule)?,
                RuleEntry::Group { matching, rules } => {
                    let mut inner = Vec::with_capacity(rules.len());
                    for rule in rules {
                        inner.push(self.rule(rule)?);
                    }
                    combine(*matching, inner)
                }
            });
        }
        Ok(combine(rules.matching, parts))
    }

    fn missing(&self, what: String) -> Result<String, CatalogError> {
        if self.strict {
            Err(CatalogError::InvalidRules(what))
        } else {
            Ok("0".to_owned())
        }
    }

    fn rule(&mut self, rule: &CollectionRule) -> Result<String, CatalogError> {
        let negate = |sql: String, not: bool| if not { format!("NOT {sql}") } else { sql };
        let value = &rule.value;
        Ok(match rule.field {
            RuleField::Flag => {
                let flag = match value.as_str() {
                    Some("picked") => 1,
                    Some("rejected") => -1,
                    _ => 0,
                };
                let op = if rule.op == RuleOp::Is { "=" } else { "!=" };
                format!("p.flag {op} {flag}")
            }
            RuleField::Rating => {
                let rating = value.as_i64().unwrap_or(0);
                let op = match rule.op {
                    RuleOp::Gte => ">=",
                    RuleOp::Lte => "<=",
                    RuleOp::Ne => "!=",
                    _ => "=",
                };
                format!("p.rating {op} {rating}")
            }
            RuleField::Label => {
                let label = |value: &Value| {
                    LABEL_VALUES
                        .iter()
                        .position(|label| Some(*label) == value.as_str())
                        .unwrap_or(0)
                };
                match rule.op {
                    RuleOp::AnyOf => format!(
                        "p.color_label IN ({})",
                        list(value)
                            .into_iter()
                            .map(|value| label(value).to_string())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    RuleOp::IsNot => format!("p.color_label != {}", label(value)),
                    _ => format!("p.color_label = {}", label(value)),
                }
            }
            RuleField::Reviewed => {
                if value.as_bool().unwrap_or(true) {
                    "p.culled_unix_ms IS NOT NULL".to_owned()
                } else {
                    "p.culled_unix_ms IS NULL".to_owned()
                }
            }
            RuleField::Develop => {
                self.version = true;
                let exists = "EXISTS (SELECT 1 FROM develop_state d WHERE d.version_id = ver.id)";
                negate(exists.to_owned(), !value.as_bool().unwrap_or(true))
            }
            RuleField::VersionName => {
                self.version = true;
                self.text("ver.name", rule)
            }
            RuleField::HasVersions => negate(
                "(SELECT COUNT(*) FROM versions hv WHERE hv.photo_id = p.id) > 1".to_owned(),
                !value.as_bool().unwrap_or(true),
            ),
            RuleField::Keyword => self.keyword(rule)?,
            RuleField::Collection => {
                let id = value.as_i64().unwrap_or(0);
                let sql = self.collection(id)?;
                negate(sql, rule.op == RuleOp::NotIn)
            }
            RuleField::Folder => {
                self.place = true;
                let volume = value.get("volume").and_then(Value::as_i64).unwrap_or(0);
                let path = value
                    .get("path")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim_matches('/')
                    .to_owned();
                let (low, high) = relative_subtree_bounds(&path);
                // A path without its own folder row (an intermediate tree
                // folder) only counts when it lies inside a catalogued root,
                // so ancestors of a root stay unknown.
                let known: bool = self.connection.query_row(
                    "SELECT CASE WHEN ?2 = ''
                         THEN EXISTS (SELECT 1 FROM volumes WHERE id = ?1)
                         ELSE EXISTS (SELECT 1 FROM folders WHERE volume_id = ?1
                                 AND relative_path = ?2)
                             OR EXISTS (SELECT 1 FROM library_roots WHERE volume_id = ?1
                                 AND relative_path = ?2)
                             OR (EXISTS (SELECT 1 FROM library_roots WHERE volume_id = ?1
                                     AND (relative_path = ''
                                         OR substr(?2, 1, length(relative_path) + 1)
                                             = relative_path || '/'))
                                 AND EXISTS (SELECT 1 FROM folders WHERE volume_id = ?1
                                     AND relative_path >= ?3 AND relative_path < ?4)) END",
                    params![volume, path, low, high],
                    |row| row.get(0),
                )?;
                let sql = if !known {
                    self.missing(format!("there is no folder {path} on volume {volume}"))?
                } else if path.is_empty() {
                    format!("f.volume_id = {volume}")
                } else {
                    let (path, low, high) = (self.bind(path), self.bind(low), self.bind(high));
                    format!(
                        "(f.volume_id = {volume} AND (f.relative_path = {path}
                             OR (f.relative_path >= {low} AND f.relative_path < {high})))"
                    )
                };
                negate(sql, rule.op == RuleOp::NotIn)
            }
            RuleField::Volume => {
                self.place = true;
                let volume = value.as_i64().unwrap_or(0);
                let known: bool = self.connection.query_row(
                    "SELECT EXISTS (SELECT 1 FROM volumes WHERE id = ?1)",
                    [volume],
                    |row| row.get(0),
                )?;
                if !known {
                    let sql = self.missing(format!("there is no volume {volume}"))?;
                    negate(sql, rule.op == RuleOp::NotOn)
                } else {
                    let op = if rule.op == RuleOp::On { "=" } else { "!=" };
                    format!("f.volume_id {op} {volume}")
                }
            }
            RuleField::Availability => {
                self.place = true;
                let availability = self.bind(value.as_str().unwrap_or("online").to_owned());
                let op = if rule.op == RuleOp::Is { "=" } else { "!=" };
                format!("{AVAILABILITY_SQL} {op} {availability}")
            }
            RuleField::CaptureDate => self.capture_date(rule),
            RuleField::Format => {
                let format = value.as_str().unwrap_or("").trim().to_lowercase();
                let format = format.trim_start_matches('.');
                let sql = if format == "raw" {
                    format!(
                        "p.format IN ({})",
                        // Lightroom's "Raw" file type: every format the app
                        // accepts (#275).
                        photo_metadata::formats::raw_extensions()
                            .map(|format| format!("'{format}'"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                } else {
                    let format = self.bind(format.to_owned());
                    format!("p.format = {format}")
                };
                negate(sql, rule.op == RuleOp::IsNot)
            }
            RuleField::Iso => self.number("m.iso", rule),
            RuleField::FocalLength => self.number("m.focal_length_mm", rule),
            RuleField::Aperture => self.number("m.f_number", rule),
            RuleField::Shutter => self.number(
                "(CAST(m.exposure_time_num AS REAL) / NULLIF(m.exposure_time_den, 0))",
                rule,
            ),
            RuleField::Camera => self.text(
                "TRIM(IFNULL(m.make, '') || ' ' || IFNULL(m.model, ''))",
                rule,
            ),
            RuleField::Lens => self.text("m.lens", rule),
            RuleField::FileName => self.text("p.file_name", rule),
            RuleField::Title => self.text(&descriptive("title"), rule),
            RuleField::Caption => self.text(&descriptive("caption"), rule),
            RuleField::Creator => self.creator(rule),
            RuleField::Copyright => self.text(&descriptive("copyright"), rule),
            RuleField::City => self.text(&location("city"), rule),
            RuleField::Country => self.text(&location("country"), rule),
            RuleField::HasLocation => negate(has_location(), !value.as_bool().unwrap_or(true)),
            RuleField::Lightroom => match rule.op {
                RuleOp::From => {
                    let catalog = self.bind(value.as_str().unwrap_or("").to_owned());
                    format!(
                        "EXISTS (SELECT 1 FROM lightroom_links l WHERE l.photo_id = p.id
                             AND l.catalog_path = {catalog})"
                    )
                }
                op => negate(
                    "EXISTS (SELECT 1 FROM lightroom_links l WHERE l.photo_id = p.id)".to_owned(),
                    op == RuleOp::None,
                ),
            },
        })
    }

    fn keyword(&mut self, rule: &CollectionRule) -> Result<String, CatalogError> {
        let any = "EXISTS (SELECT 1 FROM photo_keywords pk WHERE pk.photo_id = p.id)";
        let within = |ids: &[KeywordId]| {
            if ids.is_empty() {
                "0".to_owned()
            } else {
                format!(
                    "p.id IN (SELECT photo_id FROM photo_keywords WHERE keyword_id IN ({}))",
                    ids.iter()
                        .map(|id| id.value().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        };
        let words = |value: &Value| -> Vec<String> {
            fold(value.as_str().unwrap_or(""))
                .split_whitespace()
                .map(str::to_owned)
                .collect()
        };
        Ok(match rule.op {
            RuleOp::Any => any.to_owned(),
            RuleOp::None => format!("NOT {any}"),
            RuleOp::Has | RuleOp::HasNot => {
                let strict = self.strict;
                let tree = self.tree()?;
                let id = match keyword_value(tree, &rule.value) {
                    Ok(id) => Some(id),
                    Err(error) if strict => return Err(CatalogError::InvalidRules(error)),
                    Err(_) => None,
                };
                let ids = id.map(|id| tree.subtree(id)).unwrap_or_default();
                let sql = within(&ids);
                if rule.op == RuleOp::HasNot {
                    format!("NOT {sql}")
                } else {
                    sql
                }
            }
            RuleOp::StartsWith => {
                let prefix = fold(rule.value.as_str().unwrap_or("")).trim().to_owned();
                let tree = self.tree()?;
                within(&keywords_matching(tree, |name| name.starts_with(&prefix)))
            }
            RuleOp::ContainsAll => {
                let tree = self.tree()?;
                let parts: Vec<String> = words(&rule.value)
                    .iter()
                    .map(|word| within(&keywords_matching(tree, |name| name.contains(word))))
                    .collect();
                combine(RuleMatch::All, parts)
            }
            _ => {
                let words = words(&rule.value);
                let tree = self.tree()?;
                let ids = keywords_matching(tree, |name| {
                    words.iter().any(|word| name.contains(word.as_str()))
                });
                let sql = within(&ids);
                if rule.op == RuleOp::NotContains {
                    format!("NOT {sql}")
                } else {
                    sql
                }
            }
        })
    }

    /// The versions collection `id` shows (#320 step 3), as a condition on
    /// `ver` (and `p`, its photo): a collection's own member versions, a
    /// smart collection's matching versions (every version of a matching
    /// photo when no rule reads a version), and for a set those of every
    /// collection below it.
    fn shown_versions(&mut self, id: i64) -> Result<String, CatalogError> {
        let kind: Option<String> = self
            .connection
            .prepare_cached("SELECT kind FROM collections WHERE id = ?1")?
            .query_row([id], |row| row.get(0))
            .optional()?;
        let Some(kind) = kind else {
            return self.missing(format!("there is no collection {id}"));
        };
        let kind = CollectionKind::parse(&kind).ok_or(CatalogError::Corrupt("collections.kind"))?;
        match kind {
            CollectionKind::Collection | CollectionKind::Quick => Ok(format!(
                "ver.id IN (SELECT version_id FROM collection_photos WHERE collection_id = {id})"
            )),
            CollectionKind::Smart => {
                let rules: Option<String> = self
                    .connection
                    .prepare_cached("SELECT rules_json FROM collections WHERE id = ?1")?
                    .query_row([id], |row| row.get(0))?;
                self.smart_rules(id, rules.as_deref())
            }
            CollectionKind::Set => {
                let smart: Vec<i64> = self
                    .connection
                    .prepare_cached(&format!(
                        "SELECT id FROM collections WHERE kind = 'smart' AND id IN ({})
                         ORDER BY id",
                        crate::collections::subtree_sql(1)
                    ))?
                    .query_map([id], |row| row.get(0))?
                    .collect::<Result<_, _>>()?;
                let mut parts = vec![format!(
                    "ver.id IN (SELECT version_id FROM collection_photos WHERE collection_id IN (
                         WITH RECURSIVE subtree(id) AS (
                             SELECT {id}
                             UNION ALL SELECT c.id FROM collections c
                                 JOIN subtree s ON c.parent_id = s.id
                         ) SELECT id FROM subtree))"
                )];
                for smart in smart {
                    parts.push(self.shown_versions(smart)?);
                }
                Ok(combine(RuleMatch::Any, parts))
            }
        }
    }

    /// The photos of collection `id`: a collection's members, a set's
    /// collections' (smart ones included), a smart collection's matches.
    /// Smart collection `id`'s stored `rules`, compiled as they are: a
    /// per-version rule reads `ver` and sets [`Self::version`].
    fn smart_rules(&mut self, id: i64, rules: Option<&str>) -> Result<String, CatalogError> {
        if self.visiting.contains(&id) {
            return Err(CatalogError::InvalidRules(
                "smart collections cannot refer to each other in a circle".to_owned(),
            ));
        }
        let rules = stored_rules(rules)?;
        self.visiting.push(id);
        let sql = self.rules(&rules);
        self.visiting.pop();
        sql
    }

    fn collection(&mut self, id: i64) -> Result<String, CatalogError> {
        let row: Option<(String, Option<String>)> = self
            .connection
            .prepare_cached("SELECT kind, rules_json FROM collections WHERE id = ?1")?
            .query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        let Some((kind, rules)) = row else {
            return self.missing(format!("there is no collection {id}"));
        };
        let kind = CollectionKind::parse(&kind).ok_or(CatalogError::Corrupt("collections.kind"))?;
        match kind {
            CollectionKind::Collection | CollectionKind::Quick => Ok(format!(
                "p.id IN (SELECT v.photo_id FROM collection_photos cp
                          JOIN versions v ON v.id = cp.version_id WHERE cp.collection_id = {id})"
            )),
            CollectionKind::Smart => {
                // Being in a smart collection is per photo: one of its
                // versions meets the per-version rules. Wrap them here, so
                // a "not in" around it negates the whole photo (#320).
                let outer = std::mem::take(&mut self.version);
                let sql = self.smart_rules(id, rules.as_deref());
                let sql = sql.map(|sql| per_version(sql, self.version));
                self.version = outer;
                sql
            }
            CollectionKind::Set => {
                let smart: Vec<i64> = self
                    .connection
                    .prepare_cached(&format!(
                        "SELECT id FROM collections WHERE kind = 'smart' AND id IN ({})
                         ORDER BY id",
                        crate::collections::subtree_sql(1)
                    ))?
                    .query_map([id], |row| row.get(0))?
                    .collect::<Result<_, _>>()?;
                let mut parts = vec![format!(
                    "p.id IN (SELECT v.photo_id FROM collection_photos cp
                              JOIN versions v ON v.id = cp.version_id WHERE cp.collection_id IN (
                         WITH RECURSIVE subtree(id) AS (
                             SELECT {id}
                             UNION ALL SELECT c.id FROM collections c
                                 JOIN subtree s ON c.parent_id = s.id
                         ) SELECT id FROM subtree))"
                )];
                for smart in smart {
                    parts.push(self.collection(smart)?);
                }
                Ok(combine(RuleMatch::Any, parts))
            }
        }
    }

    fn capture_date(&mut self, rule: &CollectionRule) -> String {
        let day = "substr(m.capture_time, 1, 10)";
        let text = |value: &Value| value.as_str().unwrap_or("").to_owned();
        let compare = match rule.op {
            RuleOp::Before => format!("{day} < {}", self.bind(text(&rule.value))),
            RuleOp::After => format!("{day} > {}", self.bind(text(&rule.value))),
            RuleOp::On => format!("{day} = {}", self.bind(text(&rule.value))),
            RuleOp::Between => {
                let (mut low, mut high) = (text(&rule.value), text(&rule.value2));
                if high < low {
                    std::mem::swap(&mut low, &mut high);
                }
                format!("{day} BETWEEN {} AND {}", self.bind(low), self.bind(high))
            }
            op => {
                let count = rule.value.as_i64().unwrap_or(1).max(1);
                let (count, unit) = match rule.unit.unwrap_or(DateUnit::Months) {
                    DateUnit::Days => (count, "days"),
                    DateUnit::Weeks => (count * 7, "days"),
                    DateUnit::Months => (count, "months"),
                    DateUnit::Years => (count, "years"),
                };
                // The local calendar: "the last 12 months" starts on this
                // day a year ago, where the user is.
                let since = format!("date('now', 'localtime', '-{count} {unit}')");
                if op == RuleOp::InLast {
                    format!("{day} >= {since}")
                } else {
                    format!("{day} < {since}")
                }
            }
        };
        // Photos without a capture date match no date rule.
        format!("IFNULL({compare}, 0)")
    }

    fn number(&mut self, column: &str, rule: &CollectionRule) -> String {
        let value = rule.value.as_f64().unwrap_or(0.0);
        let compare = match rule.op {
            RuleOp::Gte => format!("{column} >= {}", self.bind(value)),
            RuleOp::Lte => format!("{column} <= {}", self.bind(value)),
            RuleOp::Between => {
                let other = rule.value2.as_f64().unwrap_or(value);
                let (low, high) = (value.min(other), value.max(other));
                format!(
                    "{column} BETWEEN {} AND {}",
                    self.bind(low),
                    self.bind(high)
                )
            }
            _ => {
                // Stored values are decimals of rationals: compare closely.
                let tolerance = (value.abs() * 1e-6).max(1e-9);
                format!(
                    "{column} BETWEEN {} AND {}",
                    self.bind(value - tolerance),
                    self.bind(value + tolerance)
                )
            }
        };
        format!("IFNULL({compare}, 0)")
    }

    /// A creator rule. A photo can have several creators: "is", "starts
    /// with" and "ends with" match when one of them does, "is not" when
    /// none does; the others read them all as one text.
    fn creator(&mut self, rule: &CollectionRule) -> String {
        let list = "(CASE WHEN json_type(e.edits_json, '$.edits.creator') IS NOT NULL
                 THEN json_array(json_extract(e.edits_json, '$.edits.creator'))
                 ELSE json_extract(m.descriptive_json, '$.descriptive.creators') END)";
        let each = |compiler: &mut Self, rule: &CollectionRule| {
            format!(
                "EXISTS (SELECT 1 FROM json_each({list}) cr WHERE {})",
                compiler.text("cr.value", rule)
            )
        };
        match rule.op {
            RuleOp::Is | RuleOp::StartsWith | RuleOp::EndsWith => each(self, rule),
            RuleOp::IsNot => {
                let is = CollectionRule {
                    op: RuleOp::Is,
                    ..rule.clone()
                };
                format!("NOT {}", each(self, &is))
            }
            _ => self.text(
                &format!("(SELECT group_concat(cr.value, char(10)) FROM json_each({list}) cr)"),
                rule,
            ),
        }
    }

    fn text(&mut self, expression: &str, rule: &CollectionRule) -> String {
        let folded = format!("pwl_fold(IFNULL({expression}, ''))");
        let value = fold(rule.value.as_str().unwrap_or("")).trim().to_owned();
        let words: Vec<String> = value.split_whitespace().map(str::to_owned).collect();
        let contains = |compiler: &mut Self, matching: RuleMatch| {
            let parts = words
                .iter()
                .map(|word| format!("instr({folded}, {}) > 0", compiler.bind(word.clone())))
                .collect();
            combine(matching, parts)
        };
        match rule.op {
            RuleOp::Contains => contains(self, RuleMatch::Any),
            RuleOp::ContainsAll => contains(self, RuleMatch::All),
            RuleOp::NotContains => format!("NOT {}", contains(self, RuleMatch::Any)),
            RuleOp::StartsWith => format!("instr({folded}, {}) = 1", self.bind(value)),
            RuleOp::EndsWith => {
                let length = value.chars().count();
                format!("substr({folded}, -{length}) = {}", self.bind(value))
            }
            RuleOp::Is => format!("TRIM({folded}) = {}", self.bind(value)),
            RuleOp::IsNot => format!("TRIM({folded}) != {}", self.bind(value)),
            RuleOp::Empty => format!("TRIM(IFNULL({expression}, '')) = ''"),
            _ => format!("TRIM(IFNULL({expression}, '')) != ''"),
        }
    }
}

/// A descriptive field as the photo shows it: the catalog's edit when
/// there is one (an empty edit clears the file's value), else the file's.
fn descriptive(field: &str) -> String {
    descriptive_at(field, field)
}

/// A location field ([`descriptive`]): the file keeps it under `location`.
fn location(field: &str) -> String {
    descriptive_at(field, &format!("location.{field}"))
}

/// [`descriptive`] for an edit named `edit` of the file's `file` path.
fn descriptive_at(edit: &str, file: &str) -> String {
    format!(
        "(CASE WHEN json_type(e.edits_json, '$.edits.{edit}') IS NOT NULL
             THEN json_extract(e.edits_json, '$.edits.{edit}')
             ELSE json_extract(m.descriptive_json, '$.descriptive.{file}') END)"
    )
}

/// Whether a photo has a location: a GPS position (from a sidecar, the
/// embedded XMP or EXIF) or any location text (sublocation, city, state,
/// country or country code). This is what export's "All except location"
/// leaves out, so the rule finds the photos that choice affects.
fn has_location() -> String {
    let mut parts: Vec<String> = ["sidecar.gps", "embedded_gps", "capture.gps"]
        .iter()
        .map(|path| format!("json_type(m.details_json, '$.details.{path}') IS 'object'"))
        .collect();
    parts.extend(
        ["sublocation", "city", "state", "country", "country_code"]
            .iter()
            .map(|field| format!("TRIM(IFNULL({}, '')) != ''", location(field))),
    );
    combine(RuleMatch::Any, parts)
}

fn combine(matching: RuleMatch, parts: Vec<String>) -> String {
    match (parts.len(), matching) {
        (0, RuleMatch::All) => "1".to_owned(),
        (0, RuleMatch::Any) => "0".to_owned(),
        (1, _) => parts.into_iter().next().expect("one part"),
        (_, RuleMatch::All) => format!("({})", parts.join(" AND ")),
        (_, RuleMatch::Any) => format!("({})", parts.join(" OR ")),
    }
}

/// The keyword a `has` rule names: its id, or a typed path.
fn keyword_value(tree: &KeywordTree, value: &Value) -> Result<KeywordId, String> {
    if let Some(id) = value.as_i64() {
        let id = KeywordId::from_catalog(id);
        return if tree.contains(id) {
            Ok(id)
        } else {
            Err(format!("there is no keyword {}", id.value()))
        };
    }
    let typed = value.as_str().unwrap_or("");
    let levels = crate::keywords::parse_keyword_path(typed).map_err(|error| error.to_string())?;
    if levels.len() > 1 {
        return tree
            .find_path(&levels)
            .ok_or_else(|| format!("there is no keyword {typed}"));
    }
    match tree.named(&levels[0]) {
        [] => Err(format!("there is no keyword {typed}")),
        [id] => Ok(*id),
        several => Err(format!(
            "{} keywords are named {typed}; type its path, for example {}",
            several.len(),
            tree.typed_path(several[0])
        )),
    }
}

/// The keywords a photo matches a name rule through: those whose name
/// matches, with everything below them (a photo has its keywords'
/// ancestors too), and those with a matching synonym.
fn keywords_matching(tree: &KeywordTree, matches: impl Fn(&str) -> bool) -> Vec<KeywordId> {
    let mut ids = HashSet::new();
    for keyword in tree.keywords() {
        if matches(&fold(&keyword.name)) {
            ids.extend(tree.subtree(keyword.id));
        } else if keyword
            .synonyms
            .iter()
            .any(|synonym| matches(&fold(synonym)))
        {
            ids.insert(keyword.id);
        }
    }
    let mut ids: Vec<KeywordId> = ids.into_iter().collect();
    ids.sort();
    ids
}

fn stored_rules(json: Option<&str>) -> Result<CollectionRules, CatalogError> {
    match json {
        None => Ok(CollectionRules::default()),
        Some(json) => CollectionRules::parse(json).map_err(CatalogError::InvalidRules),
    }
}

/// `rules` with typed keyword paths replaced by their ids, checked
/// against the catalog: what is stored.
fn normalized(
    connection: &Connection,
    rules: &CollectionRules,
    editing: Option<CollectionId>,
) -> Result<CollectionRules, CatalogError> {
    let mut rules = rules.clone();
    let tree = read_tree(connection)?;
    for rule in rules.rules_mut() {
        if rule.field == RuleField::Keyword
            && matches!(rule.op, RuleOp::Has | RuleOp::HasNot)
            && rule.value.is_string()
        {
            let id = keyword_value(&tree, &rule.value).map_err(CatalogError::InvalidRules)?;
            rule.value = id.value().into();
        }
        if rule.field == RuleField::Format
            && let Some(format) = rule.value.as_str()
        {
            rule.value = format.trim().trim_start_matches('.').to_lowercase().into();
        }
    }
    let mut compiler = Compiler::new(connection, true, Vec::new());
    compiler.tree = Some(tree);
    compiler.visiting.extend(editing.map(CollectionId::value));
    compiler.rules(&rules)?;
    Ok(rules)
}

/// The condition and bound values selecting `rules`' photos.
pub(crate) fn rules_condition(
    connection: &Connection,
    rules: &CollectionRules,
) -> Result<Condition, CatalogError> {
    let mut compiler = Compiler::new(connection, false, Vec::new());
    let sql = compiler.rules(rules)?;
    Ok(Condition {
        sql: per_version(sql, compiler.version),
        values: compiler.values,
        place: compiler.place,
    })
}

/// The condition selecting collection `id`'s photos, whatever its kind.
pub(crate) fn collection_condition(
    connection: &Connection,
    id: CollectionId,
) -> Result<Condition, CatalogError> {
    let mut compiler = Compiler::new(connection, false, Vec::new());
    let sql = compiler.collection(id.value())?;
    Ok(Condition {
        sql: per_version(sql, compiler.version),
        values: compiler.values,
        place: compiler.place,
    })
}

fn count_where(connection: &Connection, condition: &Condition) -> Result<u64, CatalogError> {
    let count: i64 = connection
        .prepare(&format!(
            "SELECT COUNT(*) FROM {} WHERE {}",
            condition.from(),
            condition.sql
        ))?
        .query_row(params_from_iter(condition.values.iter()), |row| row.get(0))?;
    Ok(count.max(0) as u64)
}

impl Library {
    /// Creates a smart collection named `name` in the set `parent` (or at
    /// the top level) with `rules`, which are checked first: a keyword,
    /// collection, folder or volume they name must exist.
    pub fn create_smart_collection(
        &mut self,
        name: &str,
        parent: Option<CollectionId>,
        rules: &CollectionRules,
    ) -> Result<crate::collections::Collection, CatalogError> {
        let rules = normalized(&self.connection, rules, None)?;
        let mut collection =
            self.insert_collection(CollectionKind::Smart, name, parent, Some(&rules.encode()))?;
        collection.photos = self.count_rules(&rules)?;
        Ok(collection)
    }

    /// A smart collection's rules.
    pub fn smart_rules(&self, id: CollectionId) -> Result<CollectionRules, CatalogError> {
        let row: Option<(String, Option<String>)> = self
            .connection
            .query_row(
                "SELECT kind, rules_json FROM collections WHERE id = ?1",
                [id.value()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (kind, json) = row.ok_or(CatalogError::UnknownCollection(id))?;
        if kind != CollectionKind::Smart.as_str() {
            return Err(CatalogError::InvalidCollection(
                "only a smart collection has rules",
            ));
        }
        stored_rules(json.as_deref())
    }

    /// Replaces a smart collection's rules; returns the previous ones, for
    /// undo.
    pub fn set_smart_rules(
        &mut self,
        id: CollectionId,
        rules: &CollectionRules,
    ) -> Result<CollectionRules, CatalogError> {
        let old = self.smart_rules(id)?;
        let rules = normalized(&self.connection, rules, Some(id))?;
        self.connection.execute(
            "UPDATE collections SET rules_json = ?2, updated_unix_ms = ?3 WHERE id = ?1",
            params![id.value(), rules.encode(), crate::unix_time_ms()],
        )?;
        Ok(old)
    }

    /// Checks `rules` as saving them would, for a smart collection
    /// `editing` (whose rules may not lead back to itself).
    pub fn check_rules(
        &self,
        rules: &CollectionRules,
        editing: Option<CollectionId>,
    ) -> Result<CollectionRules, CatalogError> {
        normalized(&self.connection, rules, editing)
    }

    /// How many photos `rules` match now: the editor's live count.
    pub fn count_rules(&self, rules: &CollectionRules) -> Result<u64, CatalogError> {
        let condition = rules_condition(&self.connection, rules)?;
        count_where(&self.connection, &condition)
    }

    /// The counts [`Library::collections`] leaves to this: each smart
    /// collection's, and each set's that has a smart collection below it
    /// (distinct photos of all its collections).
    pub fn smart_counts(&self) -> Result<HashMap<CollectionId, u64>, CatalogError> {
        let ids: Vec<i64> = self
            .connection
            .prepare_cached(
                "WITH RECURSIVE up(id) AS (
                     SELECT id FROM collections WHERE kind = 'smart'
                     UNION SELECT c.parent_id FROM collections c JOIN up ON c.id = up.id
                         WHERE c.parent_id IS NOT NULL
                 ) SELECT id FROM up ORDER BY id",
            )?
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let mut counts = HashMap::with_capacity(ids.len());
        for id in ids {
            let id = CollectionId::from_catalog(id);
            let condition = collection_condition(&self.connection, id)?;
            counts.insert(id, count_where(&self.connection, &condition)?);
        }
        Ok(counts)
    }

    /// The ids of the photos collection `id` shows (members, a set's
    /// collections', or a smart collection's matches): what the grid
    /// compares its rows with when the catalog changed.
    pub fn collection_photo_ids(&self, id: CollectionId) -> Result<HashSet<PhotoId>, CatalogError> {
        let condition = collection_condition(&self.connection, id)?;
        let mut statement = self.connection.prepare(&format!(
            "SELECT p.id FROM {} WHERE {}",
            condition.from(),
            condition.sql
        ))?;
        let ids = statement
            .query_map(params_from_iter(condition.values.iter()), |row| {
                row.get::<_, String>(0)
            })?
            .map(|id| id.map(PhotoId::from_catalog))
            .collect::<Result<_, _>>()?;
        Ok(ids)
    }

    /// The versions collection `id` shows, by photo in stack order (#320
    /// step 3): a collection's member versions, a smart collection's
    /// matching ones, a set's of every collection below it. The grid shows
    /// only these in a photo's stack.
    pub fn collection_versions(
        &self,
        id: CollectionId,
    ) -> Result<HashMap<PhotoId, Vec<Version>>, CatalogError> {
        let mut compiler = Compiler::new(&self.connection, false, Vec::new());
        let condition = compiler.shown_versions(id.value())?;
        let mut statement = self.connection.prepare(&format!(
            "SELECT ver.id, ver.photo_id, ver.name, ver.position, ver.created_unix_ms,
                    COALESCE(p.current_version, p.id) = ver.id
             FROM {SMART_FROM} JOIN versions ver ON ver.photo_id = p.id
             WHERE {condition}
             ORDER BY ver.photo_id, ver.position, ver.created_unix_ms, ver.id"
        ))?;
        let mut shown: HashMap<PhotoId, Vec<Version>> = HashMap::new();
        let versions = statement.query_map(
            params_from_iter(compiler.values.iter()),
            crate::versions::version_of,
        )?;
        for version in versions {
            let version = version?;
            shown
                .entry(version.photo.clone())
                .or_default()
                .push(version);
        }
        Ok(shown)
    }

    /// The photos `rules` match, filtered: for the editor's tests and
    /// tools.
    pub fn rules_photos(
        &self,
        rules: &CollectionRules,
        filter: &PhotoFilter,
    ) -> Result<Vec<LibraryPhoto>, CatalogError> {
        let condition = rules_condition(&self.connection, rules)?;
        self.photos_where(&condition.rows_sql(), condition.values, filter)
    }

    /// A number that changes whenever this connection writes: the
    /// desktop recounts smart collections when it moves.
    pub fn change_counter(&self) -> u64 {
        self.connection.total_changes()
    }

    /// A number that changes whenever another connection commits.
    pub fn data_version(&self) -> Result<i64, CatalogError> {
        Ok(self
            .connection
            .query_row("PRAGMA data_version", [], |row| row.get(0))?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_round_trip_through_json() {
        let json = r#"{"version":1,"match":"all","rules":[
            {"field":"rating","op":"gte","value":5},
            {"field":"capture_date","op":"in_last","value":12,"unit":"months"},
            {"match":"any","rules":[
                {"field":"keyword","op":"has","value":12},
                {"field":"label","op":"any_of","value":["red","blue"]}]}]}"#;
        let rules = CollectionRules::parse(json).unwrap();
        assert_eq!(rules.entries.len(), 3);
        assert_eq!(rules.rules().count(), 4);
        assert_eq!(CollectionRules::parse(&rules.encode()).unwrap(), rules);
    }

    /// The descriptive fields (#191 D) are new field names in format 1:
    /// files written before them still load, and a newer format still
    /// fails as before.
    #[test]
    fn descriptive_fields_keep_rules_format_1() {
        let json = r#"{"version":1,"rules":[
            {"field":"creator","op":"is","value":"Jane Doe"},
            {"field":"copyright","op":"empty"},
            {"field":"city","op":"contains","value":"Copenhagen"},
            {"field":"country","op":"is_not","value":"Denmark"},
            {"field":"has_location","op":"is","value":false}]}"#;
        let rules = CollectionRules::parse(json).unwrap();
        assert_eq!(rules.rules().count(), 5);
        let encoded = rules.encode();
        assert!(encoded.contains(r#""version":1"#), "{encoded}");
        assert_eq!(CollectionRules::parse(&encoded).unwrap(), rules);
        assert!(
            CollectionRules::parse(r#"{"rules":[{"field":"rating","op":"gte","value":3}]}"#)
                .is_ok(),
            "an older file without a version"
        );
        let error = CollectionRules::parse(r#"{"rules":[{"field":"has_location","op":"is"}]}"#)
            .unwrap_err();
        assert!(error.contains("true or false"), "{error}");
        assert!(
            CollectionRules::parse(r#"{"version":2,"rules":[]}"#)
                .unwrap_err()
                .contains("version 2")
        );
    }

    #[test]
    fn bad_rules_say_what_is_wrong() {
        let error = |json: &str| CollectionRules::parse(json).unwrap_err();
        assert!(error(r#"{"rules":[{"field":"gps","op":"is"}]}"#).contains("unknown field `gps`"));
        assert!(
            error(r#"{"rules":[{"field":"rating","op":"has","value":1}]}"#)
                .contains("`rating` takes the op gte, lte, eq, ne")
        );
        assert!(
            error(r#"{"rules":[{"field":"rating","op":"gte","value":9}]}"#)
                .contains("whole number")
        );
        assert!(
            error(r#"{"rules":[{"field":"capture_date","op":"before","value":"2024-02-30"}]}"#)
                .contains("YYYY-MM-DD")
        );
        assert!(error(r#"{"version":2,"rules":[]}"#).contains("version 2"));
        assert!(
            error(r#"{"rules":[{"match":"any","rules":[{"match":"all","rules":[]}]}]}"#)
                .contains("one level")
        );
    }

    #[test]
    fn dates_are_checked() {
        assert!(is_date("2024-02-29"));
        assert!(!is_date("2023-02-29"));
        assert!(!is_date("2024-13-01"));
        assert!(!is_date("2024-1-01"));
    }

    #[test]
    fn folding_ignores_case_and_composition() {
        assert_eq!(fold("ÆRØ"), "ærø");
        assert_eq!(fold("A\u{30a}"), "å");
    }
}
