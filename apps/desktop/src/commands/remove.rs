//! `library.photos.remove` (#316): Photo ▸ Delete Rejected Photos… and
//! Remove Photo…, and their dialog's answers.

use std::cell::RefCell;

use catalog_sqlite::PhotoId;
use slint::ComponentHandle;

use super::collections::{b_photos, finish};
use super::library::{Context, in_grid_view, in_loupe};
use super::{CommandSpec, ParamKind, ParamSpec, Registry};
use crate::library::LibraryController;
use crate::library::remove::{PhotosToRemove, RemoveMode};
use crate::{AppWindow, Editor, RemovePhotosState, browse};

pub(super) fn register(registry: &Registry, context: &Context) {
    registry.register(
        CommandSpec::new(
            "library.photos.remove",
            "Remove Photos…",
            "Removes photos from the catalog, or moves their files to the Trash: every rejected \
             photo of the grid's source, those the filter hides too (`rejected: true`, Delete \
             Rejected Photos…, ⌘⌫), the photos `ids`, or the selection (Remove Photo…, Delete). \
             Asks first, with Remove from Catalog the default, unless `mode` is given. Move to \
             Trash takes each photo's XMP sidecars and paired JPEG along, never deletes, and \
             leaves in the catalog the photos it could not move (no Trash on their volume, \
             offline), offering to remove them from the catalog. `answer` answers the open \
             dialog. One undo step, which moves the files back.",
        )
        .menu("Photo")
        .param(ParamSpec::optional(
            "mode",
            ParamKind::choice(&["catalog", "trash"]),
            "Remove without asking: from the catalog, or to the Trash.",
        ))
        .param(ParamSpec::optional(
            "rejected",
            ParamKind::Bool,
            "Every rejected photo of the source, shown or filtered out.",
        ))
        .param(ParamSpec::optional(
            "ids",
            ParamKind::TextList,
            "Photo ids in the grid's source; the selection without them.",
        ))
        .param(ParamSpec::optional(
            "answer",
            ParamKind::choice(&["catalog", "trash", "cancel"]),
            "The open dialog's answer.",
        )),
        context.when(|app| {
            app.global::<RemovePhotosState>().get_open() || in_grid_view(app) || in_loupe(app)
        }),
        context.run(|app, library, editor, params| {
            let current = Shown::before(app, library, editor);
            if let Some(answer) = params.text("answer") {
                let answered = library.borrow_mut().answer_photo_removal(answer);
                current.after(app, library, editor);
                return finish(app, library, answered);
            }
            let which = if params.bool("rejected").unwrap_or(false) {
                PhotosToRemove::Rejected
            } else if let Some(ids) = params.texts("ids") {
                PhotosToRemove::Photos(ids.into_iter().map(PhotoId::from_catalog).collect())
            } else {
                PhotosToRemove::Photos(b_photos(app, library, editor))
            };
            let Some(mode) = params.text("mode") else {
                let opened = library.borrow_mut().open_photo_removal(&which);
                return finish(app, library, opened.map(|()| String::new()));
            };
            let mode = RemoveMode::parse(mode)?;
            let photos = library.borrow().photos_for_removal(&which);
            let removed =
                photos.and_then(|photos| library.borrow_mut().remove_photos(&photos, mode));
            current.after(app, library, editor);
            finish(app, library, removed)
        }),
    );
}

/// The Loupe's photo and the sequence around it, so the Loupe can move on
/// when its photo is removed.
struct Shown {
    photo: Option<PhotoId>,
    sequence: Vec<PhotoId>,
}

impl Shown {
    fn before(app: &AppWindow, library: &RefCell<LibraryController>, editor: &Editor) -> Self {
        let photo = in_loupe(app)
            .then(|| editor.edits.borrow().photo_id().cloned())
            .flatten();
        let sequence = match photo {
            Some(_) => library
                .borrow()
                .sequence()
                .entries()
                .iter()
                .filter(|entry| entry.developable)
                .map(|entry| entry.id.clone())
                .collect(),
            None => Vec::new(),
        };
        Self { photo, sequence }
    }

    /// The next photo still there, else the one before, else the grid.
    fn after(self, app: &AppWindow, library: &RefCell<LibraryController>, editor: &Editor) {
        let Some(photo) = self.photo else {
            return;
        };
        if library.borrow().photo(&photo).is_some() {
            return;
        }
        let at = self
            .sequence
            .iter()
            .position(|id| *id == photo)
            .unwrap_or(0);
        let (before, after) = self.sequence.split_at(at);
        let next = after
            .iter()
            .chain(before.iter().rev())
            .find(|id| library.borrow().photo(id).is_some())
            .cloned();
        match next {
            Some(next) => browse::step_to(app, library, editor, &next),
            None => browse::show_grid(app, library),
        }
    }
}
