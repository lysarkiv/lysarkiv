//! A minimal, bounded XMP reader (ISO 16684-1): a namespace-aware XML
//! subset (elements, attributes, text, CDATA, the predefined and numeric
//! entities; no DTDs) and the RDF forms XMP uses for simple values, arrays
//! (`rdf:Bag`, `rdf:Seq`) and language alternatives (`rdf:Alt`, preferring
//! `x-default`). Malformed or oversized packets read as `None`.

use photo_metadata::{Descriptive, GpsPosition};

use super::limits::{MAX_DEPTH, MAX_ELEMENTS, MAX_LIST, MAX_XMP};

const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const XML: &str = "http://www.w3.org/XML/1998/namespace";
const DC: &str = "http://purl.org/dc/elements/1.1/";
const PHOTOSHOP: &str = "http://ns.adobe.com/photoshop/1.0/";
const IPTC_CORE: &str = "http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/";
const LIGHTROOM: &str = "http://ns.adobe.com/lightroom/1.0/";
const XMP_BASIC: &str = "http://ns.adobe.com/xap/1.0/";
const EXIF: &str = "http://ns.adobe.com/exif/1.0/";

pub(crate) mod merge;

pub(crate) fn gps(packet: &[u8]) -> Option<GpsPosition> {
    let properties = properties(packet)?;
    let text = |name| {
        properties.iter().find_map(|property| {
            if property.namespace == EXIF
                && property.name == name
                && let XmpValue::Text(text) = &property.value
            {
                return Some(text.as_str());
            }
            None
        })
    };
    let altitude_m = text("GPSAltitude")
        .and_then(rational)
        .filter(|altitude| *altitude >= 0.0)
        .and_then(
            |altitude| match text("GPSAltitudeRef").unwrap_or("0").trim() {
                "0" => Some(altitude),
                "1" => Some(-altitude),
                _ => None,
            },
        );
    Some(GpsPosition {
        latitude: coordinate(text("GPSLatitude")?, true)?,
        longitude: coordinate(text("GPSLongitude")?, false)?,
        altitude_m,
    })
}

fn rational(value: &str) -> Option<f64> {
    let value = value.trim();
    let number = match value.split_once('/') {
        Some((a, b)) => a.parse::<f64>().ok()? / b.parse::<f64>().ok()?,
        None => value.parse().ok()?,
    };
    number.is_finite().then_some(number)
}

fn coordinate(value: &str, latitude: bool) -> Option<f64> {
    let value = value.trim();
    let (number, direction) = value.split_at_checked(value.len().checked_sub(1)?)?;
    let sign = match (latitude, direction) {
        (true, "N") | (false, "E") => 1.0,
        (true, "S") | (false, "W") => -1.0,
        _ => return None,
    };
    let mut parts = number.split(',');
    let degrees = parts.next()?.parse::<f64>().ok()?;
    let minutes = parts.next()?.parse::<f64>().ok()?;
    let seconds = parts
        .next()
        .map(str::parse::<f64>)
        .transpose()
        .ok()?
        .unwrap_or(0.0);
    if parts.next().is_some()
        || !degrees.is_finite()
        || degrees.fract() != 0.0
        || degrees < 0.0
        || !(0.0..60.0).contains(&minutes)
        || !(0.0..60.0).contains(&seconds)
    {
        return None;
    }
    let position = degrees + minutes / 60.0 + seconds / 3600.0;
    (position <= if latitude { 90.0 } else { 180.0 }).then_some(sign * position)
}

/// The descriptive fields of an XMP packet.
pub(crate) fn read(packet: &[u8]) -> Option<Descriptive> {
    if packet.len() > MAX_XMP {
        return None;
    }
    let packet = packet.strip_prefix(b"\xef\xbb\xbf").unwrap_or(packet);
    let root = parse(std::str::from_utf8(packet).ok()?)?;
    let mut properties = Properties::default();
    collect(&root, &mut properties);
    Some(properties.descriptive())
}

#[derive(Debug, PartialEq)]
struct Name {
    namespace: String,
    local: String,
}

impl Name {
    fn is(&self, namespace: &str, local: &str) -> bool {
        self.namespace == namespace && self.local == local
    }
}

#[derive(Debug)]
struct Element {
    name: Name,
    attributes: Vec<(Name, String)>,
    children: Vec<Node>,
    /// Where the element was in the parsed text, for the sidecar writer
    /// ([`merge`]), which edits a packet in place.
    at: Spans,
}

