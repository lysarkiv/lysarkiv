//! Merging descriptive fields into an XMP packet (#191, A1), for `.xmp`
//! sidecars.
//!
//! The packet is edited in place: the properties we own are removed from
//! every top-level `rdf:Description` and written again into the first one.
//! Every other byte stays as it was: other apps' properties (Lightroom's
//! develop settings, darktable's history), comments, the packet wrapper and
//! padding. A packet the reader cannot read is refused, never replaced, and
//! one whose owned properties already read as planned is returned as it
//! is. Before a changed packet is returned it is read back through the
//! same reader: the other properties must be unchanged and ours must read
//! as planned, else nothing is returned.
//!
//! Values are cleaned the way the reader cleans them, so what is written is
//! what reads back. A value the reader would drop (longer than its limit) is
//! refused rather than cut. Camera serial numbers are not among the fields:
//! the writer cannot write them.

use std::fmt;
use std::ops::Range;

use photo_metadata::Descriptive;

use super::{
    DC, Element, IPTC_CORE, LIGHTROOM, Name, PHOTOSHOP, RDF, Value, XMP_BASIC, XmpProperty,
    XmpValue, parse, top_level, value,
};
use crate::details::limits::{MAX_LIST, MAX_TEXT, MAX_XMP};

/// A group of XMP properties the sidecar writer owns. A field in
/// [`SidecarUpdate::fields`] is written from the [`Descriptive`] value, or
/// removed when that value is empty; fields not listed are left alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SidecarField {
    /// `dc:title`, an `rdf:Alt`.
    Title,
    /// `photoshop:Headline`.
    Headline,
    /// `dc:description`, an `rdf:Alt`.
    Caption,
    /// `dc:subject`, an `rdf:Bag`.
    Keywords,
    /// `lr:hierarchicalSubject`, an `rdf:Bag` of `|`-separated paths.
    HierarchicalKeywords,
    /// `dc:creator`, an `rdf:Seq`.
    Creators,
    /// `dc:rights`, an `rdf:Alt`.
    Copyright,
    /// `Iptc4xmpCore:Location`, `photoshop:City`, `photoshop:State`,
    /// `photoshop:Country` and `Iptc4xmpCore:CountryCode`.
    Location,
    /// `xmp:Rating`, −1 (rejected) to 5.
    Rating,
    /// `xmp:Label`.
    Label,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Property {
    namespace: &'static str,
    /// The prefix used when the packet has none for the namespace.
    prefix: &'static str,
    local: &'static str,
}

impl Property {
    fn name(&self) -> String {
        format!("{}:{}", self.prefix, self.local)
    }
}

macro_rules! property {
    ($name:ident, $namespace:expr, $prefix:literal, $local:literal) => {
        const $name: Property = Property {
            namespace: $namespace,
            prefix: $prefix,
            local: $local,
        };
    };
}

property!(TITLE, DC, "dc", "title");
property!(HEADLINE, PHOTOSHOP, "photoshop", "Headline");
property!(CAPTION, DC, "dc", "description");
property!(KEYWORDS, DC, "dc", "subject");
property!(HIERARCHY, LIGHTROOM, "lr", "hierarchicalSubject");
property!(CREATORS, DC, "dc", "creator");
property!(RIGHTS, DC, "dc", "rights");
property!(SUBLOCATION, IPTC_CORE, "Iptc4xmpCore", "Location");
property!(CITY, PHOTOSHOP, "photoshop", "City");
property!(STATE, PHOTOSHOP, "photoshop", "State");
property!(COUNTRY, PHOTOSHOP, "photoshop", "Country");
property!(COUNTRY_CODE, IPTC_CORE, "Iptc4xmpCore", "CountryCode");
property!(RATING, XMP_BASIC, "xmp", "Rating");
property!(LABEL, XMP_BASIC, "xmp", "Label");
property!(METADATA_DATE, XMP_BASIC, "xmp", "MetadataDate");

impl SidecarField {
    /// Every field, in the order they are written.
    pub const ALL: [Self; 10] = [
        Self::Title,
        Self::Headline,
        Self::Caption,
        Self::Keywords,
        Self::HierarchicalKeywords,
        Self::Creators,
        Self::Copyright,
        Self::Location,
        Self::Rating,
        Self::Label,
    ];

