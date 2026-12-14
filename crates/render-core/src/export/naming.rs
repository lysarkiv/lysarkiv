//! Export file names and paths (#62, #298): the template with its tokens,
//! where each photo lands under the destination folder, and what happens
//! when a name is taken.
//!
//! A template is a file name without the extension, optionally under
//! subfolders: `{YYYY}/{YYYY}-{MM}/{date}-{original}` puts DSCF1234.RAF shot
//! on 3 December 2026 at `2026/2026-12/20261203-DSCF1234.jpg`. Paths always
//! stay inside the destination folder:
//!
//! - a template is rejected when it is absolute, has an empty, `.` or `..`
//!   segment, a hidden (`.`-led) segment, `\`, `:` or a control character,
//!   or an unknown `{token}`;
//! - token values are sanitised: `/`, `\`, `:` and control characters
//!   become `_`, leading dots go, and an empty value reads `unknown`, so no
//!   value can add a segment or climb out of the folder. `{version}` is the
//!   exception (#320): it prints nothing for a photo's Original version,
//!   and a `-` written directly before it goes too, so
//!   `{original}-{version}` gives `DSCF1234.jpg` and `DSCF1234-B&W.jpg`;
//! - each segment is cut to [`MAX_SEGMENT_BYTES`], and the batch refuses a
//!   whole path over [`MAX_PATH_BYTES`].

use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// The `{original}` token: the source file's name without its extension.
pub const ORIGINAL_TOKEN: &str = "{original}";

/// The name of a photo's first version, for which `{version}` prints
/// nothing (the catalog's `ORIGINAL_VERSION_NAME`).
pub const ORIGINAL_VERSION: &str = "Original";

/// Every token, as written in a template.
pub const TOKENS: [&str; 13] = [
    "{original}",
    "{date}",
    "{YYYY}",
    "{YY}",
    "{MM}",
    "{DD}",
    "{hh}",
    "{mm}",
    "{ss}",
    "{folder}",
    "{camera}",
    "{profile}",
    "{version}",
];

/// The longest file or folder name, in bytes (APFS, HFS+, ext4, NTFS).
pub const MAX_SEGMENT_BYTES: usize = 255;

/// The longest destination path, in bytes (macOS's `PATH_MAX`).
pub const MAX_PATH_BYTES: usize = 1024;

/// What an empty token value reads as.
const UNKNOWN: &str = "unknown";

/// The extension every export gets.
const EXTENSION: &str = ".jpg";

/// The longest extension a kept one may have, in bytes (with no dot).
const MAX_EXTENSION_BYTES: usize = 16;

/// Room kept in a file name for the `-n` a collision adds.
const NUMBER_ROOM: usize = "-4294967295".len();

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Token {
    Original,
    Date,
    Year,
    ShortYear,
    Month,
    Day,
    Hour,
    Minute,
    Second,
    Folder,
    Camera,
    Profile,
    Version,
}

impl Token {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "original" => Self::Original,
            "date" => Self::Date,
            "YYYY" => Self::Year,
            "YY" => Self::ShortYear,
            "MM" => Self::Month,
            "DD" => Self::Day,
            "hh" => Self::Hour,
            "mm" => Self::Minute,
            "ss" => Self::Second,
            "folder" => Self::Folder,
            "camera" => Self::Camera,
            "profile" => Self::Profile,
            "version" => Self::Version,
            _ => return None,
        })
    }

    const fn uses_time(self) -> bool {
        matches!(
            self,
            Self::Date
                | Self::Year
                | Self::ShortYear
                | Self::Month
                | Self::Day
                | Self::Hour
                | Self::Minute
                | Self::Second
        )
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum Part {
    Literal(String),
    Token(Token),
}

/// A validated export file-name template, without the extension: segments
/// separated by `/`, each literal text and [`TOKENS`], e.g.
/// `{YYYY}/{date}-{original}`.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct FilenameTemplate {
    text: String,
    segments: Vec<Vec<Part>>,
}

impl FilenameTemplate {
    /// The longest template, in bytes.
    pub const MAX_LEN: usize = MAX_PATH_BYTES;

