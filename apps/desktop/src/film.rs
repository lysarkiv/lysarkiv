use develop_settings::film::{FilmData, FilmLook, FilmStatus, PrintGrade};
use film_model::data::profile::development_time_index;
use serde_json::{Value, json};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::{AppWindow, Editor, FilmControlRow, FilmOptionRow, FilmPackRow, FilmState};

pub(crate) mod browser;
mod pack;
mod solve;
pub mod store;

use store::{Choice, FilmStore};

pub(crate) const MODEL_CREDIT: &str =
    "film-model is based on spektrafilm by Andrea Volpato (GPL-3.0).";

pub(crate) struct Control {
    pub range: usize,
    pub label: &'static str,
    pub unit: &'static str,
    pub default: f32,
    pub print: bool,
    pub value: fn(&mut FilmLook) -> &mut f32,
}

pub(crate) const CONTROLS: &[Control] = &[
    Control {
        range: 0,
        label: "Camera exposure",
        unit: " EV",
        default: 0.0,
        print: false,
        value: |look| &mut look.exposure_ev,
    },
    Control {
        range: 1,
        label: "Print exposure",
        unit: " EV",
        default: 0.0,
        print: true,
        value: |look| &mut look.print_exposure_ev,
    },
    Control {
        range: 2,
        label: "Yellow filter",
        unit: " CC",
        default: 0.0,
        print: true,
        value: |look| &mut look.filtration_y,
    },
    Control {
        range: 3,
        label: "Magenta filter",
        unit: " CC",
        default: 0.0,
        print: true,
        value: |look| &mut look.filtration_m,
    },
    Control {
        range: 7,
        label: "Grain amount",
        unit: "%",
        default: 100.0,
        print: false,
        value: |look| &mut look.grain_amount,
    },
    Control {
        range: 8,
        label: "Grain size",
        unit: "%",
        default: 100.0,
        print: false,
        value: |look| &mut look.grain_size,
    },
    Control {
        range: 5,
        label: "Halation",
        unit: "%",
        default: 100.0,
        print: false,
        value: |look| &mut look.halation,
    },
    Control {
        range: 6,
        label: "Diffusion",
        unit: "%",
        default: 0.0,
        print: false,
        value: |look| &mut look.diffusion,
    },
];

impl Control {
    pub(crate) fn is_filtration(&self) -> bool {
        matches!(
            FilmLook::RANGES[self.range].0,
            "filtration_y" | "filtration_m"
        )
    }
}

fn displayed_grade(look: &FilmLook) -> Option<PrintGrade> {
    look.print_grade.or_else(|| {
        let [c, m, y] = look.neutral_filters?;
        let filters = [c, m + look.filtration_m, y + look.filtration_y];
        PrintGrade::ALL
            .into_iter()
            .find(|grade| grade.filters() == filters)
    })
}

fn option_row(
    label: &str,
    kind: &str,
    parameter: &str,
    labels: impl IntoIterator<Item = SharedString>,
    ids: impl IntoIterator<Item = SharedString>,
    selected: i32,
    enabled: bool,
) -> FilmOptionRow {
    FilmOptionRow {
        label: label.into(),
        kind: kind.into(),
        parameter: parameter.into(),
        labels: model(labels),
        ids: model(ids),
        selected,
        enabled,
        wide: false,
        note: SharedString::default(),
    }
}

const GRADE_NOTE: &str = "Lower grades soften contrast. Higher grades increase it.";

/// A greyed row for a choice the current film or paper doesn't have.
fn unused_row(label: &str, kind: &str, text: &str) -> FilmOptionRow {
    option_row(
        label,
        kind,
        "",
        [text.into()],
        [SharedString::default()],
        0,
        false,
    )
}

fn grade_row(look: &FilmLook) -> FilmOptionRow {
    let grade = displayed_grade(look);
    let custom = grade.is_none();
    FilmOptionRow {
        note: GRADE_NOTE.into(),
        ..option_row(
            "Grade",
            "grade",
            "grade",
            custom
                .then_some(SharedString::from("Custom"))
                .into_iter()
                .chain(PrintGrade::ALL.map(|grade| {
                    SharedString::from(if grade == PrintGrade::Two {
                        "2 (Normal)"
                    } else {
                        grade.id()
                    })
                })),
            custom
                .then_some(SharedString::default())
                .into_iter()
                .chain(PrintGrade::ALL.map(|grade| SharedString::from(grade.id()))),
            grade
                .and_then(|grade| PrintGrade::ALL.iter().position(|g| *g == grade))
                .map_or(0, |index| index as i32),
            true,
        )
    }
}

