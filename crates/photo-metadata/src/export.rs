//! How an export writes keywords (#228, step 3): the export dialog's
//! Keywords choice, and a photo's keywords as each choice writes them. The
//! catalog's keyword tree fills [`ExportKeywords`] in; `render-core` writes
//! the chosen lists.

/// The export dialog's Keywords choice.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum KeywordExport {
    /// Keywords with their parents and synonyms (per each keyword's export
    /// flags) in `dc:subject` and IPTC, and their paths in
    /// `lr:hierarchicalSubject`.
    #[default]
    WithHierarchy,
    /// Only the assigned keywords themselves; no paths.
    LeavesOnly,
}

impl KeywordExport {
    /// The name settings files and commands use.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WithHierarchy => "hierarchy",
            Self::LeavesOnly => "leaves",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            "hierarchy" => Some(Self::WithHierarchy),
            "leaves" => Some(Self::LeavesOnly),
            _ => None,
        }
    }
}

/// A photo's keywords as an export writes them, for either choice. Each
/// list is in writing order, most important first, so shortening drops
/// from the end; none has duplicates (compared case-insensitively).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ExportKeywords {
    /// [`KeywordExport::WithHierarchy`]'s flat keywords: the included
    /// assigned keywords, then their included parents, then their synonyms.
    pub with_hierarchy: Vec<String>,
    /// [`KeywordExport::WithHierarchy`]'s `|`-separated paths.
    pub paths: Vec<String>,
    /// [`KeywordExport::LeavesOnly`]'s flat keywords.
    pub leaves: Vec<String>,
}

impl ExportKeywords {
    /// The flat keywords (`dc:subject`, IPTC keywords) for `choice`.
    pub fn subjects(&self, choice: KeywordExport) -> &[String] {
        match choice {
            KeywordExport::WithHierarchy => &self.with_hierarchy,
            KeywordExport::LeavesOnly => &self.leaves,
        }
    }

    /// The paths (`lr:hierarchicalSubject`) for `choice`.
    pub fn paths(&self, choice: KeywordExport) -> &[String] {
        match choice {
            KeywordExport::WithHierarchy => &self.paths,
            KeywordExport::LeavesOnly => &[],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_round_trip_and_pick_their_lists() {
        for choice in [KeywordExport::WithHierarchy, KeywordExport::LeavesOnly] {
            assert_eq!(KeywordExport::parse(choice.as_str()), Some(choice));
        }
        assert_eq!(KeywordExport::parse("flat"), None);
        assert_eq!(KeywordExport::default(), KeywordExport::WithHierarchy);
        let keywords = ExportKeywords {
            with_hierarchy: vec!["Copenhagen".into(), "Places".into()],
            paths: vec!["Places|Copenhagen".into()],
            leaves: vec!["Copenhagen".into()],
        };
        assert_eq!(
            keywords.subjects(KeywordExport::WithHierarchy),
            ["Copenhagen", "Places"]
        );
        assert_eq!(
            keywords.paths(KeywordExport::WithHierarchy),
            ["Places|Copenhagen"]
        );
        assert_eq!(keywords.subjects(KeywordExport::LeavesOnly), ["Copenhagen"]);
        assert!(keywords.paths(KeywordExport::LeavesOnly).is_empty());
    }
}