    pub fn new(text: &str) -> Result<Self, TemplateError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(TemplateError::Empty);
        }
        if text.len() > Self::MAX_LEN {
            return Err(TemplateError::TooLong);
        }
        if let Some(character) = text
            .chars()
            .find(|&character| matches!(character, '\\' | ':') || character.is_control())
        {
            return Err(TemplateError::ForbiddenCharacter(character));
        }
        if text.starts_with('/') {
            return Err(TemplateError::Absolute);
        }
        let segments = text
            .split('/')
            .map(parse_segment)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            text: text.to_owned(),
            segments,
        })
    }

    /// `{original}` followed by `suffix`: the export dialog's suffix before
    /// templates (#298), so `-web` reads as `{original}-web`.
    pub fn with_suffix(suffix: &str) -> Result<Self, TemplateError> {
        Self::new(&format!("{ORIGINAL_TOKEN}{suffix}"))
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    fn tokens(&self) -> impl Iterator<Item = Token> + '_ {
        self.segments
            .iter()
            .flatten()
            .filter_map(|part| match part {
                Part::Token(token) => Some(*token),
                Part::Literal(_) => None,
            })
    }

    /// Whether the template uses the capture time or the camera, which
    /// [`NamingFacts`] hold.
    pub fn uses_capture_facts(&self) -> bool {
        self.tokens()
            .any(|token| token.uses_time() || token == Token::Camera)
    }

    /// Where `source` lands under the destination folder, `.jpg` included.
    /// The date tokens use `facts`' capture time, or the file's modification
    /// time in local time when it has none; `profile` is the export
    /// profile's name, or "".
    pub fn relative_path(&self, source: &Path, facts: &NamingFacts, profile: &str) -> RelativePath {
        self.expand(source, facts, profile, EXTENSION)
    }

    /// Where a copy of `source` lands under a destination folder, keeping
    /// the source's own extension as it is written (`DSCF1234.RAF`): the
    /// import's organise and rename templates (#305). The tokens read as in
    /// [`Self::relative_path`], `{profile}` empty.
    pub fn relative_path_keeping_extension(
        &self,
        source: &Path,
        facts: &NamingFacts,
    ) -> RelativePath {
        let extension = source
            .extension()
            .map(|extension| sanitise(&extension.to_string_lossy()))
            .filter(|extension| !extension.is_empty())
            .map(|extension| format!(".{}", truncate(&extension, MAX_EXTENSION_BYTES)))
            .unwrap_or_default();
        self.expand(source, facts, "", &extension)
    }

    fn expand(
        &self,
        source: &Path,
        facts: &NamingFacts,
        profile: &str,
        extension: &str,
    ) -> RelativePath {
        let time = if self.tokens().any(Token::uses_time) {
            facts
                .capture_time()
                .or_else(|| CaptureTime::modified(source))
        } else {
            None
        };
        let values = Values {
            original: source
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default(),
            folder: source
                .parent()
                .and_then(Path::file_name)
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            camera: facts.camera.clone().unwrap_or_default(),
            profile: profile.to_owned(),
            version: facts
                .version
                .as_deref()
                .filter(|name| name.trim() != ORIGINAL_VERSION)
                .map(sanitise)
                .unwrap_or_default(),
            time,
        };
        let last = self.segments.len() - 1;
        let segments = self
            .segments
            .iter()
            .enumerate()
            .map(|(index, parts)| {
                let expanded = values.expand_segment(parts);
                let name = finish_segment(&expanded);
                if index == last {
                    let stem = truncate(&name, MAX_SEGMENT_BYTES - extension.len() - NUMBER_ROOM);
                    format!("{stem}{extension}")
                } else {
                    truncate(&name, MAX_SEGMENT_BYTES).to_owned()
                }
            })
            .collect();
        RelativePath(segments)
    }
}

impl Default for FilenameTemplate {
    fn default() -> Self {
        Self::new(ORIGINAL_TOKEN).expect("{original} is a valid template")
    }
}

impl fmt::Display for FilenameTemplate {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.text)
    }
}

/// One `/`-separated segment of a template.
fn parse_segment(segment: &str) -> Result<Vec<Part>, TemplateError> {
    if segment.trim().is_empty() {
        return Err(TemplateError::EmptySegment);
    }
    if segment == "." || segment == ".." {
        return Err(TemplateError::DotSegment);
    }
    if segment.starts_with('.') {
        return Err(TemplateError::Hidden);
    }
    let mut parts = Vec::new();
    let mut literal = String::new();
    let mut rest = segment;
    while let Some(character) = rest.chars().next() {
        match character {
            '{' => {
                let end = rest.find('}').ok_or(TemplateError::UnmatchedBrace)?;
                let name = &rest[1..end];
                if name.contains('{') {
                    return Err(TemplateError::UnmatchedBrace);
                }
                let token = Token::parse(name)
                    .ok_or_else(|| TemplateError::UnknownToken(name.to_owned()))?;
                if !literal.is_empty() {
                    parts.push(Part::Literal(std::mem::take(&mut literal)));
                }
                parts.push(Part::Token(token));
                rest = &rest[end + 1..];
            }
            '}' => return Err(TemplateError::UnmatchedBrace),
            _ => {
                literal.push(character);
                rest = &rest[character.len_utf8()..];
            }
        }
    }
    if !literal.is_empty() {
        parts.push(Part::Literal(literal));
    }
    let literal_bytes: usize = parts
        .iter()
        .map(|part| match part {
            Part::Literal(text) => text.len(),
            Part::Token(_) => 0,
        })
        .sum();
    if literal_bytes > MAX_SEGMENT_BYTES - EXTENSION.len() - NUMBER_ROOM {
        return Err(TemplateError::SegmentTooLong);
    }
    Ok(parts)
}