fn development_row(store: &FilmStore, look: &FilmLook) -> Option<FilmOptionRow> {
    let development = store.development_times(&look.stock)?;
    let times = &development.minutes;
    let normal = development_time_index(times, development.default);
    let selected = development_time_index(
        times,
        look.development_time.map(f64::from).or(development.default),
    );
    Some(FilmOptionRow {
        wide: true,
        ..option_row(
            "Development",
            "development",
            "minutes",
            times.iter().enumerate().map(|(index, minutes)| {
                let suffix = if Some(index) == normal {
                    " (Normal)"
                } else {
                    ""
                };
                SharedString::from(format!("{minutes} min{suffix}"))
            }),
            times
                .iter()
                .map(|minutes| SharedString::from(minutes.to_string())),
            selected.map_or(-1, |index| index as i32),
            true,
        )
    })
}

/// The dropdown row of `kind` (`paper`, `grade`, `table` or
/// `development`) the Film panel shows, if any.
pub(crate) fn option(app: &AppWindow, kind: &str) -> Option<FilmOptionRow> {
    app.global::<FilmState>()
        .get_options()
        .iter()
        .find(|row| row.kind == kind)
}

fn model<T: Clone + 'static>(values: impl IntoIterator<Item = T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(values.into_iter().collect::<Vec<_>>()))
}

fn selection(
    choices: &mut Vec<FilmData>,
    selected: Option<&FilmData>,
    empty: &str,
    empty_id: &str,
) -> i32 {
    choices.insert(0, FilmData::new(empty_id, empty));
    let Some(selected) = selected else {
        return 0;
    };
    if let Some(index) = choices
        .iter()
        .position(|data| data.sha256 == selected.sha256)
    {
        return index as i32;
    }
    choices.push(FilmData::new("", format!("Missing: {}", selected.name)));
    choices.len() as i32 - 1
}

