//! Offline previews (#227, step 3): `library.previews.*`, the commands
//! behind Archive ▸ Offline Previews…, Settings ▸ Previews (#441) and the
//! Available Offline / Not Offline marks on FOLDERS, COLLECTIONS and sets.

use std::path::Path;

use catalog_sqlite::{
    LocalPreviews, OfflineMark, PreviewPolicy, PreviewRules, PreviewScope, ThumbnailKeeping,
    UNLIMITED_PREVIEW_BUDGET, VolumeId,
};

use slint::ComponentHandle;

use super::library::{Context, always};
use super::{CommandSpec, ParamKind, ParamSpec, Params, Registry};
use crate::library::Place;

fn id_param(name: &str, doc: &str) -> ParamSpec {
    ParamSpec::optional(
        name,
        ParamKind::Integer {
            min: 1,
            max: i64::MAX,
        },
        doc,
    )
}

pub(super) fn register(registry: &Registry, context: &Context) {
    registry.register(
        CommandSpec::new(
            "library.previews.show",
            "Previews…",
            "Shows Archive ▸ Previews…: the disk all saved previews use, each network or \
             external volume's policy, what it keeps and what each choice would cost, the \
             budget for viewed previews and Free Space Now.",
        )
        .menu("Archive"),
        context.when(always),
        context.run(|_, library, _, _| library.borrow_mut().show_offline_previews()),
    );

    // Render Previews for This Folder (#526).
    registry.register(
        CommandSpec::new(
            "library.previews.render_folder",
            "Render Previews for This Folder",
            "Makes the missing and stale saved previews of every photo in a folder (`folder`, \
             a path; the source's without it, with its subfolders when Include Subfolders is \
             on), whatever the drive's policy, in the background. Each is the photo's look \
             with its edits, at the screen's size. A bar along the bottom of the window shows \
             how far it is, with Stop.",
        )
        .menu("Archive")
        .param(ParamSpec::optional(
            "folder",
            ParamKind::Text,
            "The folder's path.",
        ))
        .param(ParamSpec::optional(
            "subfolders",
            ParamKind::Bool,
            "With `folder`: its subfolders' photos too.",
        )),
        context.when(|app| app.global::<crate::LibraryState>().get_place_source()),
        context.run(|_, library, _, params| {
            let folder = params.text("folder").map(Path::new);
            let subfolders = params.bool("subfolders").unwrap_or(false);
            library
                .borrow_mut()
                .render_folder_previews(folder.map(|folder| (folder, subfolders)))
        }),
    );

    registry.register(
        CommandSpec::new(
            "library.previews.render_stop",
            "Stop Rendering Previews",
            "Stops Render Previews for This Folder. The previews it made stay.",
        ),
        context.when(|app| {
            app.global::<crate::OfflinePreviewsState>()
                .get_render_running()
        }),
        context.run(|_, library, _, _| library.borrow_mut().stop_folder_previews()),
    );

    registry.register(
        CommandSpec::new(
            "library.previews.render_dismiss",
            "Dismiss",
            "Hides the bar of Render Previews for This Folder once it has ended.",
        ),
        context.when(|app| {
            let state = app.global::<crate::OfflinePreviewsState>();
            state.get_render_visible() && !state.get_render_running()
        }),
        context.run(|_, library, _, _| library.borrow_mut().dismiss_folder_previews()),
    );

    registry.register(
        CommandSpec::new(
            "library.previews.policy",
            "Offline Previews Policy",
            "Sets which photos on a network or external volume (`volume`; the source's without \
             it) keep a 2048 px offline preview: `none` (thumbnails only), `viewed` (photos \
             shown large, within the budget), `selected` (as viewed, plus the photos the \
             rules pick) or `all`. The rules for Selected: `picked`, `rating` (at least; 0 \
             turns it off), `months` (captured in the last; 0 turns it off) and `collection` \
             (in any collection). Rules not given stay as they are. The background pass \
             makes or frees previews at low priority.",
        )
        .param(ParamSpec::required(
            "policy",
            ParamKind::choice(&["none", "viewed", "selected", "all"]),
            "The policy.",
        ))
        .param(id_param("volume", "The volume's id."))
        .param(ParamSpec::optional(
            "picked",
            ParamKind::Bool,
            "Selected keeps picked photos.",
        ))
        .param(ParamSpec::optional(
            "rating",
            ParamKind::Integer { min: 0, max: 5 },
            "Selected keeps photos rated at least this; 0 for off.",
        ))
        .param(ParamSpec::optional(
            "months",
            ParamKind::Integer { min: 0, max: 600 },
            "Selected keeps photos captured in the last this many months; 0 for off.",
        ))
        .param(ParamSpec::optional(
            "collection",
            ParamKind::Bool,
            "Selected keeps photos in any collection.",
        )),
        context.when(always),
        context.run(|app, library, _, params| {
            let policy = params
                .text("policy")
                .and_then(PreviewPolicy::parse)
                .ok_or("`policy` is none, viewed, selected or all")?;
            let volume = volume_of(&library.borrow(), params)?;
            let rules = rules_from(library.borrow().preview_rules(volume), params);
            let outcome = library
                .borrow_mut()
                .set_preview_policy(volume, policy, rules);
            super::collections::finish(app, library, outcome)
        }),
    );

    registry.register(
        CommandSpec::new(
            "library.previews.budget",
            "Space for Previews",
            "Sets how much disk stored previews that are not pinned may take, every drive's \
             and this Mac's together: `gb` (20 by default, 1 at least) or `unlimited`. The \
             least recently shown go first; none is evicted while its volume is offline.",
        )
        .param(ParamSpec::optional(
            "gb",
            ParamKind::Number {
                min: 1.0,
                max: 1_000_000.0,
            },
            "The budget in GB.",
        ))
        .param(ParamSpec::optional(
            "unlimited",
            ParamKind::Bool,
            "true for no limit; false sets `gb`, or 20 GB without it.",
        )),
        context.when(always),
        context.run(|app, library, _, params| {
            let bytes = match (params.bool("unlimited"), params.number("gb")) {
                (Some(true), _) => UNLIMITED_PREVIEW_BUDGET,
                (_, Some(gb)) => (gb * 1e9).round() as u64,
                (Some(false), None) => catalog_sqlite::DEFAULT_PREVIEW_BUDGET,
                (None, None) => return Err("give `gb` or `unlimited`".to_owned()),
            };
            let outcome = library.borrow_mut().set_preview_budget(bytes);
            super::collections::finish(app, library, outcome)
        }),
    );

    registry.register(
        CommandSpec::new(
            "library.previews.local",
            "Store Previews for Photos on This Mac",
            "Which photos on this Mac's own disks keep a stored 2048 px preview (Settings ▸ \
             Previews): `off`, `viewed` (photos shown large; the default) or `all` (made in \
             the background while the space for previews has room). They count against the \
             space for previews.",
        )
        .param(ParamSpec::required(
            "store",
            ParamKind::choice(&["off", "viewed", "all"]),
            "Which photos.",
        )),
        context.when(always),
        context.run(|app, library, _, params| {
            let local = params
                .text("store")
                .and_then(LocalPreviews::parse)
                .ok_or("`store` is off, viewed or all")?;
            let outcome = library.borrow_mut().set_local_previews(local);
            super::collections::finish(app, library, outcome)
        }),
    );

    registry.register(
        CommandSpec::new(
            "library.previews.clear",
            "Clear Previews",
            "Deletes every stored preview that is not pinned for offline use, this Mac's and \
             every drive's (Settings ▸ Previews ▸ Clear Previews…).",
        ),
        context.when(always),
        context.run(|app, library, _, _| {
            let outcome = library.borrow_mut().clear_previews();
            super::collections::finish(app, library, outcome)
        }),
    );

    registry.register(
        CommandSpec::new(
            "library.previews.offline",
            "Available Offline",
            "Marks a folder (`folder`, a path), a volume (`volume`) or a collection or set \
             (`collection`) Available Offline (`mark` pin), Not Offline (exclude; folders \
             and volumes only) or neither (inherit). A collection or set marked Available \
             Offline wins over Not Offline on a folder.",
        )
        .param(ParamSpec::required(
            "mark",
            ParamKind::choice(&["pin", "exclude", "inherit"]),
            "The mark.",
        ))
        .param(ParamSpec::optional(
            "folder",
            ParamKind::Text,
            "The folder's path.",
        ))
        .param(id_param("volume", "The volume's id."))
        .param(id_param("collection", "The collection or set.")),
        context.when(always),
        context.run(|app, library, _, params| {
            let mark = match params.text("mark") {
                Some("pin") => Some(OfflineMark::Pin),
                Some("exclude") => Some(OfflineMark::Exclude),
                Some("inherit") => None,
                _ => return Err("`mark` is pin, exclude or inherit".to_owned()),
            };
            let outcome = if let Some(id) = params.integer("collection") {
                if mark == Some(OfflineMark::Exclude) {
                    return Err("collections are Available Offline or not marked".to_owned());
                }
                let id = library.borrow().known_collection(id)?;
                library
                    .borrow_mut()
                    .set_collection_offline(id, mark.is_some())
            } else {
                let place = library.borrow().place_for(
                    params.text("folder").map(Path::new),
                    params.integer("volume").map(VolumeId::from_catalog),
                )?;
                library.borrow_mut().set_place_offline(&place, mark)
            };
            super::collections::finish(app, library, outcome)
        }),
    );

    registry.register(
        CommandSpec::new(
            "library.previews.discard",
            "Discard Offline Previews",
            "Discards the offline previews of a folder (`folder`), a volume (`volume`) or a \
             collection or set (`collection`); the source's without any. Pinned ones are \
             made again in the background while the volume is online.",
        )
        .param(ParamSpec::optional(
            "folder",
            ParamKind::Text,
            "The folder's path.",
        ))
        .param(id_param("volume", "The volume's id."))
        .param(id_param("collection", "The collection or set.")),
        context.when(always),
        context.run(|app, library, _, params| {
            let scope = match params.integer("collection") {
                Some(id) => PreviewScope::Collection(library.borrow().known_collection(id)?),
                None => match library.borrow().place_for(
                    params.text("folder").map(Path::new),
                    params.integer("volume").map(VolumeId::from_catalog),
                )? {
                    Place::Volume(volume) => PreviewScope::Volume(volume),
                    Place::Folder(volume, relative) => PreviewScope::Folder(volume, relative),
                },
            };
            let outcome = library.borrow_mut().discard_previews(scope);
            super::collections::finish(app, library, outcome)
        }),
    );

    registry.register(
        CommandSpec::new(
            "library.previews.free",
            "Free Space Now",
            "Evicts viewed offline previews down to the budget now, offline volumes' \
             included (they are otherwise kept until their volume is back).",
        ),
        context.when(always),
        context.run(|app, library, _, _| {
            let outcome = library.borrow_mut().free_preview_space();
            super::collections::finish(app, library, outcome)
        }),
    );

    registry.register(
        CommandSpec::new(
            "library.previews.thumbnails",
            "Keep Thumbnails Offline",
            "Where thumbnails of photos on network and external volumes are kept: `durable` \
             (with the offline previews, never purged by macOS; the default) or `cache`.",
        )
        .param(ParamSpec::required(
            "keep",
            ParamKind::choice(&["durable", "cache"]),
            "Where.",
        )),
        context.when(always),
        context.run(|app, library, _, params| {
            let keeping = params
                .text("keep")
                .and_then(ThumbnailKeeping::parse)
                .ok_or("`keep` is durable or cache")?;
            let outcome = library.borrow_mut().set_thumbnail_keeping(keeping);
            super::collections::finish(app, library, outcome)
        }),
    );
}

