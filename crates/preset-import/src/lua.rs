//! A bounded reader of the Lua table constructors Lightroom writes: a
//! `.lrtemplate` preset (`s = { … }`) and a catalog's develop settings
//! text. It reads data only (strings, numbers, booleans, `nil` and nested
//! tables, Lua 5.1's literal syntax) and never executes anything: any
//! other expression (a call, an operator, a variable) is an error, except
//! Lightroom's `ZSTR "…"` localisation wrapper, read as its text.
//!
//! Clean-room, from the Lua 5.1 reference manual's lexical conventions
//! (§2.1) and table constructors (§2.5.7).

use std::fmt;

/// The largest text read.
pub const MAX_TEXT: usize = 8 << 20;
/// Table nesting.
pub const MAX_DEPTH: usize = 32;
/// Values in the whole text.
pub const MAX_VALUES: usize = 500_000;

/// A Lua value.
#[derive(Clone, Debug, PartialEq)]
pub enum LuaValue {
    Nil,
    Bool(bool),
    Number(f64),
    String(String),
    Table(LuaTable),
}

/// A table's fields in written order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LuaTable {
    pub fields: Vec<(LuaKey, LuaValue)>,
}

/// A table field's key: a name (`name = v` or `["name"] = v`), or a
/// position (`v`, counted from 1, or `[n] = v`).
#[derive(Clone, Debug, PartialEq)]
pub enum LuaKey {
    Name(String),
    Index(f64),
}

impl LuaTable {
    /// The value of the field named `name` (the last if repeated).
    pub fn get(&self, name: &str) -> Option<&LuaValue> {
        self.fields
            .iter()
            .rev()
            .find(|(key, _)| matches!(key, LuaKey::Name(known) if known == name))
            .map(|(_, value)| value)
    }

    /// The positional values in order, when the table is only that (a
    /// list).
    pub fn list(&self) -> Option<Vec<&LuaValue>> {
        self.fields
            .iter()
            .enumerate()
            .map(|(index, (key, value))| match key {
                LuaKey::Index(position) if *position == (index + 1) as f64 => Some(value),
                _ => None,
            })
            .collect()
    }
}

impl LuaValue {
    pub fn as_table(&self) -> Option<&LuaTable> {
        match self {
            Self::Table(table) => Some(table),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(text) => Some(text),
            _ => None,
        }
    }
}

/// Why a text is not a Lua table assignment.
#[derive(Clone, Debug, PartialEq)]
pub struct LuaError {
    /// The 1-based line.
    pub line: usize,
    pub message: String,
}

impl fmt::Display for LuaError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for LuaError {}

/// Reads `name = value` (one assignment, optionally `local`, with an
/// optional `return name` after it), as a `.lrtemplate` and a catalog's
/// develop settings are written. Returns the name and the value.
pub fn parse_assignment(text: &str) -> Result<(String, LuaValue), LuaError> {
    let mut parser = Parser::new(text)?;
    parser.skip_space()?;
    let mut name = parser
        .name()
        .ok_or_else(|| parser.error("expected a name"))?;
    if name == "local" {
        parser.skip_space()?;
        name = parser
            .name()
            .ok_or_else(|| parser.error("expected a name"))?;
    }
    parser.skip_space()?;
    parser.expect(b'=')?;
    let value = parser.value(0)?;
    parser.skip_space()?;
    if parser.peek() == Some(b';') {
        parser.position += 1;
        parser.skip_space()?;
    }
    if parser.rest().starts_with(b"return") {
        parser.position += "return".len();
        parser.skip_space()?;
        let returned = parser.name();
        if returned.as_deref() != Some(name.as_str()) {
            return Err(parser.error("only the assigned table may be returned"));
        }
        parser.skip_space()?;
    }
    if parser.position < parser.bytes.len() {
        return Err(parser.error("unexpected text after the table"));
    }
    Ok((name, value))
}

/// Reads one value, alone in `text` (a table constructor, say).
pub fn parse_value(text: &str) -> Result<LuaValue, LuaError> {
    let mut parser = Parser::new(text)?;
    let value = parser.value(0)?;
    parser.skip_space()?;
    if parser.position < parser.bytes.len() {
        return Err(parser.error("unexpected text after the value"));
    }
    Ok(value)
}

