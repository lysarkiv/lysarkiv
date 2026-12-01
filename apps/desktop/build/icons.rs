//! Icons B (#264): the Phosphor icons (assets/icons/phosphor, MIT) as a
//! Slint global, `Icons`, of SVG path commands on Phosphor's 256 × 256 box,
//! one string property per icon, which `Icon` (ui/icon.slint) fills in any
//! Palette colour. `<name>` comes from `regular/<name>.svg`, and
//! `<name>-fill` from `fill/<name>-fill.svg`; `<name>-turned` is `<name>`
//! mirrored across its diagonal, a quarter turn the software renderer
//! cannot apply to a `Path` (a standing `rectangle` for portrait).
//!
//! Shared by the desktop app's build script, which embeds only the icons its
//! UI names (`Icons.<name>`), and the style lab's, which embeds them all.

// Each build script uses some of it.
#![allow(dead_code)]

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

/// The `Icons` global for `names`, read from `phosphor` (the
/// assets/icons/phosphor folder). Panics on a name with no SVG.
pub fn global(phosphor: &Path, names: &BTreeSet<String>) -> String {
    let mut slint = String::from(
        "// Generated from assets/icons/phosphor (Phosphor Icons 2.1.1, MIT) by\n\
         // apps/desktop/build/icons.rs.\n\
         export global Icons {\n",
    );
    for name in names {
        let path = match name.strip_suffix("-turned") {
            Some(base) => transpose(&path_of(&svg_file(phosphor, base))),
            None => path_of(&svg_file(phosphor, name)),
        };
        writeln!(slint, "    out property <string> {name}: \"{path}\";").unwrap();
    }
    slint.push_str("}\n");
    slint
}

/// Writes `contents` to `path` unless it already holds them. Slint reports
/// the generated file as an input of the UI, and cargo would see a file
/// rewritten during the build as changed and run the build script again.
pub fn write_if_changed(path: &Path, contents: &str) {
    if fs::read_to_string(path).is_ok_and(|old| old == contents) {
        return;
    }
    fs::write(path, contents).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
}

/// Where the SVG for `name` lives.
pub fn svg_file(phosphor: &Path, name: &str) -> PathBuf {
    let weight = if name.ends_with("-fill") {
        "fill"
    } else {
        "regular"
    };
    phosphor.join(weight).join(format!("{name}.svg"))
}

/// Every icon `<name>.svg` in `dir`, by name.
pub fn names_in(dir: &Path) -> BTreeSet<String> {
    fs::read_dir(dir)
        .unwrap_or_else(|error| panic!("{}: {error}", dir.display()))
        .map(|entry| entry.expect("icon entry").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "svg"))
        .map(|path| path.file_stem().unwrap().to_string_lossy().into_owned())
        .collect()
}

/// Every `Icons.<name>` the `.slint` files in `ui` use.
pub fn names_used(ui: &Path) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for entry in fs::read_dir(ui).expect("ui folder") {
        let path = entry.expect("ui entry").path();
        if path
            .extension()
            .is_none_or(|extension| extension != "slint")
        {
            continue;
        }
        let source = fs::read_to_string(&path).expect("a .slint file");
        let mut rest = source.as_str();
        while let Some(at) = rest.find("Icons.") {
            // `CropIcons.`, `HeadingIcons.`: another global.
            let other = rest[..at]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '-' || c == '_');
            rest = &rest[at + "Icons.".len()..];
            if other {
                continue;
            }
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-')
                .collect();
            let name = name.trim_end_matches('-');
            if !name.is_empty() {
                names.insert(name.to_owned());
            }
        }
    }
    names
}

/// The one `<path d="…">` of an SVG.
pub fn path_of(file: &Path) -> String {
    let svg = fs::read_to_string(file)
        .unwrap_or_else(|error| panic!("{}: {error} (no such Phosphor icon?)", file.display()));
    assert_eq!(
        svg.matches("<path").count(),
        1,
        "{}: one path",
        file.display()
    );
    let start = svg.find(" d=\"").expect("a path") + 4;
    let end = start + svg[start..].find('"').expect("path end");
    svg[start..end].to_string()
}

/// `path` mirrored across the line x = y: each point's x and y swap (H and
/// V trade places), and an arc's radii swap and its sweep reverses.
pub fn transpose(path: &str) -> String {
    let mut out = Vec::new();
    let mut command = ' ';
    let mut numbers = Vec::new();
    let flush = |command: char, numbers: &mut Vec<f64>, out: &mut Vec<String>| {
        let (swapped, arity) = match command.to_ascii_uppercase() {
            'H' => (
                if command.is_ascii_uppercase() {
                    'V'
                } else {
                    'v'
                },
                1,
            ),
            'V' => (
                if command.is_ascii_uppercase() {
                    'H'
                } else {
                    'h'
                },
                1,
            ),
            'M' | 'L' | 'T' => (command, 2),
            'S' | 'Q' => (command, 4),
            'C' => (command, 6),
            'A' => (command, 7),
            'Z' => (command, 0),
            other => panic!("path command {other}"),
        };
        out.push(swapped.to_string());
        if arity == 0 {
            return;
        }
        assert_eq!(numbers.len() % arity, 0, "{command}: {numbers:?}");
        for group in numbers.chunks(arity) {
            let mut group = group.to_vec();
            if command.eq_ignore_ascii_case(&'A') {
                group.swap(0, 1);
                group[2] = 0.0 - group[2];
                group[4] = 1.0 - group[4];
                group.swap(5, 6);
            } else if arity > 1 {
                for pair in group.chunks_mut(2) {
                    pair.swap(0, 1);
                }
            }
            out.extend(group.iter().map(|number| number.to_string()));
        }
        numbers.clear();
    };
    let mut chars = path.char_indices().peekable();
    while let Some(&(at, c)) = chars.peek() {
        if c.is_ascii_alphabetic() && c != 'e' && c != 'E' {
            if command != ' ' {
                flush(command, &mut numbers, &mut out);
            }
            command = c;
            chars.next();
        } else if c == '-' || c == '.' || c.is_ascii_digit() {
            let mut end = at;
            let mut seen_dot = false;
            let mut first = true;
            while let Some(&(index, c)) = chars.peek() {
                let sign = (c == '-' || c == '+')
                    && (first || matches!(path[..index].chars().next_back(), Some('e' | 'E')));
                if c.is_ascii_digit() || sign || c == 'e' || c == 'E' || (c == '.' && !seen_dot) {
                    seen_dot |= c == '.';
                    end = index + c.len_utf8();
                    first = false;
                    chars.next();
                } else {
                    break;
                }
            }
            numbers.push(path[at..end].parse().expect("a number"));
        } else {
            chars.next();
        }
    }
    if command != ' ' {
        flush(command, &mut numbers, &mut out);
    }
    out.join(" ")
}
