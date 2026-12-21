//! `library.photos.remove` (#316): Photo ▸ Delete Rejected Photos… and
//! Remove Photo…, and their dialog's answers.

use catalog_sqlite::PhotoId;
use slint::ComponentHandle;

use super::collections::{b_photos, finish};
use super::library::{Context, in_grid_view, in_loupe};
use super::{CommandSpec, ParamKind, ParamSpec, Registry};
use crate::RemovePhotosState;
use crate::browse::Shown;
use crate::library::remove::{PhotosToRemove, RemoveMode};

pub(super) fn register(registry: &Registry, context: &Context) {
    registry.register(
        CommandSpec::new(
            "library.photos.remove",
            "Remove Photos…",
            "Reviews photos before removing them: every rejected \
             photo of the grid's source, those the filter hides too (`rejected: true`, Delete \
             Rejected Photos…, ⌘⌫), the photos `ids`, or the selection (Remove Photo…, Delete). \
             Remove from Catalog is the default. Move to Trash also takes companions and uses \
             a holding folder on shares without Trash. Delete Permanently asks a second time \
             and cannot be undone. `mode` skips review only for catalog removal or Trash.",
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
            ParamKind::choice(&[
                "catalog",
                "trash",
                "cancel",
                "preview",
                "permanent",
                "back",
                "confirm-permanent",
            ]),
            "The open dialog's answer.",
        ))
        .param(ParamSpec::optional(
            "index",
            ParamKind::Integer {
                min: 0,
                max: i32::MAX as i64,
            },
            "Select this zero-based tile in the open review.",
        ))
        .param(ParamSpec::optional(
            "toggle",
            ParamKind::Bool,
            "Also change whether the selected tile is included.",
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
            if let Some(index) = params.integer("index") {
                let updated = library
                    .borrow_mut()
                    .review_removal_photo(index as usize, params.bool("toggle").unwrap_or(false));
                return finish(app, library, updated);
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
    registry.register(
        CommandSpec::new(
            "library.deleted_photos",
            "Empty Deleted Photos…",
            "Reviews deleted files held on shares. Put them back, or review and confirm permanently emptying them.",
        )
        .menu("Library")
        .param(ParamSpec::optional(
            "answer",
            ParamKind::choice(&["cancel", "restore", "empty", "back", "confirm-empty"]),
            "The open Deleted Photos dialog's answer.",
        )),
        context.when(|app| app.global::<RemovePhotosState>().get_open() || in_grid_view(app) || in_loupe(app)),
        context.run(|app, library, editor, params| {
            let current = Shown::before(app, library, editor);
            let outcome = library.borrow_mut().deleted_photos(params.text("answer"));
            current.after(app, library, editor);
            finish(app, library, outcome)
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.message.dismiss",
            "Dismiss Message",
            "Dismisses the header's message `index` (newest first, #411); it does not \
             come back this session.",
        )
        .param(ParamSpec::required(
            "index",
            ParamKind::Integer {
                min: 0,
                max: i32::MAX as i64,
            },
            "The zero-based message, newest first.",
        )),
        context.when(in_grid_view),
        context.run(|app, library, _editor, params| {
            let index = params.integer("index").unwrap_or_default();
            let dismissed = library
                .borrow_mut()
                .dismiss_message(usize::try_from(index).unwrap_or(usize::MAX));
            finish(app, library, dismissed)
        }),
    );
}
