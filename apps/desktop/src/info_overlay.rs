//! The info overlay (#317): a few lines of the photo's metadata over the
//! top left of the Loupe's and Develop's photo, under the status chip.
//!
//! **I** cycles it Off → Info 1 → Info 2 → Off (`view.info_overlay`);
//! Shift-I still shows the Info panel (`view.info`). Each info set is up to
//! three line templates chosen in the Settings window (app-wide
//! preferences, src/preferences.rs), such as `{camera} · {lens}`. With
//! "Show briefly when changing photos" (the default) it shows for
//! `LibraryMetrics.info-overlay-duration` after a photo change or a cycle, then
//! fades; "Always show" keeps it up. Its size is Small, Medium (the
//! default) or Large (#344), also chosen in Settings.
//!
//! A template is text and `{token}`s ([`TOKENS`]). The values are the Info
//! panel's ([`crate::library::info::sections`]) and the catalog's culling,
//! so the overlay never says something the panel does not. A token with no
//! value collapses: text before a token goes with it, the punctuation and
//! spaces between two tokens only show when both have a value, and a line
//! with no value at all is left out, so the lines below move up. An
//! unknown `{name}` stays as typed, so a typo shows.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::time::Duration;

use catalog_sqlite::{ColorLabel, Flag, LibraryPhoto, PhotoId};
use serde_json::{Value, json};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::commands::{CommandSpec, ParamKind, ParamSpec, Registry};
use crate::library::info::{self, Section};
use crate::{
    AppWindow, CompareState, InfoOverlayState, LibraryState, OverlaySize, PreferencesState,
};

/// Every token, as written in a template.
pub const TOKENS: [&str; 21] = [
    "{filename}",
    "{folder}",
    "{date}",
    "{time}",
    "{camera}",
    "{lens}",
    "{focal}",
    "{aperture}",
    "{shutter}",
    "{iso}",
    "{exposure}",
    "{dimensions}",
    "{rating}",
    "{flag}",
    "{label}",
    "{keywords}",
    "{title}",
    "{caption}",
    "{copyright}",
    "{film_sim}",
    "{process}",
];

/// The lines of an info set.
pub const LINES: usize = 3;

/// Info 1's and Info 2's templates before any are chosen.
pub const DEFAULT_TEMPLATES: [[&str; LINES]; 2] = [
    ["{filename}", "{date} {time}", "{dimensions}"],
    ["{camera} · {lens}", "{exposure}", "{rating} {flag}"],
];

pub fn default_templates() -> [[String; LINES]; 2] {
    DEFAULT_TEMPLATES.map(|set| set.map(str::to_owned))
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Token {
    Filename,
    Folder,
    Date,
    Time,
    Camera,
    Lens,
    Focal,
    Aperture,
    Shutter,
    Iso,
    Exposure,
    Dimensions,
    Rating,
    Flag,
    Label,
    Keywords,
    Title,
    Caption,
    Copyright,
    FilmSim,
    Process,
}

impl Token {
    pub const ALL: [Self; 21] = [
        Self::Filename,
        Self::Folder,
        Self::Date,
        Self::Time,
        Self::Camera,
        Self::Lens,
        Self::Focal,
        Self::Aperture,
        Self::Shutter,
        Self::Iso,
        Self::Exposure,
        Self::Dimensions,
        Self::Rating,
        Self::Flag,
        Self::Label,
        Self::Keywords,
        Self::Title,
        Self::Caption,
        Self::Copyright,
        Self::FilmSim,
        Self::Process,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Filename => "filename",
            Self::Folder => "folder",
            Self::Date => "date",
            Self::Time => "time",
            Self::Camera => "camera",
            Self::Lens => "lens",
            Self::Focal => "focal",
            Self::Aperture => "aperture",
            Self::Shutter => "shutter",
            Self::Iso => "iso",
            Self::Exposure => "exposure",
            Self::Dimensions => "dimensions",
            Self::Rating => "rating",
            Self::Flag => "flag",
            Self::Label => "label",
            Self::Keywords => "keywords",
            Self::Title => "title",
            Self::Caption => "caption",
            Self::Copyright => "copyright",
            Self::FilmSim => "film_sim",
            Self::Process => "process",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|token| token.name() == name)
    }
}