    fn properties(self) -> &'static [Property] {
        match self {
            Self::Title => &[TITLE],
            Self::Headline => &[HEADLINE],
            Self::Caption => &[CAPTION],
            Self::Keywords => &[KEYWORDS],
            Self::HierarchicalKeywords => &[HIERARCHY],
            Self::Creators => &[CREATORS],
            Self::Copyright => &[RIGHTS],
            Self::Location => &[SUBLOCATION, CITY, STATE, COUNTRY, COUNTRY_CODE],
            Self::Rating => &[RATING],
            Self::Label => &[LABEL],
        }
    }
}

/// What to write into a sidecar.
#[derive(Clone, Copy, Debug)]
pub struct SidecarUpdate<'a> {
    /// The values; only [`Self::fields`] are taken from it.
    pub descriptive: &'a Descriptive,
    /// The fields to write (or remove, when empty).
    pub fields: &'a [SidecarField],
    /// `xmp:MetadataDate`, an XMP date such as `2026-12-13T15:46:51-08:00`,
    /// set when given; else left alone.
    pub metadata_date: Option<&'a str>,
}

/// Why a packet could not be merged. Nothing is written in any case.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergeError {
    /// The existing packet is malformed, oversized or has no `rdf:RDF`:
    /// it is left alone rather than replaced.
    Unreadable,
    /// A value the reader would not read back (too long, too many items, or
    /// out of range), by its XMP name such as `dc:description`.
    Invalid(String),
    /// The merged packet would be larger than the reader accepts.
    TooLarge,
    /// The merged packet did not read back as planned.
    Unverified,
}

impl fmt::Display for MergeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable => f.write_str("the sidecar is not XMP this app can read"),
            Self::Invalid(name) => write!(f, "{name} is too long or out of range for a sidecar"),
            Self::TooLarge => f.write_str("the sidecar would be larger than 2 MiB"),
            Self::Unverified => f.write_str("the merged sidecar did not read back as written"),
        }
    }
}

impl std::error::Error for MergeError {}

#[derive(Debug)]
enum Body {
    Simple(String),
    /// `Bag` or `Seq`, and the items.
    List(&'static str, Vec<String>),
    /// The `x-default` text; other languages already there are kept.
    Alt(String),
}

#[derive(Debug)]
struct Planned {
    property: &'static Property,
    body: Body,
}

/// The properties an update owns and the values it sets, cleaned and
/// checked.
#[derive(Debug)]
pub(crate) struct Plan {
    owned: Vec<&'static Property>,
    planned: Vec<Planned>,
}

impl Plan {
    /// Whether the update sets no value (it only removes, if anything).
    pub(crate) fn sets_nothing(&self) -> bool {
        self.planned.is_empty()
    }
}

pub(crate) fn plan(update: &SidecarUpdate<'_>) -> Result<Plan, MergeError> {
    let descriptive = update.descriptive;
    let mut owned = Vec::new();
    let mut planned = Vec::new();
    for field in SidecarField::ALL {
        if !update.fields.contains(&field) {
            continue;
        }
        let properties = field.properties();
        owned.extend(properties.iter());
        let first = &properties[0];
        let mut push = |property: &'static Property, body: Option<Body>| {
            if let Some(body) = body {
                planned.push(Planned { property, body });
            }
        };
        match field {
            SidecarField::Title => push(first, text(first, &descriptive.title)?.map(Body::Alt)),
            SidecarField::Caption => push(first, text(first, &descriptive.caption)?.map(Body::Alt)),
            SidecarField::Copyright => {
                push(first, text(first, &descriptive.copyright)?.map(Body::Alt));
            }
            SidecarField::Headline => {
                push(first, text(first, &descriptive.headline)?.map(Body::Simple));
            }
            SidecarField::Label => push(first, text(first, &descriptive.label)?.map(Body::Simple)),
            SidecarField::Keywords => push(first, list(first, "Bag", &descriptive.keywords)?),
            SidecarField::HierarchicalKeywords => push(
                first,
                list(first, "Bag", &descriptive.hierarchical_keywords)?,
            ),
            SidecarField::Creators => push(first, list(first, "Seq", &descriptive.creators)?),
            SidecarField::Location => {
                let location = &descriptive.location;
                let values = [
                    &location.sublocation,
                    &location.city,
                    &location.state,
                    &location.country,
                    &location.country_code,
                ];
                for (property, value) in properties.iter().zip(values) {
                    push(property, text(property, value)?.map(Body::Simple));
                }
            }
            SidecarField::Rating => match descriptive.rating {
                Some(rating) if (-1..=5).contains(&rating) => {
                    push(first, Some(Body::Simple(rating.to_string())));
                }
                Some(_) => return Err(MergeError::Invalid(first.name())),
                None => {}
            },
        }
    }
    if let Some(date) = update.metadata_date {
        let valid = date.len() <= 40
            && date.starts_with(|c: char| c.is_ascii_digit())
            && date
                .chars()
                .all(|c| c.is_ascii_digit() || matches!(c, '-' | ':' | 'T' | '+' | '.' | 'Z'));
        if !valid {
            return Err(MergeError::Invalid(METADATA_DATE.name()));
        }
        owned.push(&METADATA_DATE);
        planned.push(Planned {
            property: &METADATA_DATE,
            body: Body::Simple(date.to_owned()),
        });
    }
    Ok(Plan { owned, planned })
}

