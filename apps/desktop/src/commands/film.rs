use std::path::PathBuf;
use std::rc::Rc;

use develop_settings::film::{FilmLook, PrintGrade};
use slint::ComponentHandle;

use super::develop::{editing, on_editor, when};
use super::{CommandSpec, ParamKind, ParamSpec, Registry};
use crate::film::{self, CONTROLS};
use crate::{AppWindow, Editor, FilmBrowserState, FilmState};

fn current(editor: &Editor) -> Option<FilmLook> {
    editor
        .edits
        .borrow()
        .document()
        .committed()
        .adjustments
        .film
        .clone()
}

fn change(editor: &Editor, look: Option<FilmLook>, label: &str) -> Result<(), String> {
    let look = look
        .map(FilmLook::sanitized)
        .transpose()
        .map_err(|error| error.to_string())?;
    editor.finish_crop();
    let change = editor.edits.borrow_mut().set_film(look, label);
    editor.apply(Ok(change));
    Ok(())
}

fn refresh(editor: &Editor, app: &AppWindow) {
    film::browser::end_preview(editor);
    film::publish(app, editor);
    if editing(app) {
        editor.render(app);
    }
}

pub(crate) fn register(registry: &Registry, app: &AppWindow, editor: &Rc<Editor>) {
    film::browser::install(app, editor);
    registry.register(
        CommandSpec::new(
            "develop.film.preview_cancel",
            "Cancel Film Preview",
            "Restores the current photo's look without recording a step.",
        ),
        when(app, |app| app.global::<FilmBrowserState>().get_previewing()),
        on_editor(editor, |editor, _| {
            if let Some(app) = editor.app.upgrade() {
                film::browser::cancel(&app, editor);
            }
            Ok(())
        }),
    );
    for (id, label, help, pack) in [
        (
            "film.pack.install",
            "Add Film Pack…",
            "Checks and copies a film pack folder or ZIP to the per-user Film store. Without a path, opens a picker.",
            true,
        ),
        (
            "film.file.add",
            "Add Film File…",
            "Checks and copies a profile (.json) or a table (.npy with a matching .toml). Without a path, opens a picker.",
            false,
        ),
    ] {
        let spec = CommandSpec::new(id, label, help).param(ParamSpec::optional(
            "path",
            ParamKind::Text,
            "The film data to install.",
        ));
        let spec = if pack {
            spec.param(ParamSpec::optional(
                "folder",
                ParamKind::Bool,
                "Open a folder picker instead of a ZIP picker. Ignored with path.",
            ))
        } else {
            spec
        };
        let weak_editor = Rc::downgrade(editor);
        registry.register(
            spec,
            when(app, |app| app.global::<FilmState>().get_available()),
            move |_, params: &super::Params| {
                let Some(editor) = weak_editor.upgrade() else {
                    return Ok(());
                };
                let Some(app) = editor.app.upgrade() else {
                    return Ok(());
                };
                let path = params.text("path").map(PathBuf::from);
                let folder = params.bool("folder").unwrap_or(false);
                crate::library::picker::run(&app, {
                    let weak_app = app.as_weak();
                    async move {
                        let path = match path {
                            Some(path) => Some(path),
                            None if folder => crate::library::picker::pick_folder().await?,
                            None => crate::library::picker::pick_film_file(pack).await?,
                        };
                        if let Some(path) = path {
                            let result = if pack {
                                editor.films.borrow().install(&path)
                            } else {
                                editor.films.borrow().add_file(&path)
                            };
                            result.map_err(|error| format!("Could not add film data: {error}"))?;
                            if let Some(app) = weak_app.upgrade() {
                                refresh(&editor, &app);
                            }
                        }
                        Ok(())
                    }
                })
            },
        );
    }

    registry.register(
        CommandSpec::new(
            "film.pack.remove",
            "Remove Film Data",
            "Removes an installed pack or file without changing photos that refer to it.",
        )
        .param(ParamSpec::required(
            "id",
            ParamKind::Text,
            "The pack id from ui.inspect film.packs.",
        )),
        when(app, |app| app.global::<FilmState>().get_available()),
        on_editor(editor, |editor, params| {
            let id = params.text("id").ok_or("Choose the film data to remove.")?;
            let result = editor.films.borrow().remove(id);
            if let Some(app) = editor.app.upgrade() {
                refresh(editor, &app);
            }
            result.map_err(|error| error.to_string())
        }),
    );
    registry.register(
        CommandSpec::new("develop.film.stock", "Choose Film Stock", "Chooses a stock at its usual paper if installed (positive slide film starts in Scan), keeping the current film settings and table, as its preview in the Film panel shows. Its Film exposure is matched to the photo's brightness: Camera exposure for a scan, Print exposure for a print.")
            .param(ParamSpec::required("sha256", ParamKind::Text, "Stock SHA-256 from ui.inspect film.stocks.")),
        when(app, editing),
        on_editor(editor, |editor, params| {
            let hash = params.text("sha256").ok_or("Choose a film stock.")?;
            let old = current(editor);
            let look = film::stock_look(&editor.films.borrow(), old.as_ref(), hash)?;
            let look = film::chosen(editor, old.as_ref(), look);
            change(editor, Some(look), "Choose film stock")
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.film.paper",
            "Choose Film Output",
            "Chooses Print on an installed paper, or Scan, and matches the Film exposure to the photo's brightness.",
        )
        .param(ParamSpec::required(
            "sha256",
            ParamKind::Text,
            "Paper SHA-256 from ui.inspect film.papers, or \"scan\".",
        )),
        when(app, editing),
        on_editor(editor, |editor, params| {
            let mut look = current(editor).ok_or("Choose a film stock first.")?;
            let id = params.text("sha256").ok_or("Choose a paper or Scan.")?;
            let before = look.paper.clone();
            editor
                .films
                .borrow()
                .set_paper(&mut look, (id != "scan").then_some(id))
                .map_err(|error| error.to_string())?;
            // Scan and print take their brightness from different controls.
            if look.paper != before {
                look = film::matched(editor, look);
            }
            change(editor, Some(look), "Choose film output")
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.film.grade",
            "Choose Print Grade",
            "Changes the contrast grade of a calibrated variable-contrast paper.",
        )
        .param(ParamSpec::required(
            "grade",
            ParamKind::Text,
            "A grade: 00, 0, 1, 2, 3, 4 or 5.",
        )),
        when(app, |app| {
            editing(app) && film::option(app, "grade").is_some_and(|row| row.enabled)
        }),
        on_editor(editor, |editor, params| {
            let mut look = current(editor).ok_or("Choose a film stock first.")?;
            if !editor.films.borrow().has_print_grades(&look) {
                return Err(
                    "Choose Ilford Multigrade FB Classic to set the print grade.".to_owned(),
                );
            }
            let id = params.text("grade").ok_or("Choose a print grade.")?;
            look.print_grade = Some(
                PrintGrade::ALL
                    .into_iter()
                    .find(|grade| grade.id() == id)
                    .ok_or("Choose a print grade from 00 to 5.")?,
            );
            change(editor, Some(look), "Choose print grade")
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.film.development",
            "Choose Film Development",
            "Chooses one of the film profile's measured development times.",
        )
        .param(ParamSpec::required(
            "minutes",
            ParamKind::Text,
            "A measured time in minutes, as a string.",
        )),
        when(app, |app| {
            editing(app) && film::option(app, "development").is_some_and(|row| row.enabled)
        }),
        on_editor(editor, |editor, params| {
            let mut look = current(editor).ok_or("Choose a film stock first.")?;
            let development = editor
                .films
                .borrow()
                .development_times(&look.stock)
                .ok_or("This film does not have a choice of development times.")?;
            let minutes = params
                .text("minutes")
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|time| {
                    *time > 0.0
                        && *time <= f64::from(FilmLook::MAX_DEVELOPMENT_TIME)
                        && development.minutes.contains(time)
                })
                .ok_or("Choose one of the film's measured development times.")?;
            look.development_time = Some(minutes as f32);
            change(editor, Some(look), "Choose film development")
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.film.table",
            "Choose Spectral Table",
            "Chooses the table that turns the photo's colours into spectra.",
        )
        .param(ParamSpec::required(
            "sha256",
            ParamKind::Text,
            "Table SHA-256 from ui.inspect film.tables.",
        )),
        when(app, editing),
        on_editor(editor, |editor, params| {
            let mut look = current(editor).ok_or("Choose a film stock first.")?;
            let hash = params.text("sha256").ok_or("Choose a spectral table.")?;
            editor
                .films
                .borrow()
                .set_table(&mut look, hash)
                .map_err(|error| error.to_string())?;
            change(editor, Some(look), "Choose film table")
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.film.enable",
            "Toggle Film",
            "Turns the current film look on or off, keeping its settings. Turning it on matches its Film exposure to the photo's brightness.",
        )
        .param(ParamSpec::required(
            "enabled",
            ParamKind::Bool,
            "Whether to apply the look.",
        )),
        when(app, editing),
        on_editor(editor, |editor, params| {
            let mut look = current(editor).ok_or("Choose a film stock first.")?;
            let was_enabled = look.enabled;
            look.enabled = params
                .bool("enabled")
                .ok_or("Choose whether to turn Film on or off.")?;
            if look.enabled && !was_enabled {
                look = film::matched(editor, look);
            }
            let label = if look.enabled {
                "Turn on Film"
            } else {
                "Turn off Film"
            };
            change(editor, Some(look), label)
        }),
    );
    let spec = CONTROLS.iter().fold(
        CommandSpec::new("develop.film.set", "Adjust Film", "Changes one or more film controls in a single undo step. Print controls apply only with paper selected."),
        |spec, control| {
            let (id, min, max) = FilmLook::RANGES[control.range];
            spec.param(ParamSpec::optional(id, ParamKind::Number { min: min.into(), max: max.into() }, control.label))
        },
    )
    .param(ParamSpec::optional(
        "slide_view_gain",
        ParamKind::Bool,
        "Brightens a scanned slide as a slide scanner does, so its highlights keep their colour.",
    ))
    .param(ParamSpec::optional(
        "grey_referenced_couplers",
        ParamKind::Bool,
        "Develops a colour slide film with grey-referenced couplers: its layers hold each other back by how far their exposures differ, with a strength that follows the film's dyes, and greys stay on the published curves. On for new looks.",
    ))
    .param(ParamSpec::optional(
        "live",
        ParamKind::Bool,
        "Shows the values on the photo without an undo step, as while dragging a slider. The next call without it records the step.",
    ));
    registry.register(
        spec,
        when(app, editing),
        on_editor(editor, |editor, params| {
            let mut look = current(editor).ok_or("Choose a film stock first.")?;
            for control in CONTROLS {
                if let Some(value) = params.number(FilmLook::RANGES[control.range].0) {
                    if control.print && look.paper.is_none() {
                        return Err("Choose a paper to change print controls.".to_owned());
                    }
                    if control.is_filtration() {
                        look.print_grade = None;
                    }
                    *(control.value)(&mut look) = value as f32;
                }
            }
            let slide_view_gain = params.bool("slide_view_gain");
            let grey_referenced = params.bool("grey_referenced_couplers");
            if let Some(on) = slide_view_gain {
                look.slide_view_gain = on;
            }
            if let Some(on) = grey_referenced {
                look.grey_referenced_couplers = on;
            }
            if slide_view_gain.is_some() || grey_referenced.is_some() {
                look = film::matched(editor, look);
            }
            if params.bool("live").unwrap_or(false) {
                let look = look.sanitized().map_err(|error| error.to_string())?;
                editor.finish_crop();
                let change = editor.edits.borrow_mut().preview_film(Some(look));
                editor.apply(Ok(change));
                return Ok(());
            }
            change(editor, Some(look), "Adjust Film")
        }),
    );
}