/// A photo's token values: only the ones it has.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts(BTreeMap<Token, String>);

impl Facts {
    /// `photo`'s values, from the Info panel's `sections` for it and its
    /// culling. `{process}` comes from Develop ([`set_process`]).
    pub fn of(photo: &LibraryPhoto, sections: &[Section]) -> Self {
        let mut facts = Self::default();
        let row = |title: &str, label: &str| info::value(sections, title, label);
        facts.set(Token::Filename, Some(photo.file_name.as_str()));
        facts.set(
            Token::Folder,
            photo
                .path
                .parent()
                .and_then(|folder| folder.file_name())
                .and_then(|name| name.to_str()),
        );
        // "2024-05-01 10:20:30 +02:00", without the offset.
        let mut captured = row(info::CAPTURE, "Captured")
            .unwrap_or_default()
            .split_whitespace();
        facts.set(Token::Date, captured.next());
        facts.set(Token::Time, captured.next());
        facts.set(Token::Camera, row(info::CAMERA, "Camera"));
        facts.set(Token::Lens, row(info::CAMERA, "Lens"));
        // "50 mm (75 mm in 35 mm)": the lens's own focal length.
        facts.set(
            Token::Focal,
            row(info::EXPOSURE, "Focal length")
                .map(|focal| focal.split(" (").next().unwrap_or(focal)),
        );
        facts.set(Token::Aperture, row(info::EXPOSURE, "Aperture"));
        facts.set(Token::Shutter, row(info::EXPOSURE, "Shutter"));
        let iso = row(info::EXPOSURE, "ISO").map(|iso| format!("ISO {iso}"));
        facts.set(Token::Iso, iso.as_deref());
        let exposure = [Token::Shutter, Token::Aperture, Token::Iso, Token::Focal]
            .into_iter()
            .filter_map(|token| facts.get(token))
            .collect::<Vec<_>>()
            .join(" · ");
        facts.set(Token::Exposure, Some(exposure.as_str()));
        facts.set(Token::Dimensions, row(info::CAPTURE, "Dimensions"));
        let culling = &photo.culling;
        let stars = "★".repeat(usize::from(culling.rating.min(5)));
        facts.set(Token::Rating, Some(stars.as_str()));
        facts.set(
            Token::Flag,
            match culling.flag {
                Flag::Picked => Some("Pick"),
                Flag::Rejected => Some("Rejected"),
                Flag::Unflagged => None,
            },
        );
        facts.set(
            Token::Label,
            match culling.color_label {
                ColorLabel::None => None,
                ColorLabel::Red => Some("Red"),
                ColorLabel::Yellow => Some("Yellow"),
                ColorLabel::Green => Some("Green"),
                ColorLabel::Blue => Some("Blue"),
                ColorLabel::Purple => Some("Purple"),
            },
        );
        facts.set(Token::Keywords, row(info::IPTC, "Keywords"));
        facts.set(Token::Title, row(info::IPTC, "Title"));
        facts.set(Token::Caption, row(info::IPTC, "Caption"));
        facts.set(Token::Copyright, row(info::IPTC, "Copyright"));
        facts.set(Token::FilmSim, row(info::RECIPE, "Film simulation"));
        facts
    }