/// Byte ranges of an element in the parsed text.
#[derive(Debug, Default)]
struct Spans {
    /// The tag name as written, with its prefix.
    raw: String,
    /// The namespace declarations the start tag made: `(prefix, uri)`.
    declared: Vec<(String, String)>,
    /// From `<` to the end of the end tag (or of `/>`).
    whole: std::ops::Range<usize>,
    /// Each attribute's range, parallel to `attributes`, from the
    /// whitespace before its name to its closing quote.
    attributes: Vec<std::ops::Range<usize>>,
    /// Just past the start tag's last attribute (or its name).
    attributes_end: usize,
    /// Between the start and end tags; `None` for an empty element.
    content: Option<std::ops::Range<usize>>,
}

#[derive(Debug)]
enum Node {
    Element(Element),
    Text(String),
}

impl Element {
    fn attribute(&self, namespace: &str, local: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(name, _)| name.is(namespace, local))
            .map(|(_, value)| value.as_str())
    }

    fn elements(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(|node| match node {
            Node::Element(element) => Some(element),
            Node::Text(_) => None,
        })
    }

    fn text(&self) -> String {
        self.children
            .iter()
            .filter_map(|node| match node {
                Node::Text(text) => Some(text.as_str()),
                Node::Element(_) => None,
            })
            .collect()
    }
}

/// An open element during parsing: the element, its raw tag name and the
/// namespace declarations it made.
struct Open {
    element: Element,
    raw: String,
    declared: Vec<(String, String)>,
}

fn parse(text: &str) -> Option<Element> {
    let mut stack: Vec<Open> = Vec::new();
    let mut root = None;
    let mut elements = 0_usize;
    let mut rest = text;
    let offset = |rest: &str| text.len() - rest.len();
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("<?") {
            rest = &after[after.find("?>")? + 2..];
        } else if let Some(after) = rest.strip_prefix("<!--") {
            rest = &after[after.find("-->")? + 3..];
        } else if let Some(after) = rest.strip_prefix("<![CDATA[") {
            let end = after.find("]]>")?;
            stack
                .last_mut()?
                .element
                .children
                .push(Node::Text(after[..end].to_owned()));
            rest = &after[end + 3..];
        } else if rest.starts_with("<!") {
            // DOCTYPE and entity declarations are not XMP.
            return None;
        } else if let Some(after) = rest.strip_prefix("</") {
            let end = after.find('>')?;
            let mut open = stack.pop()?;
            if after[..end].trim_end() != open.raw {
                return None;
            }
            if let Some(content) = &mut open.element.at.content {
                content.end = offset(rest);
            }
            open.element.at.whole.end = offset(&after[end + 1..]);
            attach(&mut stack, &mut root, open.element)?;
            rest = &after[end + 1..];
        } else if let Some(after) = rest.strip_prefix('<') {
            elements += 1;
            if elements > MAX_ELEMENTS || stack.len() >= MAX_DEPTH || root.is_some() {
                return None;
            }
            let (mut open, empty, after) = start_tag(after, offset(after), &stack)?;
            open.element.at.whole = offset(rest)..offset(after);
            if !empty {
                open.element.at.content = Some(offset(after)..offset(after));
            }
            if empty {
                attach(&mut stack, &mut root, open.element)?;
            } else {
                stack.push(open);
            }
            rest = after;
        } else {
            let end = rest.find('<').unwrap_or(rest.len());
            let text = unescape(&rest[..end])?;
            match stack.last_mut() {
                Some(open) => open.element.children.push(Node::Text(text)),
                None if text.trim().is_empty() => {}
                None => return None,
            }
            rest = &rest[end..];
        }
    }
    if stack.is_empty() { root } else { None }
}

fn attach(stack: &mut [Open], root: &mut Option<Element>, element: Element) -> Option<()> {
    match stack.last_mut() {
        Some(parent) => parent.element.children.push(Node::Element(element)),
        None => *root = Some(element),
    }
    Some(())
}

fn is_name_end(c: char) -> bool {
    c.is_whitespace() || matches!(c, '/' | '>' | '=')
}