/// An expanded segment as a file or folder name: never hidden, never empty.
fn finish_segment(expanded: &str) -> String {
    let name = expanded.trim_start_matches('.');
    if name.trim().is_empty() {
        UNKNOWN.to_owned()
    } else {
        name.to_owned()
    }
}

/// `text` cut to at most `bytes`, at a character boundary.
fn truncate(text: &str, bytes: usize) -> &str {
    if text.len() <= bytes {
        return text;
    }
    let mut end = bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// A token value made safe to put in a name: `/`, `\`, `:` and control
/// characters become `_` and leading dots go, so it can neither add a
/// segment nor hide or climb out of one.
pub fn sanitise(value: &str) -> String {
    let value =
        value.trim_matches(|character: char| character.is_whitespace() || character == '\0');
    let replaced: String = value
        .chars()
        .map(|character| {
            if matches!(character, '/' | '\\' | ':') || character.is_control() {
                '_'
            } else {
                character
            }
        })
        .collect();
    replaced.trim_start_matches('.').to_owned()
}

/// The tokens' values for one photo.
struct Values {
    original: String,
    folder: String,
    camera: String,
    profile: String,
    /// Already sanitised; empty for the Original version or none.
    version: String,
    time: Option<CaptureTime>,
}

impl Values {
    /// A segment's text. When `{version}` prints nothing, a `-` directly
    /// before it goes too.
    fn expand_segment(&self, parts: &[Part]) -> String {
        let mut expanded = String::new();
        for (index, part) in parts.iter().enumerate() {
            let value = self.expand(part);
            let drops_dash = matches!(part, Part::Literal(_))
                && self.version.is_empty()
                && parts.get(index + 1) == Some(&Part::Token(Token::Version));
            match value.strip_suffix('-') {
                Some(kept) if drops_dash => expanded.push_str(kept),
                _ => expanded.push_str(&value),
            }
        }
        expanded
    }

    fn expand(&self, part: &Part) -> String {
        let token = match part {
            Part::Literal(text) => return text.clone(),
            Part::Token(token) => *token,
        };
        let text = |value: &str| {
            let value = sanitise(value);
            if value.is_empty() {
                UNKNOWN.to_owned()
            } else {
                value
            }
        };
        let time = |format: fn(&CaptureTime) -> String| {
            self.time
                .as_ref()
                .map_or_else(|| UNKNOWN.to_owned(), format)
        };
        match token {
            Token::Original => text(&self.original),
            Token::Folder => text(&self.folder),
            Token::Camera => text(&self.camera),
            // Empty without a profile, as the issue's `{profile}` reads.
            Token::Profile => sanitise(&self.profile),
            Token::Version => self.version.clone(),
            Token::Date => time(|t| format!("{:04}{:02}{:02}", t.year, t.month, t.day)),
            Token::Year => time(|t| format!("{:04}", t.year)),
            Token::ShortYear => time(|t| format!("{:02}", t.year % 100)),
            Token::Month => time(|t| format!("{:02}", t.month)),
            Token::Day => time(|t| format!("{:02}", t.day)),
            Token::Hour => time(|t| format!("{:02}", t.hour)),
            Token::Minute => time(|t| format!("{:02}", t.minute)),
            Token::Second => time(|t| format!("{:02}", t.second)),
        }
    }
}

/// Where an export lands under the destination folder: one name per
/// segment, the last the file's (with `.jpg`). No segment is empty, `.`,
/// `..` or hidden, and none contains a separator.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct RelativePath(Vec<String>);

impl RelativePath {
    pub fn segments(&self) -> &[String] {
        &self.0
    }

    /// The full path under `folder`.
    pub fn under(&self, folder: &Path) -> PathBuf {
        let mut path = folder.to_path_buf();
        path.extend(&self.0);
        path
    }

    /// Whether every segment is a plain name: the path cannot leave the
    /// folder it is put under.
    pub fn stays_inside(&self) -> bool {
        self.0.iter().all(|segment| {
            let mut components = Path::new(segment).components();
            matches!(
                (components.next(), components.next()),
                (Some(Component::Normal(_)), None)
            ) && !segment.starts_with('.')
        })
    }
}

impl fmt::Display for RelativePath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0.join("/"))
    }
}

