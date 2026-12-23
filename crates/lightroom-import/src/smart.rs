//! Lightroom's smart collections (#228 step 5): their stored rules, a Lua
//! table, read into [`SmartGroup`], and mapped to this catalog's
//! [`CollectionRules`] when every rule has an equivalent here. One that does
//! not keeps the collection out of the import, and the dry run lists it with
//! that rule and why.

use catalog_sqlite::{
    CollectionRule, CollectionRules, DateUnit, RuleEntry, RuleField, RuleMatch, RuleOp,
};
use serde_json::{Value, json};

use crate::catalog::SmartRule;

/// Rules as Lightroom nests them: `combine` is `intersect` (all),
/// `union` (any) or `exclude` (none of them).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SmartGroup {
    pub combine: String,
    pub entries: Vec<SmartEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SmartEntry {
    Rule(SmartRule),
    Group(SmartGroup),
}

impl SmartGroup {
    /// Every rule, those in groups included, in order.
    pub fn rules(&self) -> Vec<&SmartRule> {
        let mut rules = Vec::new();
        for entry in &self.entries {
            match entry {
                SmartEntry::Rule(rule) => rules.push(rule),
                SmartEntry::Group(group) => rules.extend(group.rules()),
            }
        }
        rules
    }
}

/// Why a smart collection was not imported: its first rule without an
/// equivalent here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unmapped {
    /// The rule, as Lightroom stores it: `hasGPSData == true`.
    pub rule: String,
    pub reason: &'static str,
}

impl std::fmt::Display for Unmapped {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.rule.is_empty() {
            formatter.write_str(self.reason)
        } else {
            write!(formatter, "{} ({})", self.rule, self.reason)
        }
    }
}

/// A Lua value, as far as Lightroom's stored rules need one.
#[derive(Clone, Debug, PartialEq)]
enum Lua {
    Nil,
    Bool(bool),
    Number(f64),
    Text(String),
    Table {
        items: Vec<Lua>,
        fields: Vec<(String, Lua)>,
    },
}

