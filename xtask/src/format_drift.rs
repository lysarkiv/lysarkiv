//! The RAW format list has one home: `photo_metadata::formats::RAW_FORMATS`
//! (#275). These tests fail when a hand-written list of extensions creeps
//! back into the workspace's sources, so a new format cannot be accepted by
//! one crate and refused by another.

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::fs;
    use std::path::{Path, PathBuf};

    /// How many lines a hand-written list may span (rustfmt breaks long
    /// arrays one item per line).
    const WINDOW: usize = 4;

    /// Lines that may name several formats on purpose, for example an
    /// assertion about which fixtures a grid shows.
    const ALLOW: &str = "format-list: ok";

    fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            if path.is_dir() {
                if name != "target" && !name.to_string_lossy().starts_with('.') {
                    sources(&path, found);
                }
            } else if path
                .extension()
                .is_some_and(|extension| extension == "rs" || extension == "slint")
            {
                found.push(path);
            }
        }
    }

    /// The registry extensions quoted on `line`: bare (`"nef"`, `"CR2"`),
    /// dotted (`".pef"`) or as a glob (`"*.raf"`).
    fn quoted_formats(line: &str) -> BTreeSet<String> {
        line.split('"')
            .skip(1)
            .step_by(2)
            .map(|token| {
                let token = token.strip_prefix('*').unwrap_or(token);
                token
                    .strip_prefix('.')
                    .unwrap_or(token)
                    .to_ascii_lowercase()
            })
            .filter(|token| raw_loader::formats::raw_format(token).is_some())
            .collect()
    }

    /// Every place in `text` where `WINDOW` consecutive lines quote two or
    /// more different registry extensions.
    fn hand_written_lists(text: &str) -> Vec<(usize, BTreeSet<String>)> {
        let lines: Vec<&str> = text.lines().collect();
        let mut found = Vec::new();
        let mut index = 0;
        while index < lines.len() {
            let window = &lines[index..lines.len().min(index + WINDOW)];
            let allowed = window.iter().any(|line| line.contains(ALLOW))
                || index
                    .checked_sub(1)
                    .is_some_and(|before| lines[before].contains(ALLOW));
            let formats: BTreeSet<String> = window
                .iter()
                .flat_map(|line| quoted_formats(line))
                .collect();
            if formats.len() >= 2 && !allowed {
                found.push((index + 1, formats));
                index += WINDOW;
            } else {
                index += 1;
            }
        }
        found
    }

    #[test]
    fn hand_written_lists_are_found() {
        assert_eq!(
            hand_written_lists("const A: [&str; 3] = [\"raf\", \"pef\", \"nef\"];").len(),
            1
        );
        assert_eq!(
            hand_written_lists("matches!(\n    ext,\n    \"RAF\"\n    | \"pef\"\n    | \"nef\"\n)")
                .len(),
            1
        );
        assert_eq!(
            hand_written_lists("matches!(extension, \"raf\" | \"nef\")").len(),
            1
        );
        assert_eq!(
            hand_written_lists("name.ends_with(\".pef\")\n    || name.ends_with(\"*.NEF\")").len(),
            1
        );
        assert!(hand_written_lists("name.ends_with(\".pef\")").is_empty());
        assert!(hand_written_lists("[\"photo.raf\", \"photo.pef\", \"photo.nef\"]").is_empty());
        assert!(hand_written_lists("\"DNG\" => \"dng\",\n\"JPG\" => \"jpg\",").is_empty());
        assert!(hand_written_lists(&format!("// {ALLOW}\n[\"raf\", \"pef\", \"nef\"]")).is_empty());
    }

    #[test]
    fn the_workspace_has_no_other_list_of_raw_formats() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut files = Vec::new();
        for dir in ["apps", "crates", "xtask"] {
            sources(&root.join(dir), &mut files);
        }
        assert!(files.len() > 50, "found the workspace's sources");
        let mut drift = Vec::new();
        for file in files {
            let relative = file.strip_prefix(&root).unwrap_or(&file).to_path_buf();
            if relative.ends_with("photo-metadata/src/formats.rs")
                || relative.ends_with("xtask/src/format_drift.rs")
            {
                continue;
            }
            let text = fs::read_to_string(&file).expect("source");
            for (line, formats) in hand_written_lists(&text) {
                drift.push(format!("{}:{line} {formats:?}", relative.display()));
            }
        }
        assert!(
            drift.is_empty(),
            "use photo_metadata::formats (raw_loader::formats) instead of a list:\n{}",
            drift.join("\n")
        );
    }
}