pub(crate) fn sync(app: &AppWindow, store: &FilmStore, look: Option<&FilmLook>) {
    let state = app.global::<FilmState>();
    state.set_has_look(look.is_some());
    state.set_enabled(look.is_some_and(|look| look.enabled));
    let browser = app.global::<crate::FilmBrowserState>();
    browser.set_selected(look.map_or("", |look| look.stock.sha256.as_str()).into());
    browser.set_selected_note(
        look.and_then(|look| look.paper.as_ref())
            .map_or("Scanned", |paper| paper.name.as_str())
            .into(),
    );
    state.set_stock_name(look.map_or("", |look| look.stock.name.as_str()).into());
    state.set_route(
        look.map(|look| match &look.paper {
            Some(paper) => format!("{} → printed on {}", look.stock.name, paper.name),
            None => format!("{} → scanned", look.stock.name),
        })
        .unwrap_or_else(|| "No film chosen".to_owned())
        .into(),
    );
    let status = look.map(|look| store.status(look));
    state.set_missing(
        matches!(&status, Some(FilmStatus::Missing(_)))
            || look.is_some_and(|look| !look.enabled && store.missing(look).next().is_some()),
    );
    state.set_status(
        status
            .and_then(|status| status.message())
            .unwrap_or_default()
            .into(),
    );
    state.set_look_credit(
        look.map(|look| store.look_credits(look).join("\n"))
            .unwrap_or_default()
            .into(),
    );
    let mut tables = store.choices(Choice::Table);
    let mut papers = look
        .map(|look| store.papers(&look.stock))
        .unwrap_or_default();
    state.set_scans_slide(look.is_some_and(|look| store.scans_slide(look)));
    state.set_slide_view_gain(look.is_some_and(|look| look.slide_view_gain));
    let can_choose_paper = look.is_some_and(|look| look.paper.is_some()) || !papers.is_empty();
    state.set_has_tables(!tables.is_empty());
    let paper_index = selection(
        &mut papers,
        look.and_then(|look| look.paper.as_ref()),
        "Scan",
        "scan",
    );
    let table_index = selection(
        &mut tables,
        look.map(|look| &look.table),
        "Choose table",
        "",
    );
    let graded_look = look.filter(|look| store.has_print_grades(look));
    // Every row shows with or without a film, greyed where it doesn't
    // apply, so the Film section keeps its height between photos and films.
    let options = vec![
        option_row(
            "Output",
            "paper",
            "sha256",
            papers
                .iter()
                .map(|item| SharedString::from(store.paper_label(item))),
            papers.iter().map(|item| SharedString::from(&item.sha256)),
            paper_index,
            can_choose_paper,
        ),
        graded_look.map_or_else(
            || FilmOptionRow {
                note: GRADE_NOTE.into(),
                ..unused_row("Grade", "grade", "Graded papers only")
            },
            grade_row,
        ),
        option_row(
            "Table",
            "table",
            "sha256",
            tables.iter().map(|item| SharedString::from(&item.name)),
            tables.iter().map(|item| SharedString::from(&item.sha256)),
            table_index,
            !tables.is_empty(),
        ),
        look.and_then(|look| development_row(store, look))
            .unwrap_or_else(|| FilmOptionRow {
                wide: true,
                ..unused_row("Development", "development", "No times for this film")
            }),
    ];
    set_options(&state, options);
    let mut shown = look.cloned();
    let controls: Vec<FilmControlRow> = CONTROLS
        .iter()
        .map(|control| {
            let (id, min, max) = FilmLook::RANGES[control.range];
            FilmControlRow {
                id: id.into(),
                label: control.label.into(),
                unit: control.unit.into(),
                min,
                max,
                default_value: control.default,
                value: shown
                    .as_mut()
                    .map_or(control.default, |look| *(control.value)(look)),
                adjustable: shown.as_ref().is_some_and(|look| {
                    (!control.print || look.paper.is_some())
                        && (graded_look.is_none() || !control.is_filtration())
                }),
            }
        })
        .collect();
    set_controls(&state, controls);
}

/// Updates the Film panel's dropdown rows in place, so each keeps its
/// instance (and the keyboard focus) as its data changes.
fn set_options(state: &FilmState<'_>, rows: Vec<FilmOptionRow>) {
    let current = state.get_options();
    let Some(vec) = current.as_any().downcast_ref::<VecModel<FilmOptionRow>>() else {
        state.set_options(model(rows));
        return;
    };
    let len = rows.len();
    for (index, row) in rows.into_iter().enumerate() {
        if index >= vec.row_count() {
            vec.push(row);
        } else {
            vec.set_row_data(index, row);
        }
    }
    while vec.row_count() > len {
        vec.remove(vec.row_count() - 1);
    }
}

/// Changes only the rows that differ (#500). A new model would rebuild
/// every slider after each edit, and the one just used, which has the
/// keyboard focus, would go and take the keys with it.
fn set_controls(state: &FilmState<'_>, rows: Vec<FilmControlRow>) {
    let current = state.get_controls();
    let Some(vec) = current.as_any().downcast_ref::<VecModel<FilmControlRow>>() else {
        state.set_controls(model(rows));
        return;
    };
    for (index, row) in rows.iter().enumerate() {
        if index >= vec.row_count() {
            vec.push(row.clone());
        } else if vec.row_data(index).as_ref() != Some(row) {
            vec.set_row_data(index, row.clone());
        }
    }
    while vec.row_count() > rows.len() {
        vec.remove(vec.row_count() - 1);
    }
}

pub(crate) fn publish(app: &AppWindow, editor: &Editor) {
    let store = editor.films.borrow();
    let state = app.global::<FilmState>();
    state.set_available(store.available());
    state.set_has_stocks(!store.choices(Choice::Stock).is_empty());
    state.set_model_credit(MODEL_CREDIT.into());
    state.set_packs(model(store.film_credits().into_iter().map(|pack| {
        FilmPackRow {
            name: pack.name.into(),
            id: pack.id.into(),
            credits: pack.credits.join("\n").into(),
            file_credits: model(pack.files.into_iter().map(SharedString::from)),
        }
    })));
    sync(app, &store, editor.edits.borrow().panel_film());
    drop(store);
    browser::publish(app, editor);
}