    /// The values the Settings preview shows without a photo.
    fn sample() -> Self {
        let mut facts = Self::default();
        for (token, value) in [
            (Token::Filename, "DSCF0001.RAF"),
            (Token::Folder, "2024"),
            (Token::Date, "2024-05-01"),
            (Token::Time, "10:20:30"),
            (Token::Camera, "FUJIFILM X-Pro2"),
            (Token::Lens, "XF50mmF2 R WR"),
            (Token::Focal, "50 mm"),
            (Token::Aperture, "f/2"),
            (Token::Shutter, "1/250 s"),
            (Token::Iso, "ISO 500"),
            (Token::Exposure, "1/250 s · f/2 · ISO 500 · 50 mm"),
            (Token::Dimensions, "6032 × 4032"),
            (Token::Rating, "★★★"),
            (Token::Flag, "Pick"),
            (Token::Label, "Red"),
            (Token::Keywords, "Lisbon, Street"),
            (Token::Title, "Tram 28"),
            (Token::FilmSim, "Classic Chrome"),
        ] {
            facts.set(token, Some(value));
        }
        facts
    }

    fn set(&mut self, token: Token, value: Option<&str>) {
        match value.map(str::trim).filter(|value| !value.is_empty()) {
            Some(value) => {
                self.0.insert(token, value.to_owned());
            }
            None => {
                self.0.remove(&token);
            }
        }
    }

    pub fn get(&self, token: Token) -> Option<&str> {
        self.0.get(&token).map(String::as_str)
    }

    fn with_process(&self, process: Option<u32>) -> Self {
        let mut facts = self.clone();
        let process = process.map(|number| format!("Process {number}"));
        facts.set(Token::Process, process.as_deref());
        facts
    }

    pub fn to_json(&self) -> Value {
        Value::Object(
            self.0
                .iter()
                .map(|(token, value)| (token.name().to_owned(), json!(value)))
                .collect(),
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Part {
    Text(String),
    Token(Token),
}

/// One line's template: text and tokens.
#[derive(Clone, Debug, PartialEq)]
pub struct Template(Vec<Part>);

impl Template {
    /// Never fails: an unknown or unclosed `{…}` is text.
    pub fn parse(text: &str) -> Self {
        let mut parts = Vec::new();
        let mut literal = String::new();
        let mut rest = text.trim();
        while let Some(start) = rest.find('{') {
            literal.push_str(&rest[..start]);
            let after = &rest[start + 1..];
            let token = after
                .find('}')
                .and_then(|end| Some((Token::parse(&after[..end])?, end)));
            match token {
                Some((token, end)) => {
                    if !literal.is_empty() {
                        parts.push(Part::Text(std::mem::take(&mut literal)));
                    }
                    parts.push(Part::Token(token));
                    rest = &after[end + 1..];
                }
                None => {
                    literal.push('{');
                    rest = after;
                }
            }
        }
        literal.push_str(rest);
        if !literal.is_empty() {
            parts.push(Part::Text(literal));
        }
        Self(parts)
    }

    /// The line for `facts`, or `None` when it would say nothing: every
    /// token in it is missing (a line of text alone shows as it is).
    pub fn render(&self, facts: &Facts) -> Option<String> {
        // Each token with the separator before it and its label (the text
        // that goes with it).
        let mut tokens: Vec<(String, String, Token)> = Vec::new();
        let mut pending = String::new();
        for part in &self.0 {
            match part {
                Part::Text(text) => pending.push_str(text),
                Part::Token(token) => {
                    let text = std::mem::take(&mut pending);
                    let (separator, label) = if tokens.is_empty() {
                        (String::new(), text)
                    } else {
                        split_separator(&text)
                    };
                    tokens.push((separator, label, *token));
                }
            }
        }
        if tokens.is_empty() {
            let text = pending.trim();
            return (!text.is_empty()).then(|| text.to_owned());
        }
        let mut line = String::new();
        let mut any = false;
        for (separator, label, token) in &tokens {
            let Some(value) = facts.get(*token) else {
                continue;
            };
            if any {
                line.push_str(separator);
            }
            line.push_str(label);
            line.push_str(value);
            any = true;
        }
        let last = tokens.last().map(|(_, _, token)| *token)?;
        if facts.get(last).is_some() {
            line.push_str(&pending);
        }
        let line = line.trim();
        (any && !line.is_empty()).then(|| line.to_owned())
    }
}

/// Text between two tokens: the punctuation and spaces up to the first
/// letter, digit or opening bracket separate them, the rest labels the
/// token after it ("`, ISO `" is ", " and "ISO ").
fn split_separator(text: &str) -> (String, String) {
    let at = text
        .char_indices()
        .find(|(_, character)| character.is_alphanumeric() || "([{\"'“‘«".contains(*character))
        .map_or(text.len(), |(at, _)| at);
    (text[..at].to_owned(), text[at..].to_owned())
}

/// The lines `templates` make for `facts`, without the empty ones.
pub fn render(templates: &[String], facts: &Facts) -> Vec<String> {
    templates
        .iter()
        .filter_map(|template| Template::parse(template).render(facts))
        .collect()
}

/// Off, Info 1 or Info 2.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Mode {
    #[default]
    Off,
    Info1,
    Info2,
}

impl Mode {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Info1 => "info1",
            Self::Info2 => "info2",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        [Self::Off, Self::Info1, Self::Info2]
            .into_iter()
            .find(|mode| mode.name() == name)
    }

    const fn next(self) -> Self {
        match self {
            Self::Off => Self::Info1,
            Self::Info1 => Self::Info2,
            Self::Info2 => Self::Off,
        }
    }

    const fn set(self) -> Option<usize> {
        match self {
            Self::Off => None,
            Self::Info1 => Some(0),
            Self::Info2 => Some(1),
        }
    }
}

/// The overlay's size (#344): `overlay.size` in the preferences.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Size {
    /// The original look: the small type, 480 px at most.
    Small,
    #[default]
    Medium,
    Large,
}

