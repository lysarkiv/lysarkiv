//! The photos' files (#385): Photo ▸ Copy File Path, Copy File Name and
//! Show in Finder. They apply to the photos the culling keys do: the grid
//! selection, the active photo of a survey, the active side of a
//! comparison, or the photo in the Loupe or Develop (a file opened outside
//! the catalog too). A right-click on a photo offers them with the Photo
//! menu's other commands.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use catalog_sqlite::PhotoId;

use super::collections::{b_photos, finish};
use super::library::{Context, in_grid};
use super::{CommandSpec, Registry};
use crate::library::LibraryController;
use crate::{AppWindow, Editor};

pub(super) fn register(registry: &Registry, context: &Context) {
    let has_files = {
        let (app, library, editor) = (
            context.app.clone(),
            Rc::downgrade(&context.library),
            context.editor.clone(),
        );
        move || match (app.upgrade(), library.upgrade(), editor.upgrade()) {
            // Not while a Library action holds the controller.
            (Some(app), Some(library), Some(editor)) if library.try_borrow().is_ok() => {
                !files(&app, &library, &editor).is_empty()
            }
            _ => false,
        }
    };
    let has_files = Rc::new(has_files);
    let copies = [
        (
            "photo.copy_path",
            "Copy File Path",
            "Copies the full path of each photo's file to the clipboard, one per line.",
        ),
        (
            "photo.copy_name",
            "Copy File Name",
            "Copies the file name of each photo to the clipboard, one per line.",
        ),
    ];
    for (id, label, doc) in copies {
        let enabled = Rc::clone(&has_files);
        registry.register(
            CommandSpec::new(id, label, doc).menu("Photo"),
            move || enabled(),
            context.run(move |app, library, editor, _| {
                let files = files(app, library, editor);
                let lines: Vec<String> = files
                    .iter()
                    .map(|path| {
                        if id == "photo.copy_path" {
                            path.display().to_string()
                        } else {
                            file_name(path)
                        }
                    })
                    .collect();
                if lines.is_empty() {
                    return finish(app, library, Err("no photo selected".to_owned()));
                }
                crate::clipboard::set_text(app, &lines.join("\n"));
                let what = if id == "photo.copy_path" {
                    "path"
                } else {
                    "name"
                };
                let message = match lines.len() {
                    1 => format!("Copied the file {what}"),
                    count => format!("Copied {count} file {what}s"),
                };
                finish(app, library, Ok(message))
            }),
        );
    }
    let enabled = Rc::clone(&has_files);
    registry.register(
        CommandSpec::new(
            "photo.show_in_finder",
            "Show in Finder",
            "Shows each photo's file selected in a Finder window.",
        )
        .menu("Photo"),
        move || enabled(),
        context.run(|app, library, editor, _| {
            let shown = show_in_finder(&files(app, library, editor));
            finish(app, library, shown)
        }),
    );
}

/// The files of the photos the commands apply to, in their order.
fn files(app: &AppWindow, library: &RefCell<LibraryController>, editor: &Editor) -> Vec<PathBuf> {
    let photos = b_photos(app, library, editor);
    if photos.is_empty() && !in_grid(app) {
        return editor.photo().into_iter().collect();
    }
    photos
        .iter()
        .filter_map(|photo| path_of(library, editor, photo))
        .collect()
}

/// A photo's file: the Library's row, or the photo open in Develop or
/// compared with it when the Library does not list it.
fn path_of(
    library: &RefCell<LibraryController>,
    editor: &Editor,
    photo: &PhotoId,
) -> Option<PathBuf> {
    if let Some(row) = library.borrow().photo(photo) {
        return Some(row.path.clone());
    }
    if editor.edits.borrow().photo_id() == Some(photo) {
        return editor.photo();
    }
    if editor.candidate().as_ref() == Some(photo) {
        return editor.develop.candidate_path();
    }
    None
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Opens Finder with `paths` selected. `open` returns at once, so a share
/// that does not answer cannot hold up the app; the checks never open it.
fn show_in_finder(paths: &[PathBuf]) -> Result<String, String> {
    let Some(first) = paths.first() else {
        return Err("no photo selected".to_owned());
    };
    if crate::test_support::enabled() {
        return Ok(match paths.len() {
            1 => format!("Shown in Finder: {}", first.display()),
            count => format!("Shown in Finder: {count} files"),
        });
    }
    std::process::Command::new("/usr/bin/open")
        .arg("-R")
        .args(paths)
        .spawn()
        .map_err(|error| format!("could not open Finder: {error}"))?;
    Ok(String::new())
}