pub(crate) fn inspect(editor: &Editor, in_develop: bool) -> Value {
    let store = editor.films.borrow();
    let edits = editor.edits.borrow();
    let look = in_develop
        .then(|| edits.document().live().adjustments.film.as_ref())
        .flatten();
    let status = look.map(|look| store.status(look));
    json!({
        "look": look,
        "status": status.as_ref().map(|status| match status {
            FilmStatus::Off => "off",
            FilmStatus::Ready => "ready",
            FilmStatus::NotAvailable => "not_available",
            FilmStatus::OtherModel(_) => "other_model",
            FilmStatus::Missing(_) => "missing",
        }),
        "message": status.and_then(|status| status.message()),
        "stocks": store.choices(Choice::Stock),
        "papers": look.map(|look| store.papers(&look.stock)),
        "tables": store.choices(Choice::Table),
        "credits": look.map(|look| store.look_credits(look)),
        "packs": store.film_credits(),
        "browser": editor.app.upgrade().map(|app| browser::inspect(&app)),
    })
}

/// `look` with the Film exposure Settings asks for: for a slide scan,
/// metered at the film's rated speed (render-core's `film_match`
/// `metered`) unless Settings asks for the match; otherwise about as bright
/// as the photo without film (`matched`): Camera exposure for a scan, Print
/// exposure for a print. Called when Film is turned on, a stock
/// is chosen or previewed, or the output changes; nothing else matches, so
/// saved looks, presets and pasted settings keep their exposure. `look`
/// comes back as it is when the photo or the look cannot be measured.
pub(crate) fn matched(editor: &Editor, look: FilmLook) -> FilmLook {
    if !measurable(editor, &look) {
        return look;
    }
    #[cfg(feature = "film")]
    match matching::matched(editor, &look) {
        Ok(Some(matched)) => return matched,
        Ok(None) => {}
        Err(error) => eprintln!("lysarkiv warning: Film exposure match: {error}"),
    }
    look
}

/// The Film exposure choice in Settings (metering slides by default).
fn exposure_choice(editor: &Editor) -> browser::FilmExposure {
    editor.app.upgrade().map_or_else(Default::default, |app| {
        browser::FilmExposure::parse(&app.global::<crate::FilmBrowserState>().get_exposure())
            .unwrap_or_default()
    })
}

/// Whether Settings sets the exposure at all (not "Leave exposure alone").
fn matching_on(editor: &Editor) -> bool {
    exposure_choice(editor) != browser::FilmExposure::Off
}

/// Whether [`matched`] would measure `look`: the match is on, and the look
/// is on and renders.
fn measurable(editor: &Editor, look: &FilmLook) -> bool {
    cfg!(feature = "film")
        && matching_on(editor)
        && look.enabled
        && matches!(editor.films.borrow().status(look), FilmStatus::Ready)
}

/// The last frame measured, for one photo (by its decoded source) at one
/// set of settings. It keeps the source's allocation (a `Weak`), so a later
/// photo cannot be taken for it at the same address.
#[cfg_attr(not(feature = "film"), allow(dead_code))]
struct FrameCache<S, T> {
    entry: Option<(std::sync::Weak<S>, String, std::rc::Rc<T>)>,
}

impl<S, T> Default for FrameCache<S, T> {
    fn default() -> Self {
        Self { entry: None }
    }
}

#[cfg_attr(not(feature = "film"), allow(dead_code))]
impl<S, T> FrameCache<S, T> {
    fn get(&self, source: &std::sync::Arc<S>, settings: &str) -> Option<std::rc::Rc<T>> {
        self.entry
            .as_ref()
            .filter(|(cached, text, _)| {
                std::sync::Weak::ptr_eq(cached, &std::sync::Arc::downgrade(source))
                    && text == settings
            })
            .map(|(_, _, frame)| frame.clone())
    }

    fn put(&mut self, source: &std::sync::Arc<S>, settings: String, frame: std::rc::Rc<T>) {
        self.entry = Some((std::sync::Arc::downgrade(source), settings, frame));
    }
}