impl Size {
    pub const ALL: [Self; 3] = [Self::Small, Self::Medium, Self::Large];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Medium => "medium",
            Self::Large => "large",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|size| size.name() == name)
    }

    pub const fn to_slint(self) -> OverlaySize {
        match self {
            Self::Small => OverlaySize::Small,
            Self::Medium => OverlaySize::Medium,
            Self::Large => OverlaySize::Large,
        }
    }
}

struct State {
    templates: [[String; LINES]; 2],
    size: Size,
    briefly: bool,
    mode: Mode,
    /// The photo the overlay describes (the Info panel's), with its values.
    photo: Option<(PhotoId, Facts)>,
    /// The process of the photo open in Develop or the Loupe.
    process: Option<(PhotoId, u32)>,
    /// The photo last shown on the stage, to show the overlay briefly when
    /// it changes; none in the grid.
    stage_photo: Option<PhotoId>,
    /// Whether it shows now (until a brief showing fades).
    shown: bool,
    /// Which brief showing is the latest, so an earlier one's timer leaves
    /// it up.
    serial: u64,
}

impl Default for State {
    fn default() -> Self {
        Self {
            templates: default_templates(),
            size: Size::default(),
            briefly: true,
            mode: Mode::Off,
            photo: None,
            process: None,
            stage_photo: None,
            shown: false,
            serial: 0,
        }
    }
}

impl State {
    fn facts(&self) -> Option<Facts> {
        let (id, facts) = self.photo.as_ref()?;
        let process = self
            .process
            .as_ref()
            .filter(|(photo, _)| photo == id)
            .map(|(_, process)| *process);
        Some(facts.with_process(process))
    }

    fn lines(&self, mode: Mode) -> Vec<String> {
        match (mode.set(), self.facts()) {
            (Some(set), Some(facts)) => render(&self.templates[set], &facts),
            _ => Vec::new(),
        }
    }
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
    static PREVIEW_REVISION: Cell<i32> = const { Cell::new(0) };
}