/// What a template's capture tokens read for one photo: the catalog's
/// values, which need no file read, or the file's own
/// ([`NamingFacts::read`]).
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct NamingFacts {
    /// The camera-local capture time, as the catalog keeps it
    /// (`YYYY-MM-DDTHH:MM:SS`) or as EXIF writes it (`YYYY:MM:DD
    /// HH:MM:SS`); no time zone is applied. `None`, or a value that does
    /// not parse, falls back to the file's modification time.
    pub capture_time: Option<String>,
    /// The camera model, as Info shows it ("X-Pro2").
    pub camera: Option<String>,
    /// The name of the photo version exported (#320). `None`, or
    /// [`ORIGINAL_VERSION`], prints nothing for `{version}`.
    pub version: Option<String>,
}

impl NamingFacts {
    /// The file's own capture time and camera model, from its EXIF.
    pub fn read(source: &Path) -> Self {
        use raw_loader::{InspectOptions, RawDecoder};
        RawDecoder
            .inspect(source, InspectOptions::default())
            .map(|inspection| {
                let capture = inspection.capture;
                Self {
                    capture_time: capture.capture_time,
                    camera: Some(capture.model).filter(|model| !model.trim().is_empty()),
                    version: None,
                }
            })
            .unwrap_or_default()
    }

    fn capture_time(&self) -> Option<CaptureTime> {
        self.capture_time.as_deref().and_then(CaptureTime::parse)
    }
}

/// A wall-clock time without a zone: when the camera says the photo was
/// taken, or a file's modification time in local time.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CaptureTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl CaptureTime {
    /// A valid date and time, or `None`.
    pub fn new(
        year: i64,
        month: i64,
        day: i64,
        hour: i64,
        minute: i64,
        second: i64,
    ) -> Option<Self> {
        let valid = (1..=9999).contains(&year)
            && (1..=12).contains(&month)
            && (1..=days_in_month(year, month)).contains(&day)
            && (0..=23).contains(&hour)
            && (0..=59).contains(&minute)
            // A leap second.
            && (0..=60).contains(&second);
        valid.then_some(Self {
            year: year as u16,
            month: month as u8,
            day: day as u8,
            hour: hour as u8,
            minute: minute as u8,
            second: second as u8,
        })
    }

    /// `YYYY-MM-DDTHH:MM:SS` (the catalog's) or `YYYY:MM:DD HH:MM:SS`
    /// (EXIF's), ignoring anything after the seconds (a fraction or an
    /// offset: no zone is applied); a date alone is at midnight. Cameras
    /// with an unset clock write zeros or blanks, which are `None`.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim().trim_end_matches('\0');
        let bytes = text.as_bytes();
        let number = |range: std::ops::Range<usize>| -> Option<i64> {
            let digits = bytes.get(range)?;
            if !digits.iter().all(u8::is_ascii_digit) {
                return None;
            }
            std::str::from_utf8(digits).ok()?.parse().ok()
        };
        let separator = |index: usize, allowed: &[u8]| {
            bytes.get(index).is_some_and(|byte| allowed.contains(byte))
        };
        if !(separator(4, b"-:") && separator(7, b"-:")) {
            return None;
        }
        let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
        if bytes.len() == 10 {
            return Self::new(year, month, day, 0, 0, 0);
        }
        if !(separator(10, b"T ") && separator(13, b":") && separator(16, b":")) {
            return None;
        }
        Self::new(
            year,
            month,
            day,
            number(11..13)?,
            number(14..16)?,
            number(17..19)?,
        )
    }

    /// `path`'s modification time in local time.
    pub fn modified(path: &Path) -> Option<Self> {
        std::fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(Self::local)
    }

    /// `time` in the machine's local time zone (UTC where it cannot be
    /// read).
    pub fn local(time: SystemTime) -> Option<Self> {
        let seconds = match time.duration_since(UNIX_EPOCH) {
            Ok(after) => i64::try_from(after.as_secs()).ok()?,
            Err(before) => {
                let before = before.duration();
                -i64::try_from(before.as_secs()).ok()? - i64::from(before.subsec_nanos() > 0)
            }
        };
        local_from_unix(seconds).or_else(|| Self::utc(seconds))
    }

    /// Seconds since the Unix epoch as a UTC wall-clock time.
    pub fn utc(seconds: i64) -> Option<Self> {
        let days = seconds.div_euclid(86_400);
        let of_day = seconds.rem_euclid(86_400);
        let (year, month, day) = civil_from_days(days);
        Self::new(
            year,
            month,
            day,
            of_day / 3600,
            of_day / 60 % 60,
            of_day % 60,
        )
    }
}