struct Parser<'a> {
    bytes: &'a [u8],
    position: usize,
    values: usize,
}

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Result<Self, LuaError> {
        if text.len() > MAX_TEXT {
            return Err(LuaError {
                line: 1,
                message: format!("longer than {} MiB", MAX_TEXT >> 20),
            });
        }
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        Ok(Self {
            bytes: text.as_bytes(),
            position: 0,
            values: 0,
        })
    }

    fn error(&self, message: &str) -> LuaError {
        let end = self.position.min(self.bytes.len());
        LuaError {
            line: 1 + self.bytes[..end]
                .iter()
                .filter(|byte| **byte == b'\n')
                .count(),
            message: message.to_owned(),
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.position).copied()
    }

    fn rest(&self) -> &'a [u8] {
        &self.bytes[self.position.min(self.bytes.len())..]
    }

    fn expect(&mut self, byte: u8) -> Result<(), LuaError> {
        self.skip_space()?;
        if self.peek() == Some(byte) {
            self.position += 1;
            Ok(())
        } else {
            Err(self.error(&format!("expected ‘{}’", byte as char)))
        }
    }

    /// Skips white space and comments (`--` to the end of the line, or a
    /// long comment `--[[ … ]]`).
    fn skip_space(&mut self) -> Result<(), LuaError> {
        loop {
            while self.peek().is_some_and(|byte| byte.is_ascii_whitespace()) {
                self.position += 1;
            }
            if !self.rest().starts_with(b"--") {
                return Ok(());
            }
            self.position += 2;
            if let Some(level) = self.long_bracket_level() {
                self.long_body(level)?;
            } else {
                while self.peek().is_some_and(|byte| byte != b'\n') {
                    self.position += 1;
                }
            }
        }
    }

    /// At `[[` or `[=…=[`, its level (the number of `=`), consumed.
    fn long_bracket_level(&mut self) -> Option<usize> {
        let rest = self.rest();
        if rest.first() != Some(&b'[') {
            return None;
        }
        let level = rest[1..].iter().take_while(|byte| **byte == b'=').count();
        (rest.get(1 + level) == Some(&b'[')).then(|| {
            self.position += level + 2;
            level
        })
    }

    /// A long bracket's text up to its `]=…=]`, consumed.
    fn long_body(&mut self, level: usize) -> Result<String, LuaError> {
        let start = self.position;
        let mut close = vec![b']'];
        close.extend(std::iter::repeat_n(b'=', level));
        close.push(b']');
        let found = self.bytes[start..]
            .windows(close.len())
            .position(|window| window == close.as_slice())
            .ok_or_else(|| self.error("unfinished long string or comment"))?;
        self.position = start + found + close.len();
        let mut body = &self.bytes[start..start + found];
        // A first newline is not part of the string (§2.1).
        if let Some(rest) = body.strip_prefix(b"\r\n").or(body.strip_prefix(b"\n")) {
            body = rest;
        }
        String::from_utf8(body.to_vec()).map_err(|_| self.error("a string is not UTF-8"))
    }

    fn name(&mut self) -> Option<String> {
        let rest = self.rest();
        let first = *rest.first()?;
        if !(first.is_ascii_alphabetic() || first == b'_') {
            return None;
        }
        let length = rest
            .iter()
            .take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b'_')
            .count();
        self.position += length;
        Some(String::from_utf8_lossy(&rest[..length]).into_owned())
    }

    fn value(&mut self, depth: usize) -> Result<LuaValue, LuaError> {
        self.skip_space()?;
        self.values += 1;
        if self.values > MAX_VALUES {
            return Err(self.error("too many values"));
        }
        match self.peek() {
            Some(b'{') => {
                if depth >= MAX_DEPTH {
                    return Err(self.error("tables nested too deeply"));
                }
                self.position += 1;
                self.table(depth + 1).map(LuaValue::Table)
            }
            Some(b'"' | b'\'') => self.quoted().map(LuaValue::String),
            Some(b'[') => match self.long_bracket_level() {
                Some(level) => self.long_body(level).map(LuaValue::String),
                None => Err(self.error("expected a value")),
            },
            Some(b'-' | b'+' | b'.' | b'0'..=b'9') => self.number().map(LuaValue::Number),
            Some(_) => {
                let word = self.name().ok_or_else(|| self.error("expected a value"))?;
                match word.as_str() {
                    "true" => Ok(LuaValue::Bool(true)),
                    "false" => Ok(LuaValue::Bool(false)),
                    "nil" => Ok(LuaValue::Nil),
                    // Lightroom's localised string: `ZSTR "$$$/Key=Text"`.
                    "ZSTR" => {
                        self.skip_space()?;
                        let text = self.quoted()?;
                        Ok(LuaValue::String(match text.strip_prefix("$$$/") {
                            Some(keyed) => keyed
                                .split_once('=')
                                .map_or(text.clone(), |(_, shown)| shown.to_owned()),
                            None => text,
                        }))
                    }
                    _ => Err(self.error(&format!("‘{word}’ is not a literal value"))),
                }
            }
            None => Err(self.error("expected a value, found the end")),
        }
    }

    fn table(&mut self, depth: usize) -> Result<LuaTable, LuaError> {
        let mut table = LuaTable::default();
        let mut position = 0.0;
        loop {
            self.skip_space()?;
            match self.peek() {
                Some(b'}') => {
                    self.position += 1;
                    return Ok(table);
                }
                None => return Err(self.error("unfinished table")),
                _ => {}
            }
            let start = self.position;
            // `name = value`
            if let Some(name) = self.name() {
                self.skip_space()?;
                if self.peek() == Some(b'=') && self.bytes.get(self.position + 1) != Some(&b'=') {
                    self.position += 1;
                    let value = self.value(depth)?;
                    table.fields.push((LuaKey::Name(name), value));
                } else {
                    self.position = start;
                    position += 1.0;
                    let value = self.value(depth)?;
                    table.fields.push((LuaKey::Index(position), value));
                }
            } else if self.peek() == Some(b'[') && self.long_bracket_level().is_none() {
                // `[key] = value`
                self.position += 1;
                let key = match self.value(depth)? {
                    LuaValue::String(name) => LuaKey::Name(name),
                    LuaValue::Number(index) => LuaKey::Index(index),
                    _ => return Err(self.error("a key must be a string or a number")),
                };
                self.expect(b']')?;
                self.expect(b'=')?;
                let value = self.value(depth)?;
                table.fields.push((key, value));
            } else {
                self.position = start;
                position += 1.0;
                let value = self.value(depth)?;
                table.fields.push((LuaKey::Index(position), value));
            }
            self.skip_space()?;
            match self.peek() {
                Some(b',' | b';') => self.position += 1,
                Some(b'}') => {}
                _ => return Err(self.error("expected ‘,’ or ‘}’")),
            }
        }
    }

    fn quoted(&mut self) -> Result<String, LuaError> {
        let quote = self.peek().ok_or_else(|| self.error("expected a string"))?;
        if quote != b'"' && quote != b'\'' {
            return Err(self.error("expected a string"));
        }
        self.position += 1;
        let mut bytes = Vec::new();
        loop {
            let byte = self.peek().ok_or_else(|| self.error("unfinished string"))?;
            self.position += 1;
            match byte {
                _ if byte == quote => break,
                b'\n' => return Err(self.error("unfinished string")),
                b'\\' => {
                    let escaped = self.peek().ok_or_else(|| self.error("unfinished string"))?;
                    self.position += 1;
                    match escaped {
                        b'n' | b'\n' => bytes.push(b'\n'),
                        b't' => bytes.push(b'\t'),
                        b'r' => bytes.push(b'\r'),
                        b'a' => bytes.push(0x07),
                        b'b' => bytes.push(0x08),
                        b'f' => bytes.push(0x0c),
                        b'v' => bytes.push(0x0b),
                        b'\\' | b'"' | b'\'' => bytes.push(escaped),
                        b'0'..=b'9' => {
                            let mut code = u32::from(escaped - b'0');
                            for _ in 0..2 {
                                match self.peek() {
                                    Some(digit @ b'0'..=b'9') => {
                                        code = code * 10 + u32::from(digit - b'0');
                                        self.position += 1;
                                    }
                                    _ => break,
                                }
                            }
                            let code =
                                u8::try_from(code).map_err(|_| self.error("escape above 255"))?;
                            bytes.push(code);
                        }
                        _ => return Err(self.error("unknown escape")),
                    }
                }
                _ => bytes.push(byte),
            }
        }
        String::from_utf8(bytes).map_err(|_| self.error("a string is not UTF-8"))
    }

    fn number(&mut self) -> Result<f64, LuaError> {
        let start = self.position;
        let mut negative = false;
        // Lua has unary minus; Lightroom writes `-25`. A `+` is accepted
        // too, as XMP writes it.
        while let Some(sign @ (b'-' | b'+')) = self.peek() {
            if self.rest().starts_with(b"--") {
                break;
            }
            negative ^= sign == b'-';
            self.position += 1;
            self.skip_space()?;
        }
        let rest = self.rest();
        let value = if rest.starts_with(b"0x") || rest.starts_with(b"0X") {
            let digits = rest[2..]
                .iter()
                .take_while(|byte| byte.is_ascii_hexdigit())
                .count();
            let text = std::str::from_utf8(&rest[2..2 + digits]).unwrap_or_default();
            self.position += 2 + digits;
            u64::from_str_radix(text, 16)
                .map(|value| value as f64)
                .map_err(|_| self.error("malformed number"))?
        } else {
            let mut length = 0;
            let mut previous = 0u8;
            for byte in rest {
                let part = byte.is_ascii_digit()
                    || *byte == b'.'
                    || matches!(byte, b'e' | b'E')
                    || (matches!(byte, b'-' | b'+') && matches!(previous, b'e' | b'E'));
                if !part {
                    break;
                }
                previous = *byte;
                length += 1;
            }
            let text = std::str::from_utf8(&rest[..length]).unwrap_or_default();
            self.position += length;
            text.parse::<f64>().map_err(|_| {
                self.position = start;
                self.error("malformed number")
            })?
        };
        if !value.is_finite() {
            return Err(self.error("number out of range"));
        }
        Ok(if negative { -value } else { value })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_template_shaped_assignment() {
        let text = "s = {\n\tid = \"A1\",\n\ttitle = ZSTR \"$$$/Look=Faded\",\n\tvalue = {\n\t\tsettings = {\n\t\t\tExposure2012 = -0.35,\n\t\t\tEnable = true,\n\t\t\tCurve = { 0, 0, 64, 70, 255, 255, },\n\t\t\t[\"Odd Key\"] = 'q\\'uote\\n',\n\t\t\tLong = [==[a]]b]==],\n\t\t\tHex = 0x1F; Exp = 1.5e2,\n\t\t\tNested = { { a = nil } },\n\t\t},\n\t},\n\tversion = 0,\n}\n-- trailing comment\n";
        let (name, value) = parse_assignment(text).expect("parse");
        assert_eq!(name, "s");
        let table = value.as_table().expect("table");
        assert_eq!(table.get("title"), Some(&LuaValue::String("Faded".into())));
        let settings = table
            .get("value")
            .and_then(LuaValue::as_table)
            .and_then(|value| value.get("settings"))
            .and_then(LuaValue::as_table)
            .expect("settings");
        assert_eq!(settings.get("Exposure2012"), Some(&LuaValue::Number(-0.35)));
        assert_eq!(settings.get("Enable"), Some(&LuaValue::Bool(true)));
        let curve = settings
            .get("Curve")
            .and_then(LuaValue::as_table)
            .and_then(LuaTable::list)
            .expect("list");
        assert_eq!(curve.len(), 6);
        assert_eq!(curve[3], &LuaValue::Number(70.0));
        assert_eq!(
            settings.get("Odd Key"),
            Some(&LuaValue::String("q'uote\n".into()))
        );
        assert_eq!(settings.get("Long"), Some(&LuaValue::String("a]]b".into())));
        assert_eq!(settings.get("Hex"), Some(&LuaValue::Number(31.0)));
        assert_eq!(settings.get("Exp"), Some(&LuaValue::Number(150.0)));
    }

    #[test]
    fn code_is_refused_never_run() {
        for text in [
            "s = os.execute(\"rm -rf /\")",
            "s = { a = os.time() }",
            "s = { a = 1 + 2 }",
            "s = { a = b }",
            "s = function() end",
            "s = { 1 } print(s)",
            "s = { a = \"unterminated }",
            "s = { [{}] = 1 }",
            "s = {",
            "",
        ] {
            assert!(parse_assignment(text).is_err(), "{text}");
        }
        assert!(parse_assignment("local s = {} return s").is_ok());
        assert!(parse_assignment("s = {} return t").is_err());
    }

    #[test]
    fn nesting_and_size_are_bounded() {
        let deep = format!(
            "s = {}{}",
            "{".repeat(MAX_DEPTH + 1),
            "}".repeat(MAX_DEPTH + 1)
        );
        let error = parse_assignment(&deep).expect_err("too deep");
        assert!(error.message.contains("deeply"), "{error}");
        let fine = format!("s = {}{}", "{".repeat(MAX_DEPTH), "}".repeat(MAX_DEPTH));
        assert!(parse_assignment(&fine).is_ok());
        let wide = format!("s = {{{}}}", "1,".repeat(MAX_VALUES + 1));
        assert!(parse_assignment(&wide).is_err());
    }

    #[test]
    fn errors_name_their_line() {
        let error = parse_assignment("s = {\n a = 1,\n b = @,\n}").expect_err("bad");
        assert_eq!(error.line, 3);
    }

    #[test]
    fn signs_and_comments_between_values() {
        let value = parse_value("{ - 5, -- a comment\n --[[ long\n comment ]] +3, 2.5e-1 }")
            .expect("parse");
        let list: Vec<_> = value.as_table().and_then(LuaTable::list).expect("list");
        assert_eq!(
            list,
            [
                &LuaValue::Number(-5.0),
                &LuaValue::Number(3.0),
                &LuaValue::Number(0.25)
            ]
        );
    }
}