/// `text` as the reader would read it back: without characters XML or the
/// reader drops, trimmed; empty is `None`, too long is an error.
fn text(property: &Property, text: &Option<String>) -> Result<Option<String>, MergeError> {
    let Some(text) = text else { return Ok(None) };
    let kept: String = text
        .chars()
        .filter(|&c| (!c.is_control() || c == '\n' || c == '\t') && is_xml_char(c))
        .collect();
    let trimmed = kept.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    if trimmed.len() > MAX_TEXT {
        return Err(MergeError::Invalid(property.name()));
    }
    Ok((!trimmed.is_empty()).then(|| trimmed.to_owned()))
}

fn list(
    property: &Property,
    kind: &'static str,
    items: &[String],
) -> Result<Option<Body>, MergeError> {
    let mut kept = Vec::new();
    for item in items {
        if let Some(item) = text(property, &Some(item.clone()))? {
            kept.push(item);
        }
    }
    if kept.len() > MAX_LIST {
        return Err(MergeError::Invalid(property.name()));
    }
    Ok((!kept.is_empty()).then_some(Body::List(kind, kept)))
}

/// `text` without the characters [`escape`] drops.
fn xml_chars(text: &str) -> String {
    text.chars().filter(|&c| is_xml_char(c)).collect()
}

fn is_xml_char(c: char) -> bool {
    !matches!(c, '\u{fffe}' | '\u{ffff}') && (c >= ' ' || matches!(c, '\t' | '\n' | '\r'))
}

const BOM: &[u8] = b"\xef\xbb\xbf";

/// A new sidecar before the fields go in, as Adobe writes sidecars:
/// without a packet wrapper.
const NEW_SIDECAR: &str = "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n \
     <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n  \
     <rdf:Description rdf:about=\"\"/>\n \
     </rdf:RDF>\n\
     </x:xmpmeta>\n";

/// `existing` (or a new sidecar, when `None`) with `update` merged in. See
/// the module documentation for what is kept and checked.
pub fn merge_xmp_packet(
    existing: Option<&[u8]>,
    update: &SidecarUpdate<'_>,
) -> Result<Vec<u8>, MergeError> {
    merge(existing, &plan(update)?)
}

/// An `rdf:RDF` element and the namespace declarations in scope inside it,
/// outermost first.
struct Rdf<'e> {
    element: &'e Element,
    scope: Vec<(String, String)>,
}

/// Every `rdf:RDF`, found the way the reader's top-level properties are.
fn find_rdf<'e>(element: &'e Element, scope: &mut Vec<(String, String)>, found: &mut Vec<Rdf<'e>>) {
    let depth = scope.len();
    scope.extend(element.at.declared.iter().cloned());
    if element.name.is(RDF, "RDF") {
        found.push(Rdf {
            element,
            scope: scope.clone(),
        });
    } else {
        for child in element.elements() {
            find_rdf(child, scope, found);
        }
    }
    scope.truncate(depth);
}

fn descriptions(rdf: &Element) -> impl Iterator<Item = &Element> {
    rdf.elements()
        .filter(|child| child.name.is(RDF, "Description"))
}