/// Parses a start tag after its `<`, which starts at `base` in the parsed
/// text: the element, whether it was empty (`/>`), and the text after it.
fn start_tag<'t>(text: &'t str, base: usize, stack: &[Open]) -> Option<(Open, bool, &'t str)> {
    let at = |rest: &str| base + text.len() - rest.len();
    let end = text.find(is_name_end).unwrap_or(text.len());
    let raw = &text[..end];
    if raw.is_empty() {
        return None;
    }
    let mut rest = &text[end..];
    let mut raw_attributes = Vec::new();
    let mut attribute_spans = Vec::new();
    let mut attributes_end = at(rest);
    let empty = loop {
        let before = at(rest);
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix("/>") {
            rest = after;
            break true;
        }
        if let Some(after) = rest.strip_prefix('>') {
            rest = after;
            break false;
        }
        let end = rest.find(is_name_end)?;
        let name = &rest[..end];
        if name.is_empty() {
            return None;
        }
        rest = rest[end..].trim_start().strip_prefix('=')?.trim_start();
        let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        rest = &rest[1..];
        let close = rest.find(quote)?;
        let value = &rest[..close];
        if value.contains('<') {
            return None;
        }
        raw_attributes.push((name, unescape(value)?));
        rest = &rest[close + 1..];
        attributes_end = at(rest);
        attribute_spans.push(before..attributes_end);
    };
    let declared: Vec<(String, String)> = raw_attributes
        .iter()
        .filter_map(|(name, value)| {
            if *name == "xmlns" {
                Some((String::new(), value.clone()))
            } else {
                name.strip_prefix("xmlns:")
                    .map(|prefix| (prefix.to_owned(), value.clone()))
            }
        })
        .collect();
    let resolve = |prefix: &str| -> Option<String> {
        if prefix == "xml" {
            return Some(XML.to_owned());
        }
        declared
            .iter()
            .rev()
            .chain(
                stack
                    .iter()
                    .rev()
                    .flat_map(|open| open.declared.iter().rev()),
            )
            .find(|(declared, _)| declared == prefix)
            .map(|(_, uri)| uri.clone())
    };
    let qualified = |raw: &str, default: bool| -> Option<Name> {
        Some(match raw.split_once(':') {
            Some((prefix, local)) => Name {
                namespace: resolve(prefix)?,
                local: local.to_owned(),
            },
            None => Name {
                namespace: if default {
                    resolve("").unwrap_or_default()
                } else {
                    String::new()
                },
                local: raw.to_owned(),
            },
        })
    };
    let mut attributes = Vec::new();
    let mut spans = Vec::new();
    for ((name, value), span) in raw_attributes.into_iter().zip(attribute_spans) {
        if name == "xmlns" || name.starts_with("xmlns:") {
            continue;
        }
        attributes.push((qualified(name, false)?, value));
        spans.push(span);
    }
    let element = Element {
        name: qualified(raw, true)?,
        attributes,
        children: Vec::new(),
        at: Spans {
            raw: raw.to_owned(),
            declared: declared.clone(),
            attributes: spans,
            attributes_end,
            ..Spans::default()
        },
    };
    Some((
        Open {
            element,
            raw: raw.to_owned(),
            declared,
        },
        empty,
        rest,
    ))
}

/// Replaces XML's predefined and numeric character references; any other
/// reference is malformed.
fn unescape(text: &str) -> Option<String> {
    if !text.contains('&') {
        return Some(text.to_owned());
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let end = after.find(';')?;
        let reference = &after[..end];
        let c = match reference {
            "lt" => '<',
            "gt" => '>',
            "amp" => '&',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let code = if let Some(hex) = reference.strip_prefix("#x") {
                    u32::from_str_radix(hex, 16).ok()?
                } else {
                    reference.strip_prefix('#')?.parse().ok()?
                };
                char::from_u32(code)?
            }
        };
        out.push(c);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Some(out)
}

/// A property of an XMP packet as written, for readers of other
/// namespaces (Lightroom's develop presets, #175): its namespace URI and
/// local name, and its value.
#[derive(Clone, Debug, PartialEq)]
pub struct XmpProperty {
    pub namespace: String,
    pub name: String,
    pub value: XmpValue,
}

/// An [`XmpProperty`]'s value.
#[derive(Clone, Debug, PartialEq)]
pub enum XmpValue {
    /// A simple value, from an attribute or an element's text.
    Text(String),
    /// An `rdf:Seq` or `rdf:Bag`, in order.
    List(Vec<String>),
    /// An `rdf:Alt`: `(xml:lang, text)` pairs.
    Alternative(Vec<(String, String)>),
    /// A structure, resource or other value this reader does not open.
    Structure,
}