/// Registers `view.info_overlay` and shows the state so far.
pub fn install(app: &AppWindow, registry: &Registry) {
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        state.mode = Mode::Off;
        state.shown = false;
        state.stage_photo = None;
    });
    let (weak, enabled) = (app.as_weak(), app.as_weak());
    registry.register(
        CommandSpec::new(
            "view.info_overlay",
            "Info Overlay",
            "Shows Info 1 or Info 2 over the Loupe's or Develop's photo, or nothing (#317): \
             the lines chosen in Settings ▸ Info Overlay. Without `show` it cycles Off, \
             Info 1, Info 2 (I).",
        )
        .menu("View")
        .param(ParamSpec::optional(
            "show",
            ParamKind::choice(&["off", "info1", "info2"]),
            "off, info1 or info2; cycles when omitted.",
        )),
        move || enabled.upgrade().is_some_and(|app| on_stage(&app)),
        move |_, params| {
            let Some(app) = weak.upgrade() else {
                return Ok(());
            };
            let mode = match params.text("show") {
                Some(name) => Mode::from_name(name).ok_or("show is off, info1 or info2")?,
                None => STATE.with(|state| state.borrow().mode.next()),
            };
            set_mode(&app, mode);
            Ok(())
        },
    );
    publish(app);
}

/// Whether the stage shows one photo the overlay can go on: the Loupe or
/// Develop, not the grid, Compare or Survey.
fn on_stage(app: &AppWindow) -> bool {
    !app.global::<LibraryState>().get_active()
        && !app.global::<CompareState>().get_active()
        && !crate::survey::active(app)
}

pub fn set_mode(app: &AppWindow, mode: Mode) {
    STATE.with(|state| state.borrow_mut().mode = mode);
    show(app);
}

/// The Settings window's templates and timing (src/preferences.rs).
pub fn set_templates(app: &AppWindow, templates: &[[String; LINES]; 2], briefly: bool) {
    let timing = STATE.with(|state| {
        let mut state = state.borrow_mut();
        state.templates = templates.clone();
        std::mem::replace(&mut state.briefly, briefly) != briefly
    });
    if timing {
        show(app);
    } else {
        publish(app);
    }
}

/// The Settings window's size (src/preferences.rs).
pub fn set_size(app: &AppWindow, size: Size) {
    STATE.with(|state| state.borrow_mut().size = size);
    app.global::<InfoOverlayState>().set_size(size.to_slint());
}

/// The Info panel's photo and its values (src/library/mod.rs), as it
/// changes; `on_stage` while the Loupe or Develop shows it. A new photo on
/// the stage shows the overlay briefly.
pub fn set_photo(app: &AppWindow, photo: Option<(PhotoId, Facts)>, on_stage: bool) {
    let (changed, step) = STATE.with(|state| {
        let mut state = state.borrow_mut();
        let id = photo.as_ref().map(|(id, _)| id.clone());
        let step = if on_stage {
            let step = id.is_some() && state.stage_photo != id;
            state.stage_photo = id;
            step
        } else {
            state.stage_photo = None;
            false
        };
        let changed = state.photo != photo;
        if changed {
            state.photo = photo;
        }
        (changed, step)
    });
    if changed {
        PREVIEW_REVISION.set(PREVIEW_REVISION.get().wrapping_add(1));
    }
    if step {
        show(app);
    } else if changed {
        publish(app);
    }
}

/// The process of the photo open in Develop or the Loupe, for
/// `{process}`.
pub fn set_process(app: &AppWindow, photo: Option<&PhotoId>, process: u32) {
    let process = photo.map(|photo| (photo.clone(), process));
    let changed = STATE.with(|state| {
        let mut state = state.borrow_mut();
        let changed = state.process != process;
        state.process = process;
        changed
    });
    if changed {
        PREVIEW_REVISION.set(PREVIEW_REVISION.get().wrapping_add(1));
        publish(app);
    }
}

