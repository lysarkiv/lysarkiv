//! The shared Profiles section of the two desktop import reviews.

use std::path::Path;

use preset_import::profiles::{Choice, Problem, ProblemRow, ProfileReview};
use serde_json::{Value, json};
use slint::{Model, ModelRc, VecModel};

use crate::commands::{CommandSpec, ParamKind, ParamSpec};
use crate::worker::thousands;
use crate::{DropdownItem, ImportProfileRow};

pub fn cameras(catalog: Option<&Path>) -> Result<Vec<(String, String)>, String> {
    catalog
        .map(catalog_sqlite::Library::camera_models)
        .transpose()
        .map(Option::unwrap_or_default)
        .map_err(|error| format!("Cannot read the archive's cameras: {error}"))
}

pub fn command(id: &'static str) -> CommandSpec {
    CommandSpec::new(
        id,
        "Choose How to Import Preset Profiles",
        "Changes what the review does with every preset in one profile problem row.",
    )
    .param(ParamSpec::required(
        "problem",
        ParamKind::Text,
        "adobe, uncovered or missing.",
    ))
    .param(ParamSpec::required(
        "choice",
        ParamKind::Text,
        "without, keep or skip (where offered).",
    ))
}

fn label(problem: Problem, choice: Choice) -> &'static str {
    match (problem, choice) {
        (Problem::Adobe, Choice::Without) => "Use Lysarkiv colour",
        (_, Choice::Without) => "Import without the profile",
        (Problem::Uncovered, Choice::Keep) => "Import them anyway",
        (_, Choice::Keep) => "Keep the reference",
        (_, Choice::Skip) => "Don't import these presets",
    }
}

fn row(profiles: &ProfileReview, row: &ProblemRow) -> ImportProfileRow {
    let count = thousands(row.presets);
    let noun = if row.presets == 1 {
        "preset"
    } else {
        "presets"
    };
    let verb = if row.presets == 1 { "uses" } else { "use" };
    let profile_count = |count, kind| {
        let noun = if count == 1 { "profile" } else { "profiles" };
        format!("{} {kind} {noun}", thousands(count))
    };
    let title = match row.problem {
        Problem::Adobe if row.presets == 1 => "1 preset uses an Adobe profile".to_owned(),
        Problem::Adobe => format!("{count} presets use Adobe profiles"),
        Problem::Uncovered if profiles.cameras.is_empty() => {
            format!("{count} {noun} {verb} {}", profile_count(row.files, "film"))
        }
        Problem::Uncovered if row.presets == 1 => {
            "1 preset uses a profile made for another camera".to_owned()
        }
        Problem::Uncovered => format!("{count} {noun} {verb} profiles made for other cameras"),
        Problem::Missing => format!(
            "{count} {noun} {verb} {}",
            profile_count(row.names.len(), "missing film"),
        ),
    };
    let detail = match row.problem {
        Problem::Adobe => "Keeping the reference shows a note in Develop.".to_owned(),
        Problem::Uncovered if profiles.cameras.is_empty() => String::new(),
        Problem::Uncovered if row.files == 1 => format!(
            "Your photos are from {}. This film profile doesn't cover them.",
            profiles.cameras.join(", ")
        ),
        Problem::Uncovered => format!(
            "Your photos are from {}. None of these {} film profiles cover them.",
            profiles.cameras.join(", "),
            thousands(row.files)
        ),
        Problem::Missing => "No matching profile was found to use. Keeping the reference shows a note until it is installed.".to_owned(),
    };
    let mut examples = row
        .names
        .iter()
        .take(3)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if row.names.len() > 3 {
        examples.push('…');
    }
    ImportProfileRow {
        id: row.problem.id().into(),
        title: title.into(),
        detail: detail.into(),
        examples: examples.into(),
        names: if row.names.len() > 3 {
            row.names
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
                .into()
        } else {
            "".into()
        },
        current: label(row.problem, row.choice).into(),
        choices: ModelRc::new(VecModel::from(
            row.options()
                .iter()
                .map(|&choice| DropdownItem {
                    id: choice.id().into(),
                    label: label(row.problem, choice).into(),
                    ..DropdownItem::default()
                })
                .collect::<Vec<_>>(),
        )),
    }
}

pub fn rows(profiles: &ProfileReview) -> ModelRc<ImportProfileRow> {
    ModelRc::new(VecModel::from(
        profiles
            .rows
            .values()
            .map(|item| row(profiles, item))
            .collect::<Vec<_>>(),
    ))
}

pub fn inspect(profiles: &ProfileReview) -> Value {
    json!(profiles.rows.values().map(|item| {
        let shown = row(profiles, item);
        json!({
            "problem": item.problem.id(),
            "presets": item.presets,
            "profile_files": item.files,
            "names": item.names,
            "choice": item.choice.id(),
            "label": shown.current.as_str(),
            "title": shown.title.as_str(),
            "detail": shown.detail.as_str(),
            "options": shown.choices.iter().map(|choice| choice.id.to_string()).collect::<Vec<_>>(),
        })
    }).collect::<Vec<_>>())
}