/// Every top-level property of every `rdf:Description` directly under
/// `rdf:RDF`, in document order, without descending into structured
/// values (so a structure's own fields are not mistaken for the
/// description's). `None` when the packet is malformed or oversized.
pub(crate) fn properties(packet: &[u8]) -> Option<Vec<XmpProperty>> {
    if packet.len() > MAX_XMP {
        return None;
    }
    let packet = packet.strip_prefix(b"\xef\xbb\xbf").unwrap_or(packet);
    let root = parse(std::str::from_utf8(packet).ok()?)?;
    let mut found = Vec::new();
    top_level(&root, &mut found);
    Some(found)
}

fn top_level(element: &Element, found: &mut Vec<XmpProperty>) {
    if element.name.is(RDF, "RDF") {
        for description in element
            .elements()
            .filter(|child| child.name.is(RDF, "Description"))
        {
            for (name, value) in &description.attributes {
                if name.namespace != RDF && name.namespace != XML && !name.namespace.is_empty() {
                    found.push(XmpProperty {
                        namespace: name.namespace.clone(),
                        name: name.local.clone(),
                        value: XmpValue::Text(value.clone()),
                    });
                }
            }
            for child in description.elements() {
                found.push(XmpProperty {
                    namespace: child.name.namespace.clone(),
                    name: child.name.local.clone(),
                    value: match value(child) {
                        Some(Value::Text(text)) => XmpValue::Text(text),
                        Some(Value::List(list)) => XmpValue::List(list),
                        Some(Value::Alternative(alternatives)) => {
                            XmpValue::Alternative(alternatives)
                        }
                        None => XmpValue::Structure,
                    },
                });
            }
        }
        return;
    }
    for child in element.elements() {
        top_level(child, found);
    }
}

#[derive(Debug)]
enum Value {
    Text(String),
    List(Vec<String>),
    /// A language alternative: `(xml:lang, text)`.
    Alternative(Vec<(String, String)>),
}

#[derive(Default)]
struct Properties {
    values: Vec<(Name, Value)>,
    creator_contact: Option<Box<photo_metadata::CreatorContact>>,
}

/// Every property of every `rdf:Description` in the tree.
fn collect(element: &Element, properties: &mut Properties) {
    if element.name.is(RDF, "Description") {
        for (name, value) in &element.attributes {
            if name.namespace != RDF && name.namespace != XML && !name.namespace.is_empty() {
                properties.values.push((
                    Name {
                        namespace: name.namespace.clone(),
                        local: name.local.clone(),
                    },
                    Value::Text(value.clone()),
                ));
            }
        }
        for child in element.elements() {
            if child.name.is(IPTC_CORE, "CreatorContactInfo") {
                if properties.creator_contact.is_none() {
                    properties.creator_contact = creator_contact(child);
                }
            } else if let Some(value) = value(child) {
                properties.values.push((
                    Name {
                        namespace: child.name.namespace.clone(),
                        local: child.name.local.clone(),
                    },
                    value,
                ));
            }
        }
    }
    for child in element.elements() {
        collect(child, properties);
    }
}

fn creator_contact(property: &Element) -> Option<Box<photo_metadata::CreatorContact>> {
    let resource = property
        .elements()
        .find(|child| child.name.is(RDF, "Description"))
        .unwrap_or(property);
    let text = |local| {
        resource
            .attribute(IPTC_CORE, local)
            .and_then(super::clean)
            .or_else(|| {
                let element = resource
                    .elements()
                    .find(|child| child.name.is(IPTC_CORE, local))?;
                if let Some(uri) = element.attribute(RDF, "resource") {
                    return super::clean(uri);
                }
                element
                    .elements()
                    .next()
                    .is_none()
                    .then(|| element.text())
                    .and_then(|text| super::clean(&text))
            })
    };
    let contact = photo_metadata::CreatorContact {
        address: text("CiAdrExtadr"),
        city: text("CiAdrCity"),
        region: text("CiAdrRegion"),
        postal_code: text("CiAdrPcode"),
        country: text("CiAdrCtry"),
        email: text("CiEmailWork"),
        phone: text("CiTelWork"),
        website: text("CiUrlWork"),
    };
    (!contact.is_empty()).then(|| Box::new(contact))
}

