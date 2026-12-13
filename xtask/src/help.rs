//! The bundle's offline help (#255): the guide index and topics rendered to
//! `Contents/Resources/Help/user-guide.html`, its Keyboard shortcuts
//! section to `keyboard-shortcuts.html`, and the guide's images. The app's
//! Help menu opens them in the default browser; nothing is fetched.
//!
//! Headings get GitHub's anchors, so the guide's own `#links` work. Links
//! to other files in the repository go to them on GitHub.

use std::error::Error;
use std::fs;
use std::path::Path;

use pulldown_cmark::{CowStr, Event, Options, Parser, Tag, TagEnd, html};

pub const USER_GUIDE: &str = "user-guide.html";
pub const SHORTCUTS: &str = "keyboard-shortcuts.html";
const SHORTCUTS_HEADING: &str = "## Keyboard shortcuts";
const SHORTCUTS_TOPIC: &str = "guide/keyboard-shortcuts.md";
const REPOSITORY: &str = "https://github.com/tkjaer/photo-workflow-lab/blob/main/";

/// System colours only, light or dark as macOS is.
const STYLE: &str = "\
:root { color-scheme: light dark; }
body { margin: 0; background: Canvas; color: CanvasText;
  font: 15px/1.55 -apple-system, system-ui, sans-serif; }
main { max-width: 54rem; margin: 0 auto; padding: 1.5rem 1.5rem 4rem; }
nav { font-size: 0.9em; color: GrayText; }
a { color: LinkText; }
code { font: 0.9em ui-monospace, Menlo, monospace; }
pre { overflow-x: auto; padding: 0.6rem 0.8rem; border: 1px solid GrayText; border-radius: 4px; }
table { border-collapse: collapse; margin: 1rem 0; display: block; overflow-x: auto; }
th, td { border: 1px solid GrayText; padding: 0.3rem 0.6rem; text-align: left; vertical-align: top; }
img { max-width: 100%; height: auto; }
h1, h2, h3 { line-height: 1.25; }
h2 { margin-top: 2.2rem; }
";

/// Which page a link is on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Guide,
    Shortcuts,
}

/// Writes the help pages for the guide in `docs` into `out`.
pub fn write(docs: &Path, out: &Path) -> Result<(), Box<dyn Error>> {
    let read = |file: &str| {
        let path = docs.join(file);
        fs::read_to_string(&path).map_err(|error| format!("read {}: {error}", path.display()))
    };
    let guide = read("user-guide.md")?;
    let mut topics = Vec::new();
    for event in Parser::new(&guide) {
        if let Event::Start(Tag::Link { dest_url, .. }) = event
            && let Some((file, _)) = dest_url.split_once('#')
            && is_topic(file)
            && !topics.iter().any(|topic| topic == file)
        {
            topics.push(file.to_owned());
        }
    }
    if !topics.iter().any(|topic| topic == SHORTCUTS_TOPIC) {
        return Err("the guide index has no Keyboard shortcuts topic".into());
    }
    let mut slugs = Vec::new();
    let mut body = render(&guide, Page::Guide, "", &mut slugs);
    let mut shortcuts = None;
    for file in topics {
        let topic = read(&file)?;
        body.push_str(&render(&topic, Page::Guide, "guide/", &mut slugs));
        if file == SHORTCUTS_TOPIC {
            let section = shortcuts_section(&topic).ok_or("the guide has no Keyboard shortcuts")?;
            shortcuts = Some(render(section, Page::Shortcuts, "guide/", &mut Vec::new()));
        }
    }
    fs::create_dir_all(out)?;
    fs::write(
        out.join(USER_GUIDE),
        page(
            "Photo Workflow Lab User Guide",
            &format!("<nav><a href=\"{SHORTCUTS}\">Keyboard shortcuts</a></nav>\n"),
            &body,
        ),
    )?;
    fs::write(
        out.join(SHORTCUTS),
        page(
            "Keyboard shortcuts — Photo Workflow Lab",
            &format!("<nav><a href=\"{USER_GUIDE}\">Photo Workflow Lab User Guide</a></nav>\n"),
            shortcuts
                .as_deref()
                .ok_or("the guide has no Keyboard shortcuts")?,
        ),
    )?;
    let images = docs.join("img");
    if images.is_dir() {
        fs::create_dir_all(out.join("img"))?;
        for entry in fs::read_dir(&images)? {
            let entry = entry?;
            if entry.file_type()?.is_file() {
                fs::copy(entry.path(), out.join("img").join(entry.file_name()))?;
            }
        }
    }
    Ok(())
}