#[cfg(unix)]
fn local_from_unix(seconds: i64) -> Option<CaptureTime> {
    // `time_t` is narrower than i64 on some targets.
    #[allow(clippy::useless_conversion)]
    let time: libc::time_t = seconds.try_into().ok()?;
    // SAFETY: `tm` is plain data (all zeros is a valid value) that
    // localtime_r fills; both pointers are to locals that outlive the call.
    let (filled, tm) = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        let filled = !libc::localtime_r(&time, &mut tm).is_null();
        (filled, tm)
    };
    if !filled {
        return None;
    }
    CaptureTime::new(
        i64::from(tm.tm_year) + 1900,
        i64::from(tm.tm_mon) + 1,
        i64::from(tm.tm_mday),
        i64::from(tm.tm_hour),
        i64::from(tm.tm_min),
        i64::from(tm.tm_sec),
    )
}

#[cfg(not(unix))]
fn local_from_unix(_seconds: i64) -> Option<CaptureTime> {
    None
}

const fn is_leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

const fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// The proleptic Gregorian date `days` after 1970-01-01 (Howard Hinnant's
/// `civil_from_days`).
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TemplateError {
    Empty,
    TooLong,
    ForbiddenCharacter(char),
    /// Starts with `/`.
    Absolute,
    /// `a//b`, or a `/` at the end.
    EmptySegment,
    /// A `.` or `..` segment.
    DotSegment,
    /// A segment that starts with `.`.
    Hidden,
    /// `{name}` is not one of [`TOKENS`].
    UnknownToken(String),
    /// A `{` without its `}`, or a `}` without its `{`.
    UnmatchedBrace,
    /// A segment's own text is longer than a file name can be.
    SegmentTooLong,
}

impl fmt::Display for TemplateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(formatter, "the file name is empty"),
            Self::TooLong => write!(
                formatter,
                "the file name is longer than {} bytes",
                FilenameTemplate::MAX_LEN
            ),
            Self::ForbiddenCharacter(character) => {
                write!(formatter, "the file name cannot contain {character:?}")
            }
            Self::Absolute => write!(
                formatter,
                "the file name cannot start with '/': it is relative to the destination folder"
            ),
            Self::EmptySegment => write!(formatter, "a folder name between '/'s is empty"),
            Self::DotSegment => write!(
                formatter,
                "'.' and '..' cannot be folder names: the file must stay in the destination folder"
            ),
            Self::Hidden => write!(formatter, "a file or folder name cannot start with '.'"),
            Self::UnknownToken(name) => {
                write!(formatter, "{{{name}}} is not a token; use {}", token_list())
            }
            Self::UnmatchedBrace => write!(formatter, "a '{{' or '}}' is not matched"),
            Self::SegmentTooLong => write!(
                formatter,
                "a file or folder name is longer than {} bytes",
                MAX_SEGMENT_BYTES - EXTENSION.len() - NUMBER_ROOM
            ),
        }
    }
}

/// "{original}, {date}, … or {version}".
fn token_list() -> String {
    let (last, rest) = TOKENS.split_last().expect("tokens");
    format!("{} or {last}", rest.join(", "))
}

impl std::error::Error for TemplateError {}

/// What to do when the destination file already exists.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum OverwritePolicy {
    /// Leave the existing file and do not export that photo.
    Skip,
    /// Write `name-2.jpg`, `name-3.jpg`, … instead.
    #[default]
    Number,
    /// Replace the existing file (atomically).
    Overwrite,
}

impl OverwritePolicy {
    pub const ALL: [Self; 3] = [Self::Skip, Self::Number, Self::Overwrite];

    /// A stable identifier for persisted preferences.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Skip => "skip",
            Self::Number => "number",
            Self::Overwrite => "overwrite",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|policy| policy.as_str() == text.trim())
    }
}