/// Other languages of an alternative being replaced: `(xml:lang, text)`.
type Languages<'a> = dyn Fn(&Property) -> Vec<(String, String)> + 'a;

pub(crate) fn merge(existing: Option<&[u8]>, plan: &Plan) -> Result<Vec<u8>, MergeError> {
    let (bom, text) = match existing {
        Some(bytes) => {
            if bytes.len() > MAX_XMP {
                return Err(MergeError::Unreadable);
            }
            let (bom, rest) = match bytes.strip_prefix(BOM) {
                Some(rest) => (true, rest),
                None => (false, bytes),
            };
            (
                bom,
                std::str::from_utf8(rest).map_err(|_| MergeError::Unreadable)?,
            )
        }
        None => (false, NEW_SIDECAR),
    };
    let root = parse(text).ok_or(MergeError::Unreadable)?;
    let mut rdfs = Vec::new();
    find_rdf(&root, &mut Vec::new(), &mut rdfs);
    let first = rdfs.first().ok_or(MergeError::Unreadable)?;
    let owns = |namespace: &str, local: &str| {
        plan.owned
            .iter()
            .any(|property| property.namespace == namespace && property.local == local)
    };

    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    // The alternatives we replace, from their first occurrence.
    let mut alternatives: Vec<(&Name, Vec<(String, String)>)> = Vec::new();
    for rdf in &rdfs {
        for description in descriptions(rdf.element) {
            for ((name, _), span) in description
                .attributes
                .iter()
                .zip(&description.at.attributes)
            {
                if owns(&name.namespace, &name.local) {
                    // Keep a separator when the next attribute follows
                    // without whitespace (`a="1"b="2"`).
                    let glued = text[span.end..]
                        .starts_with(|c: char| !c.is_whitespace() && c != '>' && c != '/');
                    edits.push((span.clone(), if glued { " " } else { "" }.to_owned()));
                }
            }
            for child in description.elements() {
                if !owns(&child.name.namespace, &child.name.local) {
                    continue;
                }
                if let Some(Value::Alternative(items)) = value(child)
                    && !alternatives.iter().any(|(name, _)| **name == child.name)
                {
                    alternatives.push((&child.name, items));
                }
                edits.push((with_indentation(text, &child.at.whole), String::new()));
            }
        }
    }
    let others = |property: &Property| -> Vec<(String, String)> {
        alternatives
            .iter()
            .find(|(name, _)| name.is(property.namespace, property.local))
            .map(|(_, items)| {
                items
                    .iter()
                    .filter(|(lang, _)| !lang.eq_ignore_ascii_case("x-default"))
                    .map(|(lang, text)| (xml_chars(lang), xml_chars(text)))
                    .collect()
            })
            .unwrap_or_default()
    };

    let mut before = Vec::new();
    top_level(&root, &mut before);
    if let Some(existing) = existing
        && owned_as_planned(&before, plan, &others)
    {
        return Ok(existing.to_vec());
    }

    let mut scope = first.scope.clone();
    match descriptions(first.element).next() {
        Some(description) => {
            scope.extend(description.at.declared.iter().cloned());
            let indent = line_indent(text, description.at.whole.start);
            let mut declarations = String::new();
            let body = render(
                &plan.planned,
                &others,
                &mut scope,
                &mut declarations,
                &format!("{indent} "),
                &indent,
            );
            let end = description.at.attributes_end;
            match &description.at.content {
                Some(content) => {
                    if !declarations.is_empty() {
                        edits.push((end..end, declarations));
                    }
                    if !body.is_empty() {
                        edits.push(insertion(text, content, body, &indent));
                    }
                }
                None if !body.is_empty() => edits.push((
                    end..description.at.whole.end,
                    format!("{declarations}>\n{body}{indent}</{}>", description.at.raw),
                )),
                None => {}
            }
        }
        None if !plan.planned.is_empty() => {
            let rdf = first.element;
            let rdf_indent = line_indent(text, rdf.at.whole.start);
            let indent = format!("{rdf_indent} ");
            let mut declarations = String::new();
            let prefix = prefix_for(&mut scope, &mut declarations, RDF, "rdf", &indent);
            let body = render(
                &plan.planned,
                &others,
                &mut scope,
                &mut declarations,
                &format!("{indent} "),
                &indent,
            );
            let description = format!(
                "{indent}<{prefix}:Description {prefix}:about=\"\"{declarations}>\n\
                 {body}{indent}</{prefix}:Description>\n"
            );
            match &rdf.at.content {
                Some(content) => edits.push(insertion(text, content, description, &rdf_indent)),
                None => edits.push((
                    rdf.at.attributes_end..rdf.at.whole.end,
                    format!(">\n{description}{rdf_indent}</{}>", rdf.at.raw),
                )),
            }
        }
        None => {}
    }

    edits.sort_by_key(|(range, _)| (range.start, range.end));
    let mut out = String::with_capacity(text.len() + 1024);
    let mut at = 0;
    for (range, replacement) in &edits {
        if range.start < at {
            return Err(MergeError::Unverified);
        }
        out.push_str(&text[at..range.start]);
        out.push_str(replacement);
        at = range.end;
    }
    out.push_str(&text[at..]);
    let mut bytes = Vec::with_capacity(out.len() + BOM.len());
    if bom {
        bytes.extend_from_slice(BOM);
    }
    bytes.extend_from_slice(out.as_bytes());
    if bytes.len() > MAX_XMP {
        return Err(MergeError::TooLarge);
    }

    verify(&before, &bytes, plan, &others)?;
    Ok(bytes)
}