/// The exposure set by the last match on one photo, for a scan (Camera
/// exposure) and for a print (Print exposure). The two do not stand in for
/// each other: a print matches with Print exposure and keeps the Camera
/// exposure.
#[derive(Clone, Copy, Default)]
#[cfg_attr(not(feature = "film"), allow(dead_code))]
struct LastMatched {
    scan: Option<f32>,
    print: Option<f32>,
}

#[cfg_attr(not(feature = "film"), allow(dead_code))]
impl LastMatched {
    fn remember(&mut self, look: &FilmLook) {
        if look.paper.is_some() {
            self.print = Some(look.print_exposure_ev);
        } else {
            self.scan = Some(look.exposure_ev);
        }
    }

    /// `look` at the exposure last matched for its route, if one was.
    fn estimate(&self, look: &FilmLook) -> Option<FilmLook> {
        let mut look = look.clone();
        if look.paper.is_some() {
            look.print_exposure_ev = self.print?;
        } else {
            look.exposure_ev = self.scan?;
        }
        Some(look)
    }
}

#[cfg(feature = "film")]
mod matching {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::rc::Rc;

    use develop_settings::DevelopSettings;
    use develop_settings::film::FilmLook;
    use raw_loader::MosaicSource;
    use render_core::RenderControl;
    use render_core::film_match::MatchFrame;

    use super::FrameCache;
    use crate::Editor;

    /// One photo at one set of settings, measured, and the looks matched
    /// on it so far, so a film tried before is matched at once.
    struct Measured {
        frame: MatchFrame,
        /// Each look's match; `None` where there was nothing to match
        /// ([`MatchFrame::matched`]), and the look keeps its exposure.
        looks: RefCell<HashMap<String, Option<FilmLook>>>,
        last: Cell<super::LastMatched>,
    }

    impl Measured {
        fn remember(&self, look: &FilmLook) {
            let mut last = self.last.get();
            last.remember(look);
            self.last.set(last);
        }

        fn estimate(&self, look: &FilmLook) -> Option<FilmLook> {
            self.last.get().estimate(look)
        }
    }

    /// What tells matches of `look` apart: everything but the exposure the
    /// match sets, and whether slides are metered.
    fn key(look: &FilmLook, meter: bool) -> String {
        let mut look = look.clone();
        if look.paper.is_some() {
            look.print_exposure_ev = 0.0;
        } else {
            look.exposure_ev = 0.0;
        }
        format!("{meter} {look:?}")
    }

    /// The open photo's decoded source and committed settings, without film.
    fn photo(editor: &Editor) -> Option<(std::sync::Arc<MosaicSource>, DevelopSettings, String)> {
        let source = editor.develop.mosaic()?;
        let mut settings = editor.edits.borrow().document().committed().clone();
        settings.adjustments.film = None;
        let text = format!("{settings:?}");
        Some((source, settings, text))
    }

    thread_local! {
        /// The last photo and settings measured, so previews of one stock
        /// after another only render the film.
        static FRAME: RefCell<FrameCache<MosaicSource, Measured>> =
            RefCell::new(FrameCache::default());
        /// Matches run on this thread (the UI checks count them).
        pub(super) static MATCHES: Cell<usize> = const { Cell::new(0) };
    }

    /// `look` matched on the open photo at its committed settings; `None`
    /// before the photo is decoded.
    pub(super) fn matched(editor: &Editor, look: &FilmLook) -> Result<Option<FilmLook>, String> {
        let Some((source, settings, text)) = photo(editor) else {
            return Ok(None);
        };
        let cached = FRAME.with(|cache| cache.borrow().get(&source, &text));
        let measured = match cached {
            Some(measured) => measured,
            None => {
                let measured = Rc::new(Measured {
                    frame: MatchFrame::develop(&source, &settings, look, &RenderControl::default())
                        .map_err(|error| error.to_string())?,
                    looks: RefCell::default(),
                    last: Cell::default(),
                });
                FRAME.with(|cache| cache.borrow_mut().put(&source, text, measured.clone()));
                measured
            }
        };
        let meter = super::exposure_choice(editor) == super::browser::FilmExposure::Meter;
        let key = key(look, meter);
        let known = measured.looks.borrow().get(&key).cloned();
        let matched = match known {
            Some(matched) => matched,
            None => {
                MATCHES.with(|count| count.set(count.get() + 1));
                let matched = placed(&measured.frame, look, meter)?;
                measured.looks.borrow_mut().insert(key, matched.clone());
                matched
            }
        };
        // A look with nothing to match keeps the exposure it comes with,
        // and is no estimate for other films.
        Ok(Some(match matched {
            Some(matched) => {
                measured.remember(&matched);
                matched
            }
            None => look.clone(),
        }))
    }