/// A property element's simple, array or alternative value; structures and
/// resources are not read.
fn value(property: &Element) -> Option<Value> {
    if property.attribute(RDF, "resource").is_some()
        || property.attribute(RDF, "parseType").is_some()
    {
        return None;
    }
    let Some(container) = property.elements().next() else {
        return Some(Value::Text(property.text()));
    };
    let items = || {
        container
            .elements()
            .filter(|item| item.name.is(RDF, "li") && item.elements().next().is_none())
    };
    if container.name.is(RDF, "Bag") || container.name.is(RDF, "Seq") {
        let list: Vec<String> = items().map(Element::text).collect();
        (list.len() <= MAX_LIST).then_some(Value::List(list))
    } else if container.name.is(RDF, "Alt") {
        Some(Value::Alternative(
            items()
                .map(|item| {
                    (
                        item.attribute(XML, "lang").unwrap_or_default().to_owned(),
                        item.text(),
                    )
                })
                .collect(),
        ))
    } else {
        None
    }
}

impl Properties {
    fn get(&self, namespace: &str, local: &str) -> Option<&Value> {
        self.values
            .iter()
            .find(|(name, _)| name.is(namespace, local))
            .map(|(_, value)| value)
    }

    fn text(&self, namespace: &str, local: &str) -> Option<String> {
        let text = match self.get(namespace, local)? {
            Value::Text(text) => text.as_str(),
            Value::List(list) => list.first()?.as_str(),
            Value::Alternative(alternatives) => alternatives
                .iter()
                .find(|(lang, _)| lang.eq_ignore_ascii_case("x-default"))
                .or_else(|| alternatives.first())
                .map(|(_, text)| text.as_str())?,
        };
        super::clean(text)
    }

    fn list(&self, namespace: &str, local: &str) -> Vec<String> {
        match self.get(namespace, local) {
            Some(Value::List(list)) => list.iter().filter_map(|item| super::clean(item)).collect(),
            Some(_) => self.text(namespace, local).into_iter().collect(),
            None => Vec::new(),
        }
    }