impl Lua {
    fn field(&self, name: &str) -> Option<&Lua> {
        match self {
            Self::Table { fields, .. } => fields
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    /// As text: strings as they are, numbers without a needless `.0`.
    fn text(&self) -> String {
        match self {
            Self::Nil | Self::Table { .. } => String::new(),
            Self::Bool(value) => value.to_string(),
            Self::Number(value) if value.fract() == 0.0 && value.abs() < 1e15 => {
                format!("{}", *value as i64)
            }
            Self::Number(value) => value.to_string(),
            Self::Text(text) => text.clone(),
        }
    }
}

struct Parser<'a> {
    text: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    fn skip_space(&mut self) {
        loop {
            while self.text.get(self.at).is_some_and(u8::is_ascii_whitespace) {
                self.at += 1;
            }
            if self.text[self.at..].starts_with(b"--") {
                while self.text.get(self.at).is_some_and(|byte| *byte != b'\n') {
                    self.at += 1;
                }
            } else {
                return;
            }
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_space();
        self.text.get(self.at).copied()
    }

    fn eat(&mut self, byte: u8) -> bool {
        if self.peek() == Some(byte) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn name(&mut self) -> Option<String> {
        self.skip_space();
        let start = self.at;
        while self
            .text
            .get(self.at)
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        {
            self.at += 1;
        }
        (self.at > start && !self.text[start].is_ascii_digit())
            .then(|| String::from_utf8_lossy(&self.text[start..self.at]).into_owned())
            .or_else(|| {
                self.at = start;
                None
            })
    }

    fn value(&mut self, depth: usize) -> Option<Lua> {
        if depth > 16 {
            return None;
        }
        match self.peek()? {
            b'{' => self.table(depth),
            b'"' | b'\'' => self.string().map(Lua::Text),
            b'-' | b'.' | b'0'..=b'9' => self.number().map(Lua::Number),
            _ => match self.name()?.as_str() {
                "true" => Some(Lua::Bool(true)),
                "false" => Some(Lua::Bool(false)),
                "nil" => Some(Lua::Nil),
                _ => None,
            },
        }
    }

    fn string(&mut self) -> Option<String> {
        let quote = self.text[self.at];
        self.at += 1;
        let mut bytes = Vec::new();
        loop {
            let byte = *self.text.get(self.at)?;
            self.at += 1;
            match byte {
                b'\\' => {
                    let escaped = *self.text.get(self.at)?;
                    self.at += 1;
                    bytes.push(match escaped {
                        b'n' => b'\n',
                        b't' => b'\t',
                        b'r' => b'\r',
                        other => other,
                    });
                }
                byte if byte == quote => break,
                byte => bytes.push(byte),
            }
        }
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn number(&mut self) -> Option<f64> {
        let start = self.at;
        while self.text.get(self.at).is_some_and(|byte| {
            byte.is_ascii_digit() || matches!(byte, b'-' | b'+' | b'.' | b'e' | b'E')
        }) {
            self.at += 1;
        }
        std::str::from_utf8(&self.text[start..self.at])
            .ok()?
            .parse()
            .ok()
    }

    fn table(&mut self, depth: usize) -> Option<Lua> {
        self.at += 1;
        let (mut items, mut fields) = (Vec::new(), Vec::new());
        loop {
            if self.eat(b'}') {
                return Some(Lua::Table { items, fields });
            }
            let start = self.at;
            let key = if self.eat(b'[') {
                let key = self.value(depth + 1)?.text();
                if !self.eat(b']') || !self.eat(b'=') {
                    return None;
                }
                Some(key)
            } else if let Some(name) = self.name() {
                if self.eat(b'=') {
                    Some(name)
                } else {
                    self.at = start;
                    None
                }
            } else {
                None
            };
            let value = self.value(depth + 1)?;
            match key {
                Some(key) => fields.push((key, value)),
                None => items.push(value),
            }
            if !self.eat(b',') && !self.eat(b';') {
                return self.eat(b'}').then_some(Lua::Table { items, fields });
            }
        }
    }
}

/// Reads a smart collection's stored content (`s = { … }`). `None` when it
/// is not a table this reads.
pub fn smart_group(content: &str) -> Option<SmartGroup> {
    let start = content.find('{')?;
    let mut parser = Parser {
        text: content.as_bytes(),
        at: start,
    };
    group(&parser.value(0)?)
}

fn group(table: &Lua) -> Option<SmartGroup> {
    let Lua::Table { items, .. } = table else {
        return None;
    };
    let mut entries = Vec::new();
    for item in items {
        if item.field("criteria").is_some() {
            let text = |name: &str| item.field(name).map(Lua::text).unwrap_or_default();
            entries.push(SmartEntry::Rule(SmartRule {
                criteria: text("criteria"),
                operation: text("operation"),
                value: text("value"),
                value2: text("value2"),
                units: text("value_units"),
            }));
        } else if let Some(inner) = group(item) {
            entries.push(SmartEntry::Group(inner));
        }
    }
    Some(SmartGroup {
        combine: table
            .field("combine")
            .map(Lua::text)
            .unwrap_or_else(|| "intersect".to_owned()),
        entries,
    })
}

/// Maps Lightroom's rules to this catalog's, or says which rule does not
/// map and why.
pub fn map_smart(smart: &SmartGroup) -> Result<CollectionRules, Unmapped> {
    let matching = combine(smart, None)?;
    let mut entries = Vec::with_capacity(smart.entries.len());
    for entry in &smart.entries {
        entries.push(match entry {
            SmartEntry::Rule(rule) => RuleEntry::Rule(map_rule(rule)?),
            SmartEntry::Group(group) => {
                let first = group.rules().first().map(|rule| (*rule).clone());
                let matching = combine(group, first.as_ref())?;
                let mut rules = Vec::with_capacity(group.entries.len());
                for entry in &group.entries {
                    match entry {
                        SmartEntry::Rule(rule) => rules.push(map_rule(rule)?),
                        SmartEntry::Group(inner) => {
                            return Err(Unmapped {
                                rule: inner
                                    .rules()
                                    .first()
                                    .map_or_else(String::new, ToString::to_string),
                                reason: "groups nest one level here",
                            });
                        }
                    }
                }
                RuleEntry::Group { matching, rules }
            }
        });
    }
    Ok(CollectionRules { matching, entries })
}

fn combine(group: &SmartGroup, first: Option<&SmartRule>) -> Result<RuleMatch, Unmapped> {
    match group.combine.as_str() {
        "intersect" | "" => Ok(RuleMatch::All),
        "union" => Ok(RuleMatch::Any),
        other => Err(Unmapped {
            rule: first.map_or_else(|| format!("combine = {other}"), ToString::to_string),
            reason: "\u{201c}none of\u{201d} groups have no equivalent here",
        }),
    }
}

fn map_rule(rule: &SmartRule) -> Result<CollectionRule, Unmapped> {
    let unmapped = |reason: &'static str| Unmapped {
        rule: rule.to_string(),
        reason,
    };
    let op = rule.operation.as_str();
    let value = rule.value.trim();
    let new = |field, op, value: Value| Ok(CollectionRule::new(field, op, value));
    match rule.criteria.as_str() {
        "rating" => {
            let rating: i64 = value
                .parse::<f64>()
                .map_err(|_| unmapped("not a rating"))?
                .round() as i64;
            let (op, rating) = match op {
                "==" => (RuleOp::Eq, rating),
                "!=" => (RuleOp::Ne, rating),
                ">=" => (RuleOp::Gte, rating),
                "<=" => (RuleOp::Lte, rating),
                ">" => (RuleOp::Gte, rating + 1),
                "<" => (RuleOp::Lte, rating - 1),
                _ => return Err(unmapped("this comparison has no equivalent here")),
            };
            if !(0..=5).contains(&rating) {
                return Err(unmapped("no rating matches it"));
            }
            new(RuleField::Rating, op, json!(rating))
        }
        "pick" => {
            let flag = match value {
                "1" => "picked",
                "0" => "unflagged",
                "-1" => "rejected",
                _ => return Err(unmapped("not a flag")),
            };
            let op = match op {
                "==" => RuleOp::Is,
                "!=" => RuleOp::IsNot,
                _ => return Err(unmapped("this comparison has no equivalent here")),
            };
            new(RuleField::Flag, op, json!(flag))
        }
        "labelColor" => {
            let label = value
                .parse::<usize>()
                .ok()
                .and_then(|index| catalog_sqlite::LABEL_VALUES.get(index))
                .ok_or_else(|| unmapped("this label has no equivalent here"))?;
            let op = match op {
                "==" => RuleOp::Is,
                "!=" => RuleOp::IsNot,
                _ => return Err(unmapped("this comparison has no equivalent here")),
            };
            new(RuleField::Label, op, json!(label))
        }
        "captureTime" => capture_time(rule).map_err(unmapped),
        "keywords" => match op {
            "empty" => new(RuleField::Keyword, RuleOp::None, Value::Null),
            "notEmpty" => new(RuleField::Keyword, RuleOp::Any, Value::Null),
            _ => {
                let op = text_op(op, value).map_err(unmapped)?;
                if !RuleField::Keyword.ops().contains(&op) {
                    return Err(unmapped("this comparison has no equivalent here"));
                }
                new(RuleField::Keyword, op, json!(value))
            }
        },
        "fileFormat" => {
            let format = match value {
                // format-list: ok (Lightroom's format names, not extensions)
                "RAW" => "raw",
                "DNG" => "dng",
                "JPG" => "jpg",
                "TIFF" => "tif",
                "PSD" => "psd",
                "PNG" => "png",
                "HEIC" => "heic",
                "VIDEO" => return Err(unmapped("videos are not added to the archive")),
                _ => return Err(unmapped("this file type has no equivalent here")),
            };
            let op = match op {
                "==" => RuleOp::Is,
                "!=" => RuleOp::IsNot,
                _ => return Err(unmapped("this comparison has no equivalent here")),
            };
            new(RuleField::Format, op, json!(format))
        }
        "filename" => text_rule(RuleField::FileName, rule).map_err(unmapped),
        "title" => text_rule(RuleField::Title, rule).map_err(unmapped),
        "caption" => text_rule(RuleField::Caption, rule).map_err(unmapped),
        "lens" => text_rule(RuleField::Lens, rule).map_err(unmapped),
        // Lightroom's camera is the model; ours is make and model.
        "camera" if op == "==" => new(
            RuleField::Camera,
            RuleOp::EndsWith,
            json!(non_empty(value).map_err(unmapped)?),
        ),
        "camera" => text_rule(RuleField::Camera, rule).map_err(unmapped),
        "isoSpeedRating" => number_rule(RuleField::Iso, rule).map_err(unmapped),
        "focalLength" => number_rule(RuleField::FocalLength, rule).map_err(unmapped),
        "aperture" => number_rule(RuleField::Aperture, rule).map_err(unmapped),
        "touchTime" => Err(unmapped("edit times are not kept here")),
        "hasGPSData" | "gps" | "gpsLocation" => Err(unmapped("GPS data is not kept here")),
        "hasAdjustments" => Err(unmapped("Lightroom's adjustments are not imported")),
        "collection" => Err(unmapped("collections named in rules are not looked up")),
        "folder" => Err(unmapped("folders named in rules are not looked up")),
        _ => Err(unmapped("no equivalent here")),
    }
}

fn non_empty(value: &str) -> Result<&str, &'static str> {
    if value.trim().is_empty() {
        Err("the rule has no value")
    } else {
        Ok(value)
    }
}

/// Lightroom's text operators. Its `!` (not) and `+` (start of a word)
/// prefixes have no equivalent.
fn text_op(op: &str, value: &str) -> Result<RuleOp, &'static str> {
    if value
        .split_whitespace()
        .any(|word| word.starts_with('!') || word.starts_with('+'))
    {
        return Err("! and + in words have no equivalent here");
    }
    non_empty(value)?;
    Ok(match op {
        "any" => RuleOp::Contains,
        "all" => RuleOp::ContainsAll,
        "noneOf" => RuleOp::NotContains,
        "beginsWith" => RuleOp::StartsWith,
        "endsWith" => RuleOp::EndsWith,
        "==" => RuleOp::Is,
        "!=" => RuleOp::IsNot,
        "words" => return Err("whole-word matching has no equivalent here"),
        _ => return Err("this comparison has no equivalent here"),
    })
}

fn text_rule(field: RuleField, rule: &SmartRule) -> Result<CollectionRule, &'static str> {
    let op = match rule.operation.as_str() {
        "empty" => RuleOp::Empty,
        "notEmpty" => RuleOp::NotEmpty,
        op => text_op(op, &rule.value)?,
    };
    let value = if op.values() == 0 {
        Value::Null
    } else {
        json!(rule.value.trim())
    };
    Ok(CollectionRule::new(field, op, value))
}