    /// `look` metered when `meter` is on and it is a slide scan;
    /// otherwise, or where a slide cannot be metered, matched
    /// ([`MatchFrame::matched`]).
    fn placed(
        frame: &MatchFrame,
        look: &FilmLook,
        meter: bool,
    ) -> Result<Option<FilmLook>, String> {
        if meter && let Some(metered) = frame.metered(look)? {
            return Ok(Some(metered));
        }
        frame.matched(look)
    }

    /// `look` as matched before on the open photo at its committed
    /// settings, or else at the exposure last matched there for its route.
    pub(super) fn remembered(editor: &Editor, look: &FilmLook) -> Option<super::AtOnce> {
        let (source, _, text) = photo(editor)?;
        let measured = FRAME.with(|cache| cache.borrow().get(&source, &text))?;
        let meter = super::exposure_choice(editor) == super::browser::FilmExposure::Meter;
        if let Some(matched) = measured.looks.borrow().get(&key(look, meter)) {
            return Some(super::AtOnce::Matched(
                matched.clone().unwrap_or_else(|| look.clone()),
            ));
        }
        measured.estimate(look).map(super::AtOnce::Estimate)
    }
}

/// How many matches have run on this thread.
pub fn match_count() -> usize {
    #[cfg(feature = "film")]
    return matching::MATCHES.with(std::cell::Cell::get);
    #[cfg(not(feature = "film"))]
    0
}

/// A stock chosen or previewed: `look` ([`stock_look`]) matched
/// ([`matched`]), unless it is the current look and already on.
pub(crate) fn chosen(editor: &Editor, current: Option<&FilmLook>, look: FilmLook) -> FilmLook {
    if kept(current, &look) {
        look
    } else {
        matched(editor, look)
    }
}

/// What a preview can show before [`chosen`] has measured the look.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum AtOnce {
    /// [`chosen`]'s result: the look is kept or not matched, or it was
    /// matched before on this photo at these settings.
    Matched(FilmLook),
    /// The look at the exposure last matched on this photo for its route
    /// (scan or print), to show until its own match is ready.
    Estimate(FilmLook),
    /// Nothing matched on this photo yet for its route.
    Wait,
}

pub(crate) fn chosen_at_once(
    editor: &Editor,
    current: Option<&FilmLook>,
    look: &FilmLook,
) -> AtOnce {
    if kept(current, look) || !measurable(editor, look) {
        return AtOnce::Matched(look.clone());
    }
    #[cfg(feature = "film")]
    if editor.develop.mosaic().is_none() {
        return AtOnce::Matched(look.clone());
    }
    #[cfg(feature = "film")]
    return matching::remembered(editor, look).unwrap_or(AtOnce::Wait);
    #[cfg(not(feature = "film"))]
    AtOnce::Wait
}

fn kept(current: Option<&FilmLook>, look: &FilmLook) -> bool {
    current.is_some_and(|current| current.enabled && current.stock.sha256 == look.stock.sha256)
}