/// The volume `params` names, or the source's.
fn volume_of(
    library: &crate::library::LibraryController,
    params: &Params,
) -> Result<VolumeId, String> {
    if let Some(id) = params.integer("volume") {
        return Ok(VolumeId::from_catalog(id));
    }
    Ok(crate::library::LibraryController::place_volume(
        &library.place_for(None, None)?,
    ))
}

/// `current` with the rules `params` give; `None` when it gives none.
fn rules_from(current: PreviewRules, params: &Params) -> Option<PreviewRules> {
    let mut rules = current;
    let mut given = false;
    if let Some(picked) = params.bool("picked") {
        rules.picked = picked;
        given = true;
    }
    if let Some(rating) = params.integer("rating") {
        rules.min_rating = u8::try_from(rating).ok().filter(|rating| *rating > 0);
        given = true;
    }
    if let Some(months) = params.integer("months") {
        rules.recent_months = u32::try_from(months).ok().filter(|months| *months > 0);
        given = true;
    }
    if let Some(collection) = params.bool("collection") {
        rules.in_collection = collection;
        given = true;
    }
    given.then_some(rules)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rules_not_given_stay_as_they_are() {
        let current = PreviewRules {
            picked: true,
            min_rating: Some(4),
            recent_months: None,
            in_collection: false,
        };
        assert_eq!(rules_from(current, &Params::from_object(json!({}))), None);
        let changed = rules_from(
            current,
            &Params::from_object(json!({"picked": false, "months": 12})),
        )
        .unwrap();
        assert!(!changed.picked);
        assert_eq!(changed.min_rating, Some(4));
        assert_eq!(changed.recent_months, Some(12));
        let off = rules_from(current, &Params::from_object(json!({"rating": 0}))).unwrap();
        assert_eq!(off.min_rating, None);
    }
}