/// The Keyboard shortcuts section, up to the next section.
fn shortcuts_section(guide: &str) -> Option<&str> {
    let start = guide
        .match_indices(SHORTCUTS_HEADING)
        .map(|(at, _)| at)
        .find(|&at| at == 0 || guide[..at].ends_with('\n'))?;
    let rest = &guide[start..];
    let end = rest
        .match_indices("\n## ")
        .map(|(at, _)| at + 1)
        .next()
        .unwrap_or(rest.len());
    Some(&rest[..end])
}

fn page(title: &str, nav: &str, body: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta name=\"color-scheme\" content=\"light dark\">\n<title>{}</title>\n\
         <style>\n{STYLE}</style>\n</head>\n<body>\n<main>\n{nav}{body}</main>\n</body>\n</html>\n",
        escape(title)
    )
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The Markdown as HTML, with heading anchors and links rewritten.
fn render(markdown: &str, on: Page, directory: &str, slugs: &mut Vec<String>) -> String {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH;
    let mut events: Vec<Event> = Parser::new_ext(markdown, options)
        .filter(|event| {
            // The index's compatibility anchors point into topic files on
            // GitHub. The actual headings are on this page in offline Help.
            !matches!(event, Event::InlineHtml(tag) if directory.is_empty() && (tag.starts_with("<a name=") || tag.as_ref() == "</a>"))
        })
        .collect();
    let mut at = 0;
    while at < events.len() {
        if let Event::Start(Tag::Heading { id: None, .. }) = &events[at] {
            let mut text = String::new();
            for event in &events[at + 1..] {
                match event {
                    Event::End(TagEnd::Heading(_)) => break,
                    Event::Text(part) | Event::Code(part) => text.push_str(part),
                    _ => {}
                }
            }
            let slug = unique(slug(&text), slugs);
            if let Event::Start(Tag::Heading { id, .. }) = &mut events[at] {
                *id = Some(CowStr::from(slug));
            }
        }
        if let Event::Start(Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. }) =
            &mut events[at]
        {
            *dest_url = CowStr::from(link(dest_url, on, directory));
        }
        at += 1;
    }
    let mut out = String::new();
    html::push_html(&mut out, events.into_iter());
    out
}

/// GitHub's anchor for a heading: lower case, letters, digits, `-` and
/// `_` kept, spaces as `-`, the rest dropped.
fn slug(text: &str) -> String {
    text.trim()
        .to_lowercase()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c),
            _ => None,
        })
        .collect()
}

/// `slug`, or `slug-1`, `slug-2`… when it is taken, as GitHub does.
fn unique(slug: String, taken: &mut Vec<String>) -> String {
    let mut candidate = slug.clone();
    let mut n = 0;
    while taken.contains(&candidate) {
        n += 1;
        candidate = format!("{slug}-{n}");
    }
    taken.push(candidate.clone());
    candidate
}

/// Where a link in the guide goes in the help: its own anchors stay (on
/// the shortcuts page they go to the guide), the guide is the HTML page,
/// images are beside it, other files are on GitHub.
fn link(dest: &str, on: Page, directory: &str) -> String {
    if dest.contains("://") || dest.starts_with("mailto:") {
        return dest.to_owned();
    }
    if let Some(anchor) = dest.strip_prefix('#') {
        return match on {
            Page::Guide => dest.to_owned(),
            Page::Shortcuts => format!("{USER_GUIDE}#{anchor}"),
        };
    }
    let (path, anchor) = match dest.split_once('#') {
        Some((path, anchor)) => (path, format!("#{anchor}")),
        None => (dest, String::new()),
    };
    let mut parts = vec!["docs"];
    for part in directory.split('/').chain(path.split('/')) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    let path = parts.join("/");
    let local = path.strip_prefix("docs/").unwrap_or("");
    if local.starts_with("img/") {
        return format!("{local}{anchor}");
    }
    if local == "user-guide.md" || is_topic(local) {
        return if on == Page::Guide && !anchor.is_empty() {
            anchor
        } else {
            format!("{USER_GUIDE}{anchor}")
        };
    }
    format!("{REPOSITORY}{path}{anchor}")
}

