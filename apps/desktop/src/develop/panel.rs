//! Publish the Develop panel's controls and sections to Slint.

use std::rc::Rc;

use develop_settings::{SectionSwitch, WhiteBalanceMode};
use slint::{ComponentHandle, Model, VecModel};

use crate::edits::{self, EditController};
use crate::edits::{PRESETS_HEADING, PROFILE_HEADING};
use crate::{
    AppWindow, BlackWhiteState, ControlRow, Editor, PanelLayoutState, SectionSpan, VignetteState,
    WhiteBalanceState,
};

pub(crate) fn sync_rows(app: &AppWindow, editor: &Editor, edits: &EditController) {
    let views = edits.controls();
    let headings = edits::panel_headings();
    let mixer_view = editor.mixer.borrow().view;
    let grading_view = editor.grading_view.get();
    for (index, view) in views.iter().enumerate() {
        // The Colour Mixer shows one band, or one slider of each (#249);
        // Colour Grading one range (#267).
        let (shown, short_label) = mixer_view
            .row(view.id)
            .or_else(|| grading_view.row(view.id))
            .unwrap_or((true, view.short_label));
        let row = ControlRow {
            id: view.id.into(),
            label: view.label.into(),
            short_label: short_label.into(),
            filtered: !shown,
            track: edits::slider_track(view.id).into(),
            section: view.section.to_uppercase().into(),
            heading: i32::try_from(view.heading).unwrap_or_default(),
            heading_id: headings
                .get(view.heading)
                .map(|heading| heading.id.as_str())
                .unwrap_or_default()
                .into(),
            minimum: view.minimum,
            maximum: view.maximum,
            step: view.step,
            default_value: view.default,
            value: view.value,
            display: view.display.clone().into(),
            is_default: view.is_default,
            enabled: view.enabled,
            needs_process: view
                .needs_process
                .and_then(|process| i32::try_from(process).ok())
                .unwrap_or_default(),
            preview: view.preview.into(),
            disclosure: view
                .disclosure
                .and_then(|place| i32::try_from(place).ok())
                .unwrap_or(-1),
            hosts_disclosure: view
                .hosts_disclosure
                .and_then(|place| i32::try_from(place).ok())
                .unwrap_or(-1),
            disclosure_on_heading: view.disclosure_on_heading,
            disclosure_edited: view.disclosure_edited,
            disclosure_id: view.disclosure_id.into(),
            disclosure_text: view.disclosure_text.into(),
            disclosure_description: view.disclosure_description.into(),
            hidden: view.hidden,
            offers_update: view.offers_update,
            group_title: view.group_title.into(),
            group_description: view.group_description.into(),
            group_opens: view
                .group_opens
                .and_then(|place| i32::try_from(place).ok())
                .unwrap_or(-1),
            group_opens_id: view.group_opens_id.into(),
            group_summary: view.group_summary.as_str().into(),
            group_edited: view.group_edited,
        };
        if index >= editor.controls.row_count() {
            editor.controls.push(row);
        } else if editor.controls.row_data(index).as_ref() != Some(&row) {
            editor.controls.set_row_data(index, row);
        }
    }
    // The registry's sections the photo changes, for the note on hidden
    // sections (#382).
    let adjustments = &edits.document().live().adjustments;
    let off: Vec<_> = headings
        .iter()
        .map(|heading| {
            SectionSwitch::from_id(&heading.id)
                .is_some_and(|switch| !adjustments.section_enabled(switch))
        })
        .collect();
    if app.get_sections_off().iter().ne(off.iter().copied()) {
        app.set_sections_off(Rc::new(VecModel::from(off)).into());
    }
    let changed = develop_settings::Section::ALL
        .into_iter()
        .filter(|section| !section.is_default(adjustments))
        .map(develop_settings::Section::id)
        .collect();
    CHANGED.with(|slot| *slot.borrow_mut() = changed);
    sync_sections(app, &editor.controls);
}