    fn descriptive(mut self) -> Descriptive {
        let mut descriptive = Descriptive {
            title: self.text(DC, "title"),
            headline: self.text(PHOTOSHOP, "Headline"),
            caption: self.text(DC, "description"),
            keywords: self.list(DC, "subject"),
            hierarchical_keywords: self.list(LIGHTROOM, "hierarchicalSubject"),
            creators: self.list(DC, "creator"),
            copyright: self.text(DC, "rights"),
            creator_contact: self.creator_contact.take(),
            rating: self
                .text(XMP_BASIC, "Rating")
                .and_then(|rating| rating.parse::<f64>().ok())
                .filter(|rating| (-1.0..=5.0).contains(rating) && rating.fract() == 0.0)
                .map(|rating| rating.round() as i32),
            label: self.text(XMP_BASIC, "Label"),
            ..Descriptive::default()
        };
        let location = &mut descriptive.location;
        location.sublocation = self.text(IPTC_CORE, "Location");
        location.city = self.text(PHOTOSHOP, "City");
        location.state = self.text(PHOTOSHOP, "State");
        location.country = self.text(PHOTOSHOP, "Country");
        location.country_code = self.text(IPTC_CORE, "CountryCode");
        descriptive
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn gps_uses_namespace_coordinates_and_bounded_numbers() {
        let packet = |latitude: &str, longitude: &str, altitude: &str| {
            format!(
                r#"<rdf:RDF xmlns:rdf="{RDF}"><rdf:Description xmlns:e="{EXIF}"
                e:GPSLatitude="{latitude}" e:GPSLongitude="{longitude}"
                e:GPSAltitude="{altitude}" e:GPSAltitudeRef="1"/></rdf:RDF>"#
            )
        };
        let position = gps(packet("55,40.5N", "12,30,30W", "7/2").as_bytes()).unwrap();
        assert_eq!(position.latitude, 55.675);
        assert!((position.longitude + 12.508333333333333).abs() < 1e-10);
        assert_eq!(position.altitude_m, Some(-3.5));
        for (lat, lon) in [
            ("91,0N", "12,0E"),
            ("90,0.1N", "12,0E"),
            ("55,60N", "12,0E"),
            ("NaN,0N", "12,0E"),
            ("-1,0N", "12,0E"),
            ("55,0E", "12,0N"),
            ("55,0N", "181,0E"),
            ("55,0N", "12,0,60E"),
            ("55,0N", "12,0,0,0E"),
            ("55,0N", "12,NaNE"),
            ("55,0N", "x"),
            ("55,0N", "12,0\u{e6}"),
        ] {
            assert_eq!(gps(packet(lat, lon, "0").as_bytes()), None, "{lat}, {lon}");
        }
        assert_eq!(
            gps(packet("0,0S", "180,0W", "1/0").as_bytes())
                .unwrap()
                .altitude_m,
            None
        );
        assert!(gps(b"<!DOCTYPE x><x/>").is_none());
    }

    pub(crate) const PACKET: &str = r#"<?xpacket begin="﻿" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/"
    xmlns:Iptc4xmpCore="http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/"
    xmp:Rating="3" xmp:Label="Red"
    photoshop:City="New York" photoshop:Country="USA"
    Iptc4xmpCore:Location="Brooklyn Bridge">
   <photoshop:Headline>Bridge &amp; river</photoshop:Headline>
   <Iptc4xmpCore:CountryCode>USA</Iptc4xmpCore:CountryCode>
  </rdf:Description>
  <rdf:Description rdf:about="" xmlns:d="http://purl.org/dc/elements/1.1/"
    xmlns:lr="http://ns.adobe.com/lightroom/1.0/">
   <d:title><rdf:Alt>
     <rdf:li xml:lang="da">Broen</rdf:li>
     <rdf:li xml:lang="x-default">The bridge</rdf:li>
   </rdf:Alt></d:title>
   <d:description><rdf:Alt><rdf:li xml:lang="x-default"><![CDATA[Morning <light>]]></rdf:li></rdf:Alt></d:description>
   <d:subject><rdf:Bag><rdf:li>New York</rdf:li><rdf:li>Places</rdf:li><rdf:li>&#x55;SA</rdf:li></rdf:Bag></d:subject>
   <d:creator><rdf:Seq><rdf:li>Thomas Kjær</rdf:li></rdf:Seq></d:creator>
   <d:rights><rdf:Alt><rdf:li xml:lang="x-default">© Thomas</rdf:li></rdf:Alt></d:rights>
   <lr:hierarchicalSubject><rdf:Bag><rdf:li>Places|USA|New York</rdf:li></rdf:Bag></lr:hierarchicalSubject>
   <!-- a comment -->
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>"#;

    #[test]
    fn reads_only_bounded_creator_contact_fields() {
        let packet = |email: &str| {
            format!(
                r#"
            <rdf:RDF xmlns:rdf="{RDF}" xmlns:c="{IPTC_CORE}">
                <rdf:Description>
                    <c:CiTelWork>Not a creator contact</c:CiTelWork>
                    <c:CreatorContactInfo>
                        <rdf:Description c:CiEmailWork="{email}" c:CiAdrCity="Odense">
                            <c:CiUrlWork rdf:resource="https://example.invalid/"/>
                        </rdf:Description>
                    </c:CreatorContactInfo>
                </rdf:Description>
            </rdf:RDF>"#
            )
        };
        let parsed = |email| {
            read(packet(email).as_bytes())
                .unwrap()
                .creator_contact
                .unwrap()
        };
        let valid = parsed("photos@example.invalid");
        assert_eq!(valid.email.as_deref(), Some("photos@example.invalid"));
        assert_eq!(valid.city.as_deref(), Some("Odense"));
        assert_eq!(valid.website.as_deref(), Some("https://example.invalid/"));
        assert!(valid.phone.is_none());
        assert!(
            parsed(&"x".repeat(super::super::limits::MAX_TEXT + 1))
                .email
                .is_none()
        );
        let malformed = packet("test").replace("</c:CreatorContactInfo>", "</c:Unknown>");
        assert!(read(malformed.as_bytes()).is_none());
    }

    #[test]
    fn reads_descriptive_fields_from_attributes_and_elements() {
        let descriptive = read(PACKET.as_bytes()).expect("packet");
        assert_eq!(descriptive.title.as_deref(), Some("The bridge"));
        assert_eq!(descriptive.caption.as_deref(), Some("Morning <light>"));
        assert_eq!(descriptive.headline.as_deref(), Some("Bridge & river"));
        assert_eq!(descriptive.keywords, ["New York", "Places", "USA"]);
        assert_eq!(descriptive.hierarchical_keywords, ["Places|USA|New York"]);
        assert_eq!(descriptive.creators, ["Thomas Kjær"]);
        assert_eq!(descriptive.copyright.as_deref(), Some("© Thomas"));
        assert_eq!(descriptive.rating, Some(3));
        assert_eq!(descriptive.label.as_deref(), Some("Red"));
        assert_eq!(
            descriptive.location.summary().as_deref(),
            Some("Brooklyn Bridge, New York, USA")
        );
        assert_eq!(descriptive.location.country_code.as_deref(), Some("USA"));
    }

    #[test]
    fn properties_are_the_top_level_ones_in_order_with_structures_unopened() {
        let packet = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 <rdf:Description rdf:about="" xmlns:s="urn:example:s/" s:Amount="+12" s:Name="Top">
  <s:Points><rdf:Seq><rdf:li>0, 0</rdf:li><rdf:li>64, 70</rdf:li></rdf:Seq></s:Points>
  <s:Title><rdf:Alt><rdf:li xml:lang="x-default">Look</rdf:li></rdf:Alt></s:Title>
  <s:Look><rdf:Description s:Name="Inner"/></s:Look>
  <s:Plain>7</s:Plain>
 </rdf:Description>
</rdf:RDF></x:xmpmeta>"#;
        let found = properties(packet.as_bytes()).expect("packet");
        let named: Vec<(&str, &XmpValue)> = found
            .iter()
            .map(|property| {
                assert_eq!(property.namespace, "urn:example:s/");
                (property.name.as_str(), &property.value)
            })
            .collect();
        assert_eq!(
            named,
            [
                ("Amount", &XmpValue::Text("+12".to_owned())),
                ("Name", &XmpValue::Text("Top".to_owned())),
                (
                    "Points",
                    &XmpValue::List(vec!["0, 0".to_owned(), "64, 70".to_owned()])
                ),
                (
                    "Title",
                    &XmpValue::Alternative(vec![("x-default".to_owned(), "Look".to_owned())])
                ),
                ("Look", &XmpValue::Structure),
                ("Plain", &XmpValue::Text("7".to_owned())),
            ]
        );
        assert_eq!(properties(b"<a>"), None);
    }

    #[test]
    fn a_packet_without_descriptive_fields_is_empty_not_absent() {
        let packet = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about=""/></rdf:RDF></x:xmpmeta>"#;
        assert_eq!(read(packet.as_bytes()), Some(Descriptive::default()));
    }

    #[test]
    fn malformed_packets_are_absent() {
        for packet in [
            "",
            "<",
            "<a>",
            "<a></b>",
            "</a>",
            "<a/><b/>",
            "text",
            "<a b='1>",
            "<a b=1/>",
            "<a>&unknown;</a>",
            "<a>&#xD800;</a>",
            "<a>&amp</a>",
            "<p:a/>",
            "<!DOCTYPE a [<!ENTITY e 'x'>]><a>&e;</a>",
            "<a><!-- open </a>",
            "<?xpacket",
            "<a><![CDATA[x</a>",
        ] {
            assert_eq!(read(packet.as_bytes()), None, "{packet}");
        }
        assert_eq!(read(b"<a>\xff</a>"), None);
        let deep = "<a>".repeat(MAX_DEPTH + 1) + &"</a>".repeat(MAX_DEPTH + 1);
        assert_eq!(read(deep.as_bytes()), None);
        let huge = vec![b' '; MAX_XMP + 1];
        assert_eq!(read(&huge), None);
        let bad_rating = PACKET.replace("xmp:Rating=\"3\"", "xmp:Rating=\"99\"");
        assert_eq!(read(bad_rating.as_bytes()).expect("packet").rating, None);
        let fractional = PACKET.replace("xmp:Rating=\"3\"", "xmp:Rating=\"0.6\"");
        assert_eq!(read(fractional.as_bytes()).expect("packet").rating, None);
    }

    #[test]
    fn every_truncation_is_absent_or_partial_without_panicking() {
        let bytes = PACKET.as_bytes();
        for length in 0..bytes.len() {
            let _ = read(&bytes[..length]);
        }
    }
}