fn is_topic(path: &str) -> bool {
    path.strip_prefix("guide/")
        .is_some_and(|file| file.ends_with(".md") && !file.contains('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headings_get_githubs_anchors() {
        assert_eq!(slug("Crop & Straighten"), "crop--straighten");
        assert_eq!(
            slug("Copying, pasting and resetting settings"),
            "copying-pasting-and-resetting-settings"
        );
        assert_eq!(slug("Look stability (#199)"), "look-stability-199");
        let mut taken = Vec::new();
        assert_eq!(unique("menus".into(), &mut taken), "menus");
        assert_eq!(unique("menus".into(), &mut taken), "menus-1");
    }

    #[test]
    fn links_stay_in_the_help_or_go_to_github() {
        assert_eq!(link("#library", Page::Guide, ""), "#library");
        assert_eq!(
            link("presets.md#presets", Page::Shortcuts, "guide/"),
            "user-guide.html#presets"
        );
        assert_eq!(
            link("../img/develop.jpg", Page::Guide, "guide/"),
            "img/develop.jpg"
        );
        assert_eq!(
            link(
                "../../README.md#supported-cameras-and-files",
                Page::Guide,
                "guide/"
            ),
            "https://github.com/tkjaer/photo-workflow-lab/blob/main/README.md#supported-cameras-and-files"
        );
        assert_eq!(
            link("../development.md", Page::Guide, "guide/"),
            "https://github.com/tkjaer/photo-workflow-lab/blob/main/docs/development.md"
        );
        assert_eq!(
            link("https://example.com/a", Page::Guide, "guide/"),
            "https://example.com/a"
        );
    }

    #[test]
    fn the_guide_renders_with_its_shortcuts_and_images() {
        let docs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs");
        let out = std::env::temp_dir().join(format!("xtask-help-{}", std::process::id()));
        let _ = fs::remove_dir_all(&out);
        write(&docs, &out).unwrap();
        let guide = fs::read_to_string(out.join(USER_GUIDE)).unwrap();
        let shortcuts = fs::read_to_string(out.join(SHORTCUTS)).unwrap();
        assert!(guide.contains("<h2 id=\"keyboard-shortcuts\">"), "anchors");
        assert!(guide.contains("<h2 id=\"crop--straighten\">"), "anchors");
        assert!(guide.contains("<table>"), "tables");
        assert!(guide.contains("src=\"img/"), "images");
        for href in guide.split("href=\"").skip(1) {
            let href = &href[..href.find('"').unwrap()];
            assert!(
                !href.contains(".md") || href.starts_with(REPOSITORY),
                "{href} is not in the help"
            );
            if let Some(anchor) = href.strip_prefix('#') {
                assert!(
                    guide.contains(&format!("id=\"{anchor}\""))
                        || guide.contains(&format!("name=\"{anchor}\"")),
                    "missing target {href}"
                );
            }
        }
        assert!(shortcuts.contains("<h2 id=\"keyboard-shortcuts\">"));
        assert!(!shortcuts.contains("<h2 id=\"menus\">"), "one section");
        assert!(shortcuts.contains("href=\"user-guide.html\""));
        assert!(!STYLE.contains('#'), "system colours, no hex");
        for entry in fs::read_dir(docs.join("img")).unwrap() {
            assert!(out.join("img").join(entry.unwrap().file_name()).is_file());
        }
        fs::remove_dir_all(out).unwrap();
    }
}