/// `name.jpg` for `n == 1`, otherwise `name-n.jpg`.
pub(crate) fn numbered(path: &Path, n: u32) -> PathBuf {
    if n <= 1 {
        return path.to_path_buf();
    }
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = match path.extension() {
        Some(extension) => format!("{stem}-{n}.{}", extension.to_string_lossy()),
        None => format!("{stem}-{n}"),
    };
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = "/photos/2026 Trip/DSCF1234.RAF";

    fn facts(capture_time: &str) -> NamingFacts {
        NamingFacts {
            capture_time: Some(capture_time.to_owned()),
            camera: Some("X-Pro2".to_owned()),
            version: None,
        }
    }

    fn expand(template: &str, facts: &NamingFacts) -> String {
        FilenameTemplate::new(template)
            .unwrap_or_else(|error| panic!("{template:?}: {error}"))
            .relative_path(Path::new(SOURCE), facts, "Web & sharing")
            .to_string()
    }

    #[test]
    fn templates_expand_the_original_stem() {
        let source = Path::new("/photos/2024/DSCF1746.RAF");
        let path = |template: &FilenameTemplate| {
            template
                .relative_path(source, &NamingFacts::default(), "")
                .to_string()
        };
        assert_eq!(path(&FilenameTemplate::default()), "DSCF1746.jpg");
        let web = FilenameTemplate::with_suffix("-web").expect("valid");
        assert_eq!(web.as_str(), "{original}-web");
        assert_eq!(path(&web), "DSCF1746-web.jpg");
        let both = FilenameTemplate::new("x_{original}_{original}").expect("valid");
        assert_eq!(path(&both), "x_DSCF1746_DSCF1746.jpg");
        let fixed = FilenameTemplate::new("cover").expect("valid");
        assert_eq!(path(&fixed), "cover.jpg");
        assert!(!both.uses_capture_facts());
    }

    #[test]
    fn tokens_read_the_capture_time_as_the_camera_wrote_it() {
        let shot = facts("2026-12-03T14:05:09");
        assert_eq!(expand("{date}-{original}", &shot), "20261203-DSCF1234.jpg");
        assert_eq!(
            expand("{YYYY}/{YYYY}-{MM}/{date}-{original}", &shot),
            "2026/2026-12/20261203-DSCF1234.jpg"
        );
        assert_eq!(
            expand("{YY}{MM}{DD}_{hh}{mm}{ss}", &shot),
            "261203_140509.jpg"
        );
        assert_eq!(
            expand("{folder}/{camera}/{profile}-{original}", &shot),
            "2026 Trip/X-Pro2/Web & sharing-DSCF1234.jpg"
        );
        // EXIF's own form reads the same; an offset or a fraction is not
        // applied: the time stays the camera's.
        assert_eq!(
            expand("{date}", &facts("2026:12:03 14:05:09")),
            "20261203.jpg"
        );
        assert_eq!(
            expand("{date}_{hh}", &facts("2026-12-03T23:30:00+09:00")),
            "20261203_23.jpg"
        );
        assert_eq!(expand("{date}", &facts("2026-12-03")), "20261203.jpg");
        let template = FilenameTemplate::new("{date}").expect("valid");
        assert!(template.uses_capture_facts());
        assert!(
            FilenameTemplate::new("{camera}")
                .expect("valid")
                .uses_capture_facts()
        );
    }

    #[test]
    fn version_prints_nothing_for_the_original_with_its_dash() {
        let named = |version: Option<&str>| NamingFacts {
            version: version.map(str::to_owned),
            ..facts("2026-12-03T14:05:09")
        };
        let original = named(Some(ORIGINAL_VERSION));
        let mono = named(Some("B&W"));
        assert_eq!(expand("{original}-{version}", &original), "DSCF1234.jpg");
        assert_eq!(expand("{original}-{version}", &named(None)), "DSCF1234.jpg");
        assert_eq!(expand("{original}-{version}", &mono), "DSCF1234-B&W.jpg");
        // Only a `-` directly before it goes.
        assert_eq!(
            expand("{original}_{version}-x", &original),
            "DSCF1234_-x.jpg"
        );
        assert_eq!(expand("{original}--{version}", &original), "DSCF1234-.jpg");
        assert_eq!(
            expand("{version}/{original}-{version}", &mono),
            "B&W/DSCF1234-B&W.jpg"
        );
        // A segment of nothing but it reads `unknown`; a name cannot add a
        // segment.
        assert_eq!(
            expand("{version}/{original}", &original),
            "unknown/DSCF1234.jpg"
        );
        let path = FilenameTemplate::new("{original}-{version}")
            .expect("valid")
            .relative_path(Path::new(SOURCE), &named(Some("../a/b")), "");
        assert!(path.stays_inside());
        assert_eq!(path.to_string(), "DSCF1234-_a_b.jpg");
        assert!(
            !FilenameTemplate::new("{version}")
                .expect("valid")
                .uses_capture_facts()
        );
    }

    #[test]
    fn midnight_is_the_day_it_starts() {
        assert_eq!(
            expand("{date}-{hh}{mm}{ss}", &facts("2026-12-03T00:00:00")),
            "20261203-000000.jpg"
        );
        assert_eq!(
            expand("{date}-{hh}{mm}{ss}", &facts("2026-12-31T23:59:59")),
            "20261231-235959.jpg"
        );
        assert_eq!(
            expand("{date}", &facts("2024-02-29T00:00:00")),
            "20240229.jpg"
        );
    }

    #[test]
    fn a_missing_or_odd_capture_time_falls_back_to_the_file_date() {
        let folder =
            std::env::temp_dir().join(format!("render-core-naming-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("folder");
        let source = folder.join("IMG_0001.CR3");
        let file = std::fs::File::create(&source).expect("file");
        // 2021-07-04 12:00 UTC: the same calendar day in every time zone
        // from UTC−11 to UTC+11.
        let modified = UNIX_EPOCH + std::time::Duration::from_secs(1_625_400_000);
        file.set_modified(modified).expect("set mtime");
        drop(file);
        let local = CaptureTime::local(modified).expect("local time");
        let expected = format!(
            "{:04}{:02}{:02}-{:02}{:02}-IMG_0001.jpg",
            local.year, local.month, local.day, local.hour, local.minute
        );
        let template = FilenameTemplate::new("{date}-{hh}{mm}-{original}").expect("valid");
        for capture_time in [
            None,
            Some(""),
            Some("0000:00:00 00:00:00"),
            Some("    :  :     :  :  "),
            Some("2026-13-01T00:00:00"),
            Some("2026-02-30T10:00:00"),
            Some("2026-12-03T24:00:00"),
            Some("yesterday"),
        ] {
            let facts = NamingFacts {
                capture_time: capture_time.map(str::to_owned),
                camera: None,
                version: None,
            };
            assert_eq!(
                template.relative_path(&source, &facts, "").to_string(),
                expected,
                "{capture_time:?}"
            );
        }
        assert_eq!(local.day, 4);
        // No capture time and no file: the date tokens read `unknown`.
        let gone = folder.join("gone.RAF");
        assert_eq!(
            FilenameTemplate::new("{YYYY}/{original}")
                .expect("valid")
                .relative_path(&gone, &NamingFacts::default(), "")
                .to_string(),
            "unknown/gone.jpg"
        );
        std::fs::remove_dir_all(folder).expect("cleanup");
    }

    #[test]
    fn utc_dates_are_proleptic_gregorian() {
        let at = |seconds| CaptureTime::utc(seconds).expect("valid");
        assert_eq!(at(0), CaptureTime::new(1970, 1, 1, 0, 0, 0).expect("valid"));
        assert_eq!(
            at(1_796_256_000 + 3_661),
            CaptureTime::new(2026, 12, 3, 1, 1, 1).expect("valid")
        );
        assert_eq!(
            at(951_782_400),
            CaptureTime::new(2000, 2, 29, 0, 0, 0).expect("valid")
        );
        assert_eq!(
            at(-1),
            CaptureTime::new(1969, 12, 31, 23, 59, 59).expect("valid")
        );
    }

    #[test]
    fn token_values_cannot_add_or_climb_segments() {
        let template = FilenameTemplate::new("{camera}/{folder}/{original}").expect("valid");
        let odd = |source: &str, camera: &str| {
            let path = template.relative_path(
                Path::new(source),
                &NamingFacts {
                    capture_time: None,
                    camera: Some(camera.to_owned()),
                    version: None,
                },
                "",
            );
            assert!(path.stays_inside(), "{path}");
            assert_eq!(path.segments().len(), 3, "{path}");
            path.to_string()
        };
        assert_eq!(odd("/a/../x.RAF", "../../etc"), "_.._etc/unknown/x.jpg");
        assert_eq!(odd("/a/.hidden/x.RAF", "a/b\\c:d"), "a_b_c_d/hidden/x.jpg");
        assert_eq!(odd("/a/b/..RAF", ".."), "unknown/b/unknown.jpg");
        assert_eq!(odd("/x.RAF", "\u{7}bell\0"), "_bell/unknown/x.jpg");
        assert_eq!(odd("/a/b/x.RAF", "   "), "unknown/b/x.jpg");
        // An empty profile is empty; a segment of nothing but it reads
        // `unknown`, and one it would leave hidden loses its dots.
        let profile = FilenameTemplate::new("{profile}/{profile}x.{original}").expect("valid");
        let path = profile.relative_path(Path::new("/a/b.RAF"), &NamingFacts::default(), "");
        assert_eq!(path.to_string(), "unknown/x.b.jpg");
        let dotted = FilenameTemplate::new("{profile}.{original}").expect("valid");
        let path = dotted.relative_path(Path::new("/a/b.RAF"), &NamingFacts::default(), "");
        assert_eq!(path.to_string(), "b.jpg");
        assert!(path.stays_inside());
        let named = dotted.relative_path(Path::new("/a/b.RAF"), &NamingFacts::default(), "../Web");
        assert_eq!(named.to_string(), "_Web.b.jpg");
    }

    #[test]
    fn segments_are_cut_to_a_file_name() {
        let long = "é".repeat(300);
        let template = FilenameTemplate::new("{folder}/{original}").expect("valid");
        let path = template.relative_path(
            &Path::new("/").join(&long).join(format!("{long}.RAF")),
            &NamingFacts::default(),
            "",
        );
        let [folder, file] = path.segments() else {
            panic!("two segments: {path}");
        };
        assert!(folder.len() <= MAX_SEGMENT_BYTES && folder.len() >= MAX_SEGMENT_BYTES - 1);
        assert!(file.ends_with(".jpg"));
        assert!(
            file.len() + NUMBER_ROOM <= MAX_SEGMENT_BYTES,
            "{}",
            file.len()
        );
        assert!(folder.chars().all(|character| character == 'é'));
    }

    #[test]
    fn templates_reject_escapes_tokens_and_hidden_names() {
        for (text, error) in [
            ("", TemplateError::Empty),
            ("  ", TemplateError::Empty),
            ("/tmp/{original}", TemplateError::Absolute),
            ("../{original}", TemplateError::DotSegment),
            ("a/../../{original}", TemplateError::DotSegment),
            ("./{original}", TemplateError::DotSegment),
            ("a/./b", TemplateError::DotSegment),
            ("a//b", TemplateError::EmptySegment),
            ("a/ /b", TemplateError::EmptySegment),
            ("{YYYY}/", TemplateError::EmptySegment),
            ("a\\b", TemplateError::ForbiddenCharacter('\\')),
            ("..\\{original}", TemplateError::ForbiddenCharacter('\\')),
            ("C:{original}", TemplateError::ForbiddenCharacter(':')),
            ("a\nb", TemplateError::ForbiddenCharacter('\n')),
            ("{datum}", TemplateError::UnknownToken("datum".to_owned())),
            (
                "{Original}",
                TemplateError::UnknownToken("Original".to_owned()),
            ),
            ("{}", TemplateError::UnknownToken(String::new())),
            ("{original", TemplateError::UnmatchedBrace),
            ("original}", TemplateError::UnmatchedBrace),
            ("{{original}}", TemplateError::UnmatchedBrace),
            (".{original}", TemplateError::Hidden),
            ("{YYYY}/.cache/{original}", TemplateError::Hidden),
        ] {
            assert_eq!(FilenameTemplate::new(text), Err(error), "{text:?}");
        }
        assert_eq!(
            FilenameTemplate::new(&"a".repeat(1025)),
            Err(TemplateError::TooLong)
        );
        assert_eq!(
            FilenameTemplate::new(&"a".repeat(250)),
            Err(TemplateError::SegmentTooLong)
        );
        assert!(FilenameTemplate::new("a/".repeat(500).trim_end_matches('/')).is_ok());
        let message = TemplateError::UnknownToken("datum".to_owned()).to_string();
        assert!(
            message.starts_with("{datum} is not a token; use {original}, {date},")
                && message.ends_with("{profile} or {version}"),
            "{message}"
        );
        // Literal text stays allowed, dots inside names included.
        for text in [
            "Web export {date}",
            "a.b/{original}.final",
            "~/{original}",
            "2026 / x",
        ] {
            assert!(FilenameTemplate::new(text).is_ok(), "{text:?}");
        }
    }

    #[test]
    fn numbering_and_policy_names_round_trip() {
        let base = Path::new("/out/DSCF1746.jpg");
        assert_eq!(numbered(base, 1), base);
        assert_eq!(numbered(base, 2), Path::new("/out/DSCF1746-2.jpg"));
        assert_eq!(numbered(base, 13), Path::new("/out/DSCF1746-13.jpg"));
        for policy in OverwritePolicy::ALL {
            assert_eq!(OverwritePolicy::parse(policy.as_str()), Some(policy));
        }
        assert_eq!(OverwritePolicy::parse("replace"), None);
    }

    #[test]
    fn import_paths_keep_the_source_extension() {
        let template = FilenameTemplate::new("{YYYY}/{YYYY}-{MM}-{DD}/{original}").expect("valid");
        let path = template
            .relative_path_keeping_extension(Path::new(SOURCE), &facts("2026-12-12T09:30:00"));
        assert_eq!(path.to_string(), "2026/2026-12-12/DSCF1234.RAF");
        assert!(path.stays_inside());
        let renamed = FilenameTemplate::new("{date}-{original}").expect("valid");
        assert_eq!(
            renamed
                .relative_path_keeping_extension(
                    Path::new("/card/IMG_0001.cr3"),
                    &facts("2024:03:05 01:02:03")
                )
                .to_string(),
            "20240305-IMG_0001.cr3"
        );
        // No extension, or a hostile one, stays a plain name.
        let plain = FilenameTemplate::default();
        assert_eq!(
            plain
                .relative_path_keeping_extension(Path::new("/card/README"), &NamingFacts::default())
                .to_string(),
            "README"
        );
        let odd = plain
            .relative_path_keeping_extension(Path::new("/card/a.b:c"), &NamingFacts::default());
        assert_eq!(odd.to_string(), "a.b_c");
        assert!(odd.stays_inside());
    }
}
