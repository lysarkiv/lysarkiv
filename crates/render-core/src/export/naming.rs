//! Export file names: the filename template and what happens when a name is
//! taken.

use std::fmt;
use std::path::{Path, PathBuf};

/// The `{original}` token: the source file's name without its extension.
pub const ORIGINAL_TOKEN: &str = "{original}";

/// A validated export file-name template, without the extension. `{original}`
/// is replaced by the source file's stem; everything else is literal, e.g.
/// `{original}-web`.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct FilenameTemplate(String);

impl FilenameTemplate {
    pub const MAX_LEN: usize = 200;

    pub fn new(text: &str) -> Result<Self, TemplateError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(TemplateError::Empty);
        }
        if text.len() > Self::MAX_LEN {
            return Err(TemplateError::TooLong);
        }
        if let Some(character) = text.chars().find(|&character| {
            matches!(character, '/' | '\\' | ':' | '\0') || character.is_control()
        }) {
            return Err(TemplateError::ForbiddenCharacter(character));
        }
        let literal = text.replace(ORIGINAL_TOKEN, "");
        if literal.contains('{') || literal.contains('}') {
            return Err(TemplateError::UnknownToken);
        }
        if text.starts_with('.') {
            return Err(TemplateError::Hidden);
        }
        Ok(Self(text.to_owned()))
    }

    /// `{original}` followed by `suffix`.
    pub fn with_suffix(suffix: &str) -> Result<Self, TemplateError> {
        Self::new(&format!("{ORIGINAL_TOKEN}{suffix}"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The file name (with `.jpg`) for `source`.
    pub fn file_name(&self, source: &Path) -> String {
        let stem = source
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        format!("{}.jpg", self.0.replace(ORIGINAL_TOKEN, &stem))
    }
}

impl Default for FilenameTemplate {
    fn default() -> Self {
        Self(ORIGINAL_TOKEN.to_owned())
    }
}

impl fmt::Display for FilenameTemplate {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TemplateError {
    Empty,
    TooLong,
    ForbiddenCharacter(char),
    UnknownToken,
    Hidden,
}

impl fmt::Display for TemplateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(formatter, "the file name is empty"),
            Self::TooLong => write!(
                formatter,
                "the file name is longer than {} characters",
                FilenameTemplate::MAX_LEN
            ),
            Self::ForbiddenCharacter(character) => {
                write!(formatter, "the file name cannot contain {character:?}")
            }
            Self::UnknownToken => write!(formatter, "only {ORIGINAL_TOKEN} can be used in braces"),
            Self::Hidden => write!(formatter, "the file name cannot start with '.'"),
        }
    }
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

    #[test]
    fn templates_expand_the_original_stem() {
        let source = Path::new("/photos/2024/DSCF1746.RAF");
        assert_eq!(
            FilenameTemplate::default().file_name(source),
            "DSCF1746.jpg"
        );
        let web = FilenameTemplate::with_suffix("-web").expect("valid");
        assert_eq!(web.file_name(source), "DSCF1746-web.jpg");
        let both = FilenameTemplate::new("x_{original}_{original}").expect("valid");
        assert_eq!(both.file_name(source), "x_DSCF1746_DSCF1746.jpg");
        let fixed = FilenameTemplate::new("cover").expect("valid");
        assert_eq!(fixed.file_name(source), "cover.jpg");
    }

    #[test]
    fn templates_reject_paths_tokens_and_hidden_names() {
        for (text, error) in [
            ("", TemplateError::Empty),
            ("  ", TemplateError::Empty),
            ("../{original}", TemplateError::ForbiddenCharacter('/')),
            ("a\\b", TemplateError::ForbiddenCharacter('\\')),
            ("{original}:x", TemplateError::ForbiddenCharacter(':')),
            ("{date}", TemplateError::UnknownToken),
            ("{original", TemplateError::UnknownToken),
            (".{original}", TemplateError::Hidden),
        ] {
            assert_eq!(FilenameTemplate::new(text), Err(error), "{text:?}");
        }
        assert_eq!(
            FilenameTemplate::new(&"a".repeat(201)),
            Err(TemplateError::TooLong)
        );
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
}