/// Shows the overlay, for `LibraryMetrics.info-overlay-duration` when it shows
/// briefly.
fn show(app: &AppWindow) {
    let (briefly, serial) = STATE.with(|state| {
        let mut state = state.borrow_mut();
        state.shown = state.mode != Mode::Off;
        state.serial = state.serial.wrapping_add(1);
        (state.briefly && state.shown, state.serial)
    });
    publish(app);
    if !briefly {
        return;
    }
    let millis = app
        .global::<crate::LibraryMetrics>()
        .get_info_overlay_duration();
    let duration = Duration::from_millis(u64::try_from(millis).unwrap_or_default());
    let weak = app.as_weak();
    slint::Timer::single_shot(duration, move || {
        let Some(app) = weak.upgrade() else {
            return;
        };
        let latest = STATE.with(|state| {
            let mut state = state.borrow_mut();
            let latest = state.serial == serial && state.briefly;
            if latest {
                state.shown = false;
            }
            latest
        });
        if latest {
            publish(&app);
        }
    });
}

/// Puts the state on the window and the Settings preview.
fn publish(app: &AppWindow) {
    let (mode, shown, lines, photo) = STATE.with(|state| {
        let state = state.borrow();
        let photo = state
            .photo
            .as_ref()
            .and_then(|(_, facts)| facts.get(Token::Filename))
            .unwrap_or_default()
            .to_owned();
        (state.mode, state.shown, state.lines(state.mode), photo)
    });
    let global = app.global::<InfoOverlayState>();
    let index = match mode {
        Mode::Off => 0,
        Mode::Info1 => 1,
        Mode::Info2 => 2,
    };
    global.set_mode(index);
    global.set_off_checked(mode == Mode::Off);
    global.set_info1_checked(mode == Mode::Info1);
    global.set_info2_checked(mode == Mode::Info2);
    global.set_shown(shown);
    let current: Vec<String> = slint::Model::iter(&global.get_lines())
        .map(|line| line.to_string())
        .collect();
    if current != lines {
        let lines: Vec<slint::SharedString> = lines.into_iter().map(Into::into).collect();
        global.set_lines(ModelRc::new(VecModel::from(lines)));
    }
    let revision = PREVIEW_REVISION.get();
    crate::preferences::with_window(|window| {
        let state = window.global::<PreferencesState>();
        state.set_preview_photo(photo.into());
        state.set_preview_revision(revision);
    });
}

/// Brings the Settings window's previews up to date (as it opens).
pub fn publish_preview(app: &AppWindow) {
    publish(app);
}

/// The Settings window's preview of `templates`: the current photo's lines
/// (or a sample photo's without one), one per line.
pub fn preview(templates: &[String]) -> String {
    preview_lines(templates).join("\n")
}

/// [`preview`]'s lines, which the Settings window draws at the overlay's
/// size.
pub fn preview_lines(templates: &[String]) -> Vec<String> {
    let facts = STATE
        .with(|state| state.borrow().facts())
        .unwrap_or_else(Facts::sample);
    render(templates, &facts)
}