thread_local! {
    /// The ids of the registry sections the open photo changes.
    static CHANGED: std::cell::RefCell<Vec<&'static str>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Lays the sections out again after the panel's layout changed (#382).
pub(crate) fn rearrange(app: &AppWindow) {
    let controls = app.get_controls();
    if let Some(controls) = controls.as_any().downcast_ref::<VecModel<ControlRow>>() {
        sync_sections(app, controls);
    }
}

/// The sections in the panel's order and whether each shows (#382);
/// the default before the preferences are read.
fn arrangement(app: &AppWindow) -> Vec<(String, bool)> {
    let published = app.global::<PanelLayoutState>().get_sections();
    if published.row_count() == 0 {
        return super::panel_layout::sections()
            .into_iter()
            .map(|section| (section.id, true))
            .collect();
    }
    published
        .iter()
        .map(|section| (section.id.to_string(), section.shown))
        .collect()
}

pub(crate) fn sync_colour_modes(app: &AppWindow, edits: &EditController) {
    let mode = edits.white_balance_mode();
    let index = WhiteBalanceMode::ALL
        .iter()
        .position(|candidate| *candidate == mode)
        .unwrap_or_default();
    let white_balance = app.global::<WhiteBalanceState>();
    white_balance.set_mode_index(i32::try_from(index).unwrap_or_default());
    // Temp and Tint show a held eyedropper preview's values (#381), marked.
    white_balance.set_previewing(edits.previewing_white_balance());
    sync_black_white(app, edits);
}

pub(crate) fn sync_vignette(app: &AppWindow, edits: &EditController) {
    let style = edits.vignette_style();
    let index = image_domain::VignetteStyle::ALL
        .iter()
        .position(|candidate| *candidate == style)
        .unwrap_or_default();
    let vignette = app.global::<VignetteState>();
    vignette.set_style_index(i32::try_from(index).unwrap_or_default());
    vignette.set_summary(edits.effects_summary().into());
}

/// Lays the Develop panel's rows out by heading (sections B, #264): one
/// [`SectionSpan`] per heading with its own model of rows, in the panel's
/// order without hidden sections (#382), Presets and Profile among them. Each section's
/// rows are updated in place, row by row, and a span is set only when its
/// heading changes, so a value change dirties its own row's line alone:
/// Slint marks every reader of a model's rows dirty when any row changes,
/// which would restart every open section's and knob's animation. New
/// spans and models are made only when the headings or their rows' count
/// change.
fn sync_sections(app: &AppWindow, controls: &VecModel<ControlRow>) {
    let rows: Vec<ControlRow> = controls.iter().collect();
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        match runs.last_mut() {
            Some((_, count)) if rows[index - 1].heading == row.heading => *count += 1,
            _ => runs.push((index, 1)),
        }
    }
    // The sections that show, in the panel's order (#382): Presets and
    // Profile have no rows; a heading the arrangement lacks keeps its
    // rows, last.
    let arrangement = arrangement(app);
    let run_of = |id: &str| {
        runs.iter()
            .copied()
            .find(|&(first, _)| rows[first].heading_id == id)
    };
    let mut placed: Vec<(String, Option<(usize, usize)>)> = Vec::new();
    for (id, shown) in &arrangement {
        if !*shown {
            continue;
        }
        if id == PRESETS_HEADING || id == PROFILE_HEADING {
            placed.push((id.clone(), None));
        } else if let Some(run) = run_of(id) {
            placed.push((id.clone(), Some(run)));
        }
    }
    for &(first, count) in &runs {
        let id = rows[first].heading_id.to_string();
        if !arrangement.iter().any(|(known, _)| *known == id) {
            placed.push((id, Some((first, count))));
        }
    }
    publish_hidden_changes(app, &arrangement, &rows, &run_of);

    let current = app.get_sections();
    let same_layout = current.row_count() == placed.len()
        && current.iter().zip(&placed).all(|(span, (id, run))| {
            let (first, count) = run.map_or((-1, 0), |(first, count)| {
                (
                    i32::try_from(first).unwrap_or(-1),
                    i32::try_from(count).unwrap_or_default(),
                )
            });
            span.heading_id.as_str() == id && span.first == first && span.count == count
        });
    let spans = current
        .as_any()
        .downcast_ref::<VecModel<SectionSpan>>()
        .filter(|_| same_layout);
    // A heading that needs a newer process offers the update unless the
    // heading before it does too. It compares the headings' own rows, not
    // the previous row, which may be a disclosure row needing another
    // process (Presence ▸ Detail before process 9 above Noise Reduction,
    // #321). "Before" is the processing order, whatever the panel's.
    let offers = |first: usize| {
        let previous = runs
            .iter()
            .take_while(|&&(start, _)| start < first)
            .last()
            .map(|&(start, _)| &rows[start]);
        rows[first].needs_process > 0 && previous.is_none_or(|head| head.needs_process == 0)
    };
    let headings = crate::edits::panel_headings();
    let changed: Vec<&str> = CHANGED.with(|changed| changed.borrow().clone());
    // A section's switch shows while the section is off its default (#379).
    let edited = |id: &str, run: Option<(usize, usize)>| {
        changed.contains(&id)
            || run.is_some_and(|(first, count)| {
                rows[first..first + count].iter().any(|row| !row.is_default)
            })
    };
    // Apart from the spans, so a value change rebuilds no section's rows
    // (#264).
    let sections_edited: Vec<bool> = headings
        .iter()
        .map(|heading| {
            let run = placed
                .iter()
                .find(|(id, _)| *id == heading.id)
                .and_then(|(_, run)| *run);
            edited(&heading.id, run)
        })
        .collect();
    if app
        .get_sections_edited()
        .iter()
        .ne(sections_edited.iter().copied())
    {
        app.set_sections_edited(Rc::new(VecModel::from(sections_edited)).into());
    }
    let span_of =
        |place: usize, id: &str, run: Option<(usize, usize)>, model: slint::ModelRc<ControlRow>| {
            let leading = place == 0;
            let Some((first, count)) = run else {
                let heading = headings
                    .iter()
                    .position(|heading| heading.id == id)
                    .and_then(|index| i32::try_from(index).ok())
                    .unwrap_or_default();
                let section = headings
                    .iter()
                    .find(|heading| heading.id == id)
                    .map(|heading| heading.label)
                    .unwrap_or_default();
                return SectionSpan {
                    first: -1,
                    count: 0,
                    heading,
                    section: section.into(),
                    heading_id: id.into(),
                    hosts_disclosure: -1,
                    rows: model,
                    leading,
                    ..SectionSpan::default()
                };
            };
            let head = &rows[first];
            SectionSpan {
                first: i32::try_from(first).unwrap_or_default(),
                count: i32::try_from(count).unwrap_or_default(),
                heading: head.heading,
                section: headings
                    .get(usize::try_from(head.heading).unwrap_or_default())
                    .map(|heading| heading.label)
                    .unwrap_or_default()
                    .into(),
                heading_id: head.heading_id.clone(),
                head_id: head.id.clone(),
                needs_process: head.needs_process,
                offers_update: offers(first),
                hosts_disclosure: head.hosts_disclosure,
                disclosure_on_heading: head.disclosure_on_heading,
                disclosure_edited: head.disclosure_edited,
                disclosure_id: head.disclosure_id.clone(),
                disclosure_text: head.disclosure_text.clone(),
                disclosure_description: head.disclosure_description.clone(),
                rows: model,
                leading,
            }
        };
    let Some(spans) = spans else {
        let made: Vec<SectionSpan> = placed
            .iter()
            .enumerate()
            .map(|(place, (id, run))| {
                let rows = run.map_or_else(Vec::new, |(first, count)| {
                    rows[first..first + count].to_vec()
                });
                let model = Rc::new(VecModel::from(rows));
                span_of(place, id, *run, model.into())
            })
            .collect();
        app.set_sections(Rc::new(VecModel::from(made)).into());
        return;
    };
    for (place, (id, run)) in placed.iter().enumerate() {
        let Some(old) = spans.row_data(place) else {
            continue;
        };
        if let (Some((first, count)), Some(model)) = (
            run,
            old.rows.as_any().downcast_ref::<VecModel<ControlRow>>(),
        ) {
            for (offset, row) in rows[*first..first + count].iter().enumerate() {
                if model.row_data(offset).as_ref() != Some(row) {
                    model.set_row_data(offset, row.clone());
                }
            }
        }
        let new = span_of(place, id, *run, old.rows.clone());
        if new != old {
            spans.set_row_data(place, new);
        }
    }
}

/// Names the hidden sections the photo changes (#382), whose settings
/// still apply: a registry section off its default ([`CHANGED`]), or a
/// heading's rows off theirs (the groups under Detail and Light).
fn publish_hidden_changes(
    app: &AppWindow,
    arrangement: &[(String, bool)],
    rows: &[ControlRow],
    run_of: &dyn Fn(&str) -> Option<(usize, usize)>,
) {
    let changed: Vec<&str> = CHANGED.with(|changed| {
        let changed = changed.borrow();
        arrangement
            .iter()
            .filter(|(_, shown)| !*shown)
            .filter(|(id, _)| {
                changed.contains(&id.as_str())
                    || run_of(id).is_some_and(|(first, count)| {
                        rows[first..first + count].iter().any(|row| !row.is_default)
                    })
            })
            .filter_map(|(id, _)| super::panel_layout::label(id))
            .collect()
    });
    let state = app.global::<PanelLayoutState>();
    let note = changed.join(", ");
    if state.get_hidden_changes().as_str() != note {
        state.set_hidden_changes(note.into());
    }
}

/// The Black & White switch and filter menu (#130): the presets, plus
/// "Custom" while the mix matches none of them.
fn sync_black_white(app: &AppWindow, edits: &EditController) {
    use develop_settings::BlackWhiteFilter;

    let state = app.global::<BlackWhiteState>();
    let on = edits.black_white_enabled();
    state.set_on(on);
    state.set_checked(on);
    let filter = edits.black_white_filter();
    let mut labels: Vec<slint::SharedString> = BlackWhiteFilter::ALL
        .iter()
        .map(|filter| filter.label().into())
        .collect();
    if filter.is_none() {
        labels.push("Custom".into());
    }
    let current = state.get_filters();
    if current.row_count() != labels.len() {
        state.set_filters(Rc::new(VecModel::from(labels)).into());
    }
    if state.get_filter_ids().row_count() != BlackWhiteFilter::ALL.len() {
        let ids: Vec<slint::SharedString> = BlackWhiteFilter::ALL
            .iter()
            .map(|filter| filter.id().into())
            .collect();
        state.set_filter_ids(Rc::new(VecModel::from(ids)).into());
    }
    let index = filter
        .and_then(|filter| BlackWhiteFilter::ALL.iter().position(|f| *f == filter))
        .unwrap_or(BlackWhiteFilter::ALL.len());
    state.set_filter_index(i32::try_from(index).unwrap_or_default());
}