fn number_rule(field: RuleField, rule: &SmartRule) -> Result<CollectionRule, &'static str> {
    let parse = |value: &str| {
        value
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite() && *value >= 0.0)
            .ok_or("not a number")
    };
    let value = parse(&rule.value)?;
    let op = match rule.operation.as_str() {
        "==" => RuleOp::Eq,
        ">=" => RuleOp::Gte,
        "<=" => RuleOp::Lte,
        "in" => {
            let mut mapped = CollectionRule::new(field, RuleOp::Between, json!(value));
            mapped.value2 = json!(parse(&rule.value2)?);
            return Ok(mapped);
        }
        _ => return Err("this comparison has no equivalent here"),
    };
    Ok(CollectionRule::new(field, op, json!(value)))
}

fn capture_time(rule: &SmartRule) -> Result<CollectionRule, &'static str> {
    let day = |value: &str| {
        let value = value.trim();
        let day = value.get(..10).unwrap_or(value);
        if catalog_sqlite::is_date(day) {
            Ok(day.to_owned())
        } else {
            Err("not a date")
        }
    };
    let field = RuleField::CaptureDate;
    let between = |low: String, high: String| {
        let mut rule = CollectionRule::new(field, RuleOp::Between, json!(low));
        rule.value2 = json!(high);
        rule
    };
    Ok(match rule.operation.as_str() {
        "==" => CollectionRule::new(field, RuleOp::On, json!(day(&rule.value)?)),
        "<" => CollectionRule::new(field, RuleOp::Before, json!(day(&rule.value)?)),
        ">" => CollectionRule::new(field, RuleOp::After, json!(day(&rule.value)?)),
        "<=" => between("0001-01-01".to_owned(), day(&rule.value)?),
        ">=" => between(day(&rule.value)?, "9999-12-31".to_owned()),
        "in" => between(day(&rule.value)?, day(&rule.value2)?),
        op @ ("inLast" | "notInLast") => {
            let count: i64 =
                rule.value
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|count| *count >= 1.0 && count.fract() == 0.0)
                    .ok_or("not a number of days, weeks, months or years")? as i64;
            let unit =
                DateUnit::parse(rule.units.as_str()).ok_or("this unit has no equivalent here")?;
            let op = if op == "inLast" {
                RuleOp::InLast
            } else {
                RuleOp::NotInLast
            };
            let mut mapped = CollectionRule::new(field, op, json!(count));
            mapped.unit = Some(unit);
            mapped
        }
        _ => return Err("this comparison has no equivalent here"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLARA: &str = r#"s = {
	{
		criteria = "captureTime",
		operation = "in",
		value = "2013-01-01",
		value2 = "2013-12-31",
	},
	{
		criteria = "keywords",
		operation = "any",
		value = "clara lily",
		value2 = "",
	},
	combine = "intersect",
}
"#;

    #[test]
    fn reads_rules_with_second_values_and_combine() {
        let group = smart_group(CLARA).unwrap();
        assert_eq!(group.combine, "intersect");
        let rules = group.rules();
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0].value2, "2013-12-31");
        let mapped = map_smart(&group).unwrap();
        assert_eq!(
            mapped.to_value(),
            json!({"version": 1, "match": "all", "rules": [
                {"field": "capture_date", "op": "between", "value": "2013-01-01",
                 "value2": "2013-12-31"},
                {"field": "keyword", "op": "contains", "value": "clara lily"}]})
        );
    }

    #[test]
    fn reads_nested_groups_and_escapes() {
        let content = r#"s = { { criteria = "rating", operation = ">", value = 3, },
            { { criteria = "title", operation = "any", value = "say \"hi\"", },
              { criteria = "pick", operation = "==", value = 1, }, combine = "union", },
            combine = "intersect", }"#;
        let group = smart_group(content).unwrap();
        let mapped = map_smart(&group).unwrap();
        assert_eq!(
            mapped.to_value()["rules"],
            json!([
                {"field": "rating", "op": "gte", "value": 4},
                {"match": "any", "rules": [
                    {"field": "title", "op": "contains", "value": "say \"hi\""},
                    {"field": "flag", "op": "is", "value": "picked"}]}])
        );
    }

    #[test]
    fn the_first_rule_without_an_equivalent_is_named() {
        let content = r#"s = { { criteria = "rating", operation = ">=", value = 5, },
            { criteria = "hasGPSData", operation = "==", value = true, },
            combine = "intersect", }"#;
        let error = map_smart(&smart_group(content).unwrap()).unwrap_err();
        assert_eq!(
            error.to_string(),
            "hasGPSData == true (GPS data is not kept here)"
        );
        let video = r#"s = { { criteria = "fileFormat", operation = "==", value = "VIDEO", },
            combine = "intersect", }"#;
        let error = map_smart(&smart_group(video).unwrap()).unwrap_err();
        assert_eq!(error.reason, "videos are not added to the archive");
        let words = r#"s = { { criteria = "keywords", operation = "any", value = "!clara", },
            combine = "union", }"#;
        assert!(map_smart(&smart_group(words).unwrap()).is_err());
        let last = r#"s = { { criteria = "captureTime", operation = "inLast", value = 1,
            value_units = "months", }, combine = "intersect", }"#;
        let mapped = map_smart(&smart_group(last).unwrap()).unwrap();
        assert_eq!(
            mapped.to_value()["rules"][0],
            json!({"field": "capture_date", "op": "in_last", "value": 1, "unit": "months"})
        );
    }
}