/// The other properties read back unchanged, and ours exactly once each
/// with the planned values (or not at all, when removed).
fn verify(
    before: &[XmpProperty],
    bytes: &[u8],
    plan: &Plan,
    others: &Languages<'_>,
) -> Result<(), MergeError> {
    let after = super::properties(bytes).ok_or(MergeError::Unverified)?;
    super::read(bytes).ok_or(MergeError::Unverified)?;
    let owned = |property: &XmpProperty| {
        plan.owned
            .iter()
            .any(|owned| owned.namespace == property.namespace && owned.local == property.name)
    };
    let foreign = |properties: &[XmpProperty]| -> Vec<XmpProperty> {
        properties
            .iter()
            .filter(|property| !owned(property))
            .cloned()
            .collect()
    };
    if foreign(before) != foreign(&after) || !owned_as_planned(&after, plan, others) {
        return Err(MergeError::Unverified);
    }
    Ok(())
}

/// Whether each owned property is at the top level exactly once with its
/// planned value, or not at all when it is removed.
fn owned_as_planned(properties: &[XmpProperty], plan: &Plan, others: &Languages<'_>) -> bool {
    plan.owned.iter().all(|property| {
        let found: Vec<&XmpValue> = properties
            .iter()
            .filter(|found| found.namespace == property.namespace && found.name == property.local)
            .map(|found| &found.value)
            .collect();
        let expected = plan
            .planned
            .iter()
            .find(|planned| planned.property == *property)
            .map(|planned| match &planned.body {
                Body::Simple(text) => XmpValue::Text(text.clone()),
                Body::List(_, items) => XmpValue::List(items.clone()),
                Body::Alt(text) => XmpValue::Alternative(
                    std::iter::once(("x-default".to_owned(), text.clone()))
                        .chain(others(property))
                        .collect(),
                ),
            });
        match (found.as_slice(), &expected) {
            ([], None) => true,
            ([found], Some(expected)) => *found == expected,
            _ => false,
        }
    })
}