/// `ui.inspect`'s `info_overlay`: the mode, whether it shows, its lines,
/// both sets' templates and lines, the timing, the size, the values and
/// the tokens.
pub fn inspect(app: &AppWindow) -> Value {
    STATE.with(|state| {
        let state = state.borrow();
        let global = app.global::<InfoOverlayState>();
        json!({
            "mode": state.mode.name(),
            "shown": state.shown && state.mode != Mode::Off,
            "visible": global.get_shown() && global.get_mode() != 0
                && slint::Model::row_count(&global.get_lines()) > 0 && on_stage(app),
            "lines": state.lines(state.mode),
            "show": if state.briefly { "briefly" } else { "always" },
            // Small, medium or large (#344).
            "size": state.size.name(),
            "info1": { "templates": state.templates[0], "lines": state.lines(Mode::Info1) },
            "info2": { "templates": state.templates[1], "lines": state.lines(Mode::Info2) },
            "facts": state.facts().map(|facts| facts.to_json()),
            "tokens": TOKENS,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::info::tests::photo;
    use catalog_sqlite::IndexState;

    fn facts(values: &[(Token, &str)]) -> Facts {
        let mut facts = Facts::default();
        for (token, value) in values {
            facts.set(*token, Some(value));
        }
        facts
    }

    fn line(template: &str, facts: &Facts) -> Option<String> {
        Template::parse(template).render(facts)
    }

    #[test]
    fn every_token_parses_by_its_name() {
        for (token, text) in Token::ALL.into_iter().zip(TOKENS) {
            assert_eq!(format!("{{{}}}", token.name()), text);
            assert_eq!(
                Template::parse(text),
                Template(vec![Part::Token(token)]),
                "{text}"
            );
        }
    }

    #[test]
    fn missing_values_collapse_without_dangling_separators() {
        let all = facts(&[
            (Token::Camera, "FUJIFILM X-Pro2"),
            (Token::Lens, "XF50mmF2 R WR"),
            (Token::Rating, "★★★"),
            (Token::Flag, "Pick"),
            (Token::Date, "2024-05-01"),
            (Token::Time, "10:20:30"),
        ]);
        assert_eq!(
            line("{camera} · {lens}", &all).as_deref(),
            Some("FUJIFILM X-Pro2 · XF50mmF2 R WR")
        );
        let no_lens = facts(&[(Token::Camera, "FUJIFILM X-Pro2")]);
        assert_eq!(
            line("{camera} · {lens}", &no_lens).as_deref(),
            Some("FUJIFILM X-Pro2")
        );
        let no_camera = facts(&[(Token::Lens, "XF50mmF2 R WR")]);
        assert_eq!(
            line("{camera} · {lens}", &no_camera).as_deref(),
            Some("XF50mmF2 R WR")
        );
        assert_eq!(line("{camera} · {lens}", &Facts::default()), None);
        // The separator before the next value with one, not the gap.
        assert_eq!(
            line(
                "{date} {time} · {camera}",
                &facts(&[(Token::Date, "d"), (Token::Camera, "c")])
            )
            .as_deref(),
            Some("d · c")
        );
        // A label goes with its token.
        let iso = facts(&[(Token::Aperture, "f/2"), (Token::Iso, "500")]);
        assert_eq!(
            line("{aperture}, ISO {iso}", &iso).as_deref(),
            Some("f/2, ISO 500")
        );
        assert_eq!(
            line("{aperture}, ISO {iso}", &facts(&[(Token::Aperture, "f/2")])).as_deref(),
            Some("f/2")
        );
        assert_eq!(
            line("{aperture}, ISO {iso}", &facts(&[(Token::Iso, "500")])).as_deref(),
            Some("ISO 500")
        );
        assert_eq!(
            line("Shot on {camera}", &no_camera),
            None,
            "a label without its value"
        );
        // Brackets open with the token after them and close with the last.
        assert_eq!(
            line("{camera} ({lens})", &all).as_deref(),
            Some("FUJIFILM X-Pro2 (XF50mmF2 R WR)")
        );
        assert_eq!(
            line("{camera} ({lens})", &no_lens).as_deref(),
            Some("FUJIFILM X-Pro2")
        );
        assert_eq!(
            line("{camera} ({lens})", &no_camera).as_deref(),
            Some("(XF50mmF2 R WR)")
        );
        // Text alone shows as it is; an unknown or open brace is text.
        assert_eq!(line(" Hello ", &all).as_deref(), Some("Hello"));
        assert_eq!(line("", &all), None);
        assert_eq!(
            line("{camra} {camera}", &all).as_deref(),
            Some("{camra} FUJIFILM X-Pro2")
        );
        assert_eq!(line("{camera", &all).as_deref(), Some("{camera"));
        assert_eq!(
            line("{rating} {flag}", &facts(&[(Token::Flag, "Pick")])).as_deref(),
            Some("Pick")
        );
    }

    #[test]
    fn empty_lines_drop_out_so_the_next_moves_up() {
        let facts = facts(&[(Token::Filename, "a.RAF"), (Token::Dimensions, "10 × 20")]);
        let lines = render(
            &[
                "{filename}".into(),
                "{date} {time}".into(),
                "{dimensions}".into(),
            ],
            &facts,
        );
        assert_eq!(lines, ["a.RAF", "10 × 20"]);
        assert!(render(&[String::new(), "{title}".into()], &facts).is_empty());
    }

    #[test]
    fn values_are_the_info_panels_and_the_cullings() {
        let mut photo = photo(IndexState::Indexed);
        photo.culling.rating = 3;
        photo.culling.flag = Flag::Picked;
        photo.culling.color_label = ColorLabel::Green;
        let sections = info::sections(&photo, None);
        let facts = Facts::of(&photo, &sections);
        let get = |token| facts.get(token);
        assert_eq!(get(Token::Filename), Some("DSCF0001.RAF"));
        assert_eq!(get(Token::Folder), Some("2024"));
        assert_eq!(get(Token::Date), Some("2024-05-01"));
        assert_eq!(get(Token::Time), Some("10:20:30"));
        assert_eq!(get(Token::Camera), Some("FUJIFILM X-Pro2"));
        assert_eq!(get(Token::Lens), Some("XF50mmF2 R WR"));
        assert_eq!(get(Token::Focal), Some("50 mm"));
        assert_eq!(get(Token::Aperture), Some("f/2"));
        assert_eq!(get(Token::Shutter), Some("1/250 s"));
        assert_eq!(get(Token::Iso), Some("ISO 500"));
        assert_eq!(
            get(Token::Exposure),
            Some("1/250 s · f/2 · ISO 500 · 50 mm")
        );
        assert_eq!(get(Token::Dimensions), Some("6032 × 4032"));
        assert_eq!(get(Token::Rating), Some("★★★"));
        assert_eq!(get(Token::Flag), Some("Pick"));
        assert_eq!(get(Token::Label), Some("Green"));
        assert_eq!(get(Token::FilmSim), None, "no details read");
        assert_eq!(get(Token::Process), None);
        let defaults = default_templates();
        assert_eq!(
            render(&defaults[0], &facts),
            ["DSCF0001.RAF", "2024-05-01 10:20:30", "6032 × 4032"]
        );
        assert_eq!(
            render(&defaults[1], &facts.with_process(Some(6))),
            [
                "FUJIFILM X-Pro2 · XF50mmF2 R WR",
                "1/250 s · f/2 · ISO 500 · 50 mm",
                "★★★ Pick"
            ]
        );
        assert_eq!(
            line("{process}", &facts.with_process(Some(6))).as_deref(),
            Some("Process 6")
        );

        // An unrated, unflagged photo with no lens or exposure.
        photo.culling = Default::default();
        let metadata = photo.metadata.as_mut().expect("metadata");
        metadata.lens = None;
        metadata.exposure_time = None;
        metadata.f_number = None;
        metadata.iso = None;
        metadata.focal_length_mm = None;
        let sections = info::sections(&photo, None);
        let facts = Facts::of(&photo, &sections);
        assert_eq!(
            get_all(&facts, &[Token::Rating, Token::Flag, Token::Exposure]),
            [None; 3]
        );
        assert_eq!(render(&defaults[1], &facts), ["FUJIFILM X-Pro2"]);
    }

    fn get_all<'a>(facts: &'a Facts, tokens: &[Token]) -> Vec<Option<&'a str>> {
        tokens.iter().map(|token| facts.get(*token)).collect()
    }
}
