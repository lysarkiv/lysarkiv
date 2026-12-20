//! Publish the Develop panel's controls and sections to Slint.

use std::rc::Rc;

use develop_settings::WhiteBalanceMode;
use slint::{ComponentHandle, Model, VecModel};

use crate::edits::{self, EditController};
use crate::{
    AppWindow, BlackWhiteState, ControlRow, Editor, SectionSpan, VignetteState, WhiteBalanceState,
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
    sync_sections(app, &editor.controls);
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
/// [`SectionSpan`] per heading with its own model of rows. Each section's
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
    let current = app.get_sections();
    let same_layout = current.row_count() == runs.len()
        && current.iter().zip(&runs).all(|(span, &(first, count))| {
            usize::try_from(span.first) == Ok(first) && usize::try_from(span.count) == Ok(count)
        });
    let spans = current
        .as_any()
        .downcast_ref::<VecModel<SectionSpan>>()
        .filter(|_| same_layout);
    // A heading that needs a newer process offers the update unless the
    // heading before it does too. It compares the headings' own rows, not
    // the previous row, which may be a disclosure row needing another
    // process (Presence ▸ Detail before process 9 above Noise Reduction,
    // #321).
    let offers = |first: usize| {
        let previous = runs
            .iter()
            .take_while(|&&(start, _)| start < first)
            .last()
            .map(|&(start, _)| &rows[start]);
        rows[first].needs_process > 0 && previous.is_none_or(|head| head.needs_process == 0)
    };
    let span_of = |first: usize, count: usize, model: slint::ModelRc<ControlRow>| {
        let head = &rows[first];
        SectionSpan {
            first: i32::try_from(first).unwrap_or_default(),
            count: i32::try_from(count).unwrap_or_default(),
            heading: head.heading,
            section: head.section.clone(),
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
        }
    };
    let Some(spans) = spans else {
        let made: Vec<SectionSpan> = runs
            .iter()
            .map(|&(first, count)| {
                let model = Rc::new(VecModel::from(rows[first..first + count].to_vec()));
                span_of(first, count, model.into())
            })
            .collect();
        app.set_sections(Rc::new(VecModel::from(made)).into());
        return;
    };
    for (place, &(first, count)) in runs.iter().enumerate() {
        let Some(old) = spans.row_data(place) else {
            continue;
        };
        if let Some(model) = old.rows.as_any().downcast_ref::<VecModel<ControlRow>>() {
            for (offset, row) in rows[first..first + count].iter().enumerate() {
                if model.row_data(offset).as_ref() != Some(row) {
                    model.set_row_data(offset, row.clone());
                }
            }
        }
        let new = span_of(first, count, old.rows.clone());
        if new != old {
            spans.set_row_data(place, new);
        }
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