/// The property elements for `planned`, one per line at `indent`; new
/// namespace declarations go to `declarations`.
fn render(
    planned: &[Planned],
    others: &Languages<'_>,
    scope: &mut Vec<(String, String)>,
    declarations: &mut String,
    indent: &str,
    declaration_indent: &str,
) -> String {
    let mut out = String::new();
    if planned.is_empty() {
        return out;
    }
    let rdf = if planned
        .iter()
        .any(|item| !matches!(item.body, Body::Simple(_)))
    {
        prefix_for(scope, declarations, RDF, "rdf", declaration_indent)
    } else {
        String::new()
    };
    for item in planned {
        let property = item.property;
        let prefix = prefix_for(
            scope,
            declarations,
            property.namespace,
            property.prefix,
            declaration_indent,
        );
        let name = format!("{prefix}:{}", property.local);
        match &item.body {
            Body::Simple(text) => {
                out.push_str(&format!("{indent}<{name}>{}</{name}>\n", escape(text)));
            }
            Body::List(kind, items) => {
                out.push_str(&format!("{indent}<{name}>\n{indent} <{rdf}:{kind}>\n"));
                for item in items {
                    out.push_str(&format!(
                        "{indent}  <{rdf}:li>{}</{rdf}:li>\n",
                        escape(item)
                    ));
                }
                out.push_str(&format!("{indent} </{rdf}:{kind}>\n{indent}</{name}>\n"));
            }
            Body::Alt(text) => {
                out.push_str(&format!("{indent}<{name}>\n{indent} <{rdf}:Alt>\n"));
                let items =
                    std::iter::once(("x-default".to_owned(), text.clone())).chain(others(property));
                for (lang, text) in items {
                    out.push_str(&format!(
                        "{indent}  <{rdf}:li xml:lang=\"{}\">{}</{rdf}:li>\n",
                        escape(&lang),
                        escape(&text)
                    ));
                }
                out.push_str(&format!("{indent} </{rdf}:Alt>\n{indent}</{name}>\n"));
            }
        }
    }
    out
}

/// Whether `prefix` is one we can write: an XML name without a colon.
fn is_prefix(prefix: &str) -> bool {
    prefix.starts_with(|c: char| c.is_alphabetic() || c == '_')
        && prefix
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

fn resolve<'s>(scope: &'s [(String, String)], prefix: &str) -> Option<&'s str> {
    scope
        .iter()
        .rev()
        .find(|(declared, _)| declared == prefix)
        .map(|(_, uri)| uri.as_str())
}

/// A prefix bound to `uri` in `scope`, or else `preferred` (numbered if
/// taken), declared for it.
fn prefix_for(
    scope: &mut Vec<(String, String)>,
    declarations: &mut String,
    uri: &str,
    preferred: &str,
    indent: &str,
) -> String {
    let bound = scope
        .iter()
        .rev()
        .find(|(prefix, bound)| {
            bound == uri && is_prefix(prefix) && resolve(scope, prefix) == Some(uri)
        })
        .map(|(prefix, _)| prefix.clone());
    if let Some(prefix) = bound {
        return prefix;
    }
    let mut prefix = preferred.to_owned();
    let mut number = 1;
    while resolve(scope, &prefix).is_some() || prefix.eq_ignore_ascii_case("xml") {
        number += 1;
        prefix = format!("{preferred}{number}");
    }
    declarations.push_str(&format!("\n{indent}   xmlns:{prefix}=\"{}\"", escape(uri)));
    scope.push((prefix.clone(), uri.to_owned()));
    prefix
}

/// Where new lines go at the end of an element's content: after the last
/// line break of its trailing whitespace, else at the very end, on lines
/// of their own.
fn insertion(
    text: &str,
    content: &Range<usize>,
    body: String,
    indent: &str,
) -> (Range<usize>, String) {
    let inner = &text[content.clone()];
    let kept = inner.trim_end().len();
    match inner[kept..].rfind('\n') {
        Some(at) => {
            let at = content.start + kept + at + 1;
            (at..at, body)
        }
        None => (content.end..content.end, format!("\n{body}{indent}")),
    }
}

/// `span` widened over the indentation and line break before it, when only
/// those separate it from the previous line.
fn with_indentation(text: &str, span: &Range<usize>) -> Range<usize> {
    let before = text[..span.start].trim_end_matches([' ', '\t']);
    let start = match before.strip_suffix('\n') {
        Some(line) => line.strip_suffix('\r').unwrap_or(line).len(),
        None => span.start,
    };
    start..span.end
}

/// The spaces and tabs before `at` on its line, if nothing else is.
fn line_indent(text: &str, at: usize) -> String {
    let line = text[..at].rfind('\n').map_or(0, |at| at + 1);
    let indent = &text[line..at];
    if indent.chars().all(|c| c == ' ' || c == '\t') {
        indent.to_owned()
    } else {
        String::new()
    }
}

/// XML character data: markup characters escaped, and characters XML 1.0
/// does not allow dropped.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars().filter(|&c| is_xml_char(c)) {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            character => out.push(character),
        }
    }
    out
}

#[cfg(test)]
mod tests;