pub(crate) fn stock_look(
    store: &FilmStore,
    current: Option<&FilmLook>,
    hash: &str,
) -> Result<FilmLook, String> {
    if let Some(current) = current.filter(|look| look.stock.sha256 == hash) {
        return Ok(FilmLook {
            enabled: true,
            ..current.clone()
        });
    }
    let mut look = store.new_look(hash).map_err(|error| error.to_string())?;
    if let Some(current) = current {
        let mut source = current.clone();
        let keep_grade = current.paper == look.paper;
        let graded = store.has_print_grades(&look);
        for control in CONTROLS {
            if !graded || keep_grade || !control.is_filtration() {
                *(control.value)(&mut look) = *(control.value)(&mut source);
            }
        }
        if keep_grade && graded {
            look.print_grade = current.print_grade;
        }
        look.development_time = current.development_time.filter(|time| {
            store
                .development_times(&look.stock)
                .is_some_and(|development| {
                    development
                        .minutes
                        .iter()
                        .any(|minutes| *minutes as f32 == *time)
                })
        });
        if current.table.sha256 != look.table.sha256
            && store.resolve(&current.table.sha256).is_some()
        {
            store
                .set_table(&mut look, &current.table.sha256)
                .map_err(|error| error.to_string())?;
        }
    }
    look.sanitized().map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::{FrameCache, LastMatched, displayed_grade};
    use develop_settings::film::{FilmData, FilmLook, PrintGrade};
    use std::rc::Rc;
    use std::sync::Arc;

    #[test]
    fn displayed_grade_distinguishes_calibrated_and_legacy_filtration() {
        let mut look = FilmLook::new(
            FilmData::new("stock", "Film"),
            Some(FilmData::new("paper", "Ilford Multigrade FB Classic")),
            FilmData::new("table", "Table"),
        );
        look.neutral_filters = Some([0.0, 50.0, 50.0]);
        assert_eq!(displayed_grade(&look), None);
        look.neutral_filters = Some([0.0, 0.0, 0.0]);
        assert_eq!(displayed_grade(&look), None);
        look.neutral_filters = Some(PrintGrade::Two.filters());
        assert_eq!(displayed_grade(&look), Some(PrintGrade::Two));
        look.filtration_m = 12.0;
        assert_eq!(displayed_grade(&look), None);
        look.print_grade = Some(PrintGrade::Five);
        assert_eq!(displayed_grade(&look), Some(PrintGrade::Five));
        assert_eq!(look.filtration_m, 12.0);
    }

    #[test]
    fn a_frame_is_kept_for_its_own_photo_only() {
        let mut cache = FrameCache::<u32, &str>::default();
        let first = Arc::new(1);
        cache.put(&first, "default".into(), Rc::new("first photo"));
        assert_eq!(
            cache.get(&first, "default").as_deref(),
            Some(&"first photo")
        );
        assert!(cache.get(&first, "edited").is_none());
        // Another photo at the same (default) settings has its own frame,
        // also once the first photo is closed: the cache holds on to the
        // first one's allocation, so the second cannot reuse its address.
        let second = Arc::new(1);
        assert!(cache.get(&second, "default").is_none());
        drop(first);
        let third = Arc::new(1);
        assert!(cache.get(&third, "default").is_none());
        cache.put(&third, "default".into(), Rc::new("third photo"));
        assert_eq!(
            cache.get(&third, "default").as_deref(),
            Some(&"third photo")
        );
    }

    #[test]
    fn an_estimate_takes_the_last_match_of_its_own_route() {
        let data = |name: &str| FilmData::new(name, name);
        let scan = FilmLook {
            exposure_ev: 0.3,
            print_exposure_ev: 0.2,
            ..FilmLook::new(data("slide"), None, data("table"))
        };
        let print = FilmLook {
            paper: Some(data("paper")),
            ..scan.clone()
        };
        let mut last = LastMatched::default();
        assert_eq!(last.estimate(&scan), None, "nothing matched yet");
        last.remember(&FilmLook {
            exposure_ev: 1.8,
            ..scan.clone()
        });
        let estimate = last.estimate(&scan).expect("a scan estimate");
        assert_eq!(
            (estimate.exposure_ev, estimate.print_exposure_ev),
            (1.8, 0.2)
        );
        assert_eq!(
            last.estimate(&print),
            None,
            "a scan says nothing of a print"
        );
        last.remember(&FilmLook {
            print_exposure_ev: -0.5,
            ..print.clone()
        });
        let estimate = last.estimate(&print).expect("a print estimate");
        assert_eq!(
            (estimate.exposure_ev, estimate.print_exposure_ev),
            (0.3, -0.5),
            "the print keeps its Camera exposure"
        );
        assert_eq!(last.estimate(&scan).unwrap().exposure_ev, 1.8);
    }
}
