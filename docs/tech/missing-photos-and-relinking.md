### Missing photos and relinking (#227, step 4)

[The design's relinking](../design/folders-and-volumes.md#missing-photos-and-relinking) in three
layers. Relinking repoints a photo row (folder, name, identity,
fingerprint) and keeps its id, so culling, develop settings, metadata,
keywords, collection memberships and the thumbnail cache follow without
being touched. Nothing on disk is changed.

- **Schema: library v11.** An index on `photos(file_name, byte_size)` and
  `move_candidates (missing_photo_id, found_photo_id, detected_unix_ms,
  dismissed_unix_ms)`, both cascading on photo deletion.
- **Detection, in the scan's transaction.** When a scan applies indexed
  photos, `detect_found` looks for missing photos with the same name and
  size (the index), the same fingerprint, and the same capture time when
  both are known, and records a candidate if the found photo is online
  and has no work of its own (culling, settings, metadata edits,
  keywords, collections). `detect_missing` does the same from the other
  side when a scan marks photos missing. Either order of scans finds the
  pair: the NAS first, then the local folder, or the reverse. Nothing is
  relinked: decision 3 asks every time.
- **Proposals.** `Library::move_proposals` groups the live, undismissed
  candidates by folder pair after stripping the trailing folders both
  paths share (`Pictures/2024/Rome` → `2024/Rome` is the pair `Pictures`
  → `` on the two volumes), and names each group by the common folder of
  its photos. The desktop lifts a group to the parents while they are
  named alike and wholly missing, so a moved year is one question, not
  one per trip. `dismiss_moves` stamps `dismissed_unix_ms`.
- **Several twins.** A photo can have more than one candidate, e.g. a
  stray copy in another registered folder, made while the original was
  still there. Each missing photo takes the twin whose folder holds the
  most of its old folder's missing photos, then the one keeping the most
  trailing folder names, then the newer row, then path order. So one
  stray copy does not split or misdirect a folder's move. The other
  twins' folders are the proposal's `alternatives` (folder and photo
  count). The banner mentions them and Review…'s To list offers them;
  choosing one re-plans to that folder. Twins that existed while the
  original was present are ranked, not excluded: a rescan of the local
  folder between the NAS scan and the Trash would otherwise hide the
  real destination.
- **The plan (`library_index::plan_relink`).** A dry run over the
  subjects (the missing folder's or the selected photos' rows) and a
  listing of the destination:
  - the same relative path, else a unique name below it;
  - then size, fingerprint (read only when the destination's row has
    none) and capture time compared;
  - giving found, found by name, differs (with why), not found, and the
    destination rows that would merge or conflict.
  A destination row with no work merges away. One with work is a
  conflict, left alone by default; the sheet's checkbox keeps the older
  photo's work instead. The plan runs on a `relink-plan` thread with its
  own `Library` connection, reports progress every 200 ms, and is
  cancelled by a newer one.
- **Applying.** `Library::relink` runs in one transaction on a
  `relink-apply` thread:
  - it deletes merge rows;
  - repoints the targets;
  - removes registered roots that were missing and are now empty;
  - registers the destination's common folder unless it is inside a
    registered one.
  It returns a `RelinkRecord` with every old value. `undo_relink`
  restores them, merged rows included, and `LibraryStep::Relink` holds
  the record (in an `Rc<RefCell>`, as redo produces a new one). Undo and
  redo run on the UI thread.
- **Remove from Archive….** `removal_summary` counts what is lost;
  `remove_photos` deletes the photos and the registered roots at or below
  a removed folder or volume, and returns everything it deleted.
  `restore_removed` puts it back. A restored photo counts as seen by the
  latest scan, so a scan that listed its folder while the file was away
  does not mark it missing. The next scan checks it again. A walk can list
  a file just before Move to Trash moves it and register it after its photo
  is removed; it then drops the new row it just made, because the file is
  gone (`forget_vanished`). A photo a scan registered again while its file
  was still in place stays, and Undo reports that one as a conflict. The snapshot lives in the
  `LibraryStep::Remove` undo step for the session. The app removes with
  `remove_photos_keeping_files_out` (#316): each removed photo outside a
  removed root gets a file-level `import_excluded` row (`subtree = 0`,
  `excluded = 1`, `origin = 'removal'`, library v15), so the next sync
  does not register the file again; the rows it replaced are in
  `RemovedPhotos` and undo puts them back. Adding or opening the folder
  again (`include_left_out`) lifts only `origin = 'import'` rows, and
  removing a registered folder keeps a removal's rows, so the files come
  back only through undo or when Import checks them (an Import listing
  them unchecked keeps the row's origin).
  `restore_removed` returns `Restored`, with the file names of photos
  that could not come back because another photo is registered at their
  place; undo's status line names them.
- **Photo removal and deletion (#316, #372).** The review shows cached
  thumbnails and the file actions available for each photo:
  - `library_index::Trash` is the seam: `SystemTrash` (macOS
    `NSFileManager trashItemAtURL:resultingItemURL:error:`; Cocoa error
    3328 means no Trash; 642 means read-only) in the app; `FolderTrash`, a
    folder, in ui_check and the control demo (`LYSARKIV_TRASH_DIR`,
    honoured only with `--control`); `NoTrash` by default under
    test mode. A failed Trash move never permanently deletes a file.
  - `ShareTrash` uses `.lysarkiv-deleted/<batch>/<relative path>` when a writable
    share has no Trash. It never copies files to another volume. The archive
    keeps the held file identities and removed rows for **Put Back** after
    restart. Each same-share move is recorded before it starts. On restart,
    Lysarkiv puts back files from interrupted moves rather than treating them as
    deleted. It handles each file on its own: a file missing from the
    holding folder needs nothing. If the recorded file is still at its
    original path, the move never happened: Lysarkiv removes only its own
    leftover in the holding folder (a second hard link to the same file, or
    the empty file that reserved the name, when its `.reserve` marker names
    it) and keeps the photo. Any other file there is left alone. A file that
    cannot go back (its name is taken, or it changed) becomes a normal held
    record, with the photo removed from the archive only if its original is
    held. The interrupted record is always cleared, and **Empty Deleted
    Photos…** still opens, listing those files and why. **Empty Deleted
    Photos…** deletes only the reviewed, tracked files after confirmation;
    there is no automatic cleanup.
  - `photo_files` gives a photo's companions: its XMP sidecars and, for a
    RAW, a same-stem JPEG, unless another registered photo keeps that stem.
    `trash_photos` checks each original is still a regular file of the
    recorded size and moves the originals first, then the companions
    (worked out again once the originals have moved, so a shared one
    stays with a photo that stays).
  - Only the photos whose originals moved leave the archive, through
    `remove_photos`; offline, missing or Trash-less photos stay and the
    dialog then offers Remove from Archive for them. If the archive step
    fails, the files are put back.
  - `LibraryStep::Trash` holds the trashed URLs (with each file's size,
    mtime, device and inode) and the removal snapshot. Undo moves each
    original back (if the same file is still in the Trash and its name is
    free; the same file already back, after Finder's Put Back or an undo
    whose archive half failed, counts as back) and restores just those
    photos with `RemovedPhotos::only`; what could not come back is in the
    status line. Undo and Deleted Photos mark verified returned originals
    online, even if a scan marked them missing between the file move and
    the archive removal. Redo moves them to the Trash again. Move to Trash
    removes with `remove_photos` (no exclusion: the files are gone).
  - From `BACKGROUND_FROM` (24) files, the moves and an undo's moves back
    run on a `library-trash` thread; `drain_trash` shows "k of N files"
    in the status line and, when they are done, applies the archive
    change and records the step on the UI thread. A Move to Trash or its
    redo there is recorded (or redone) only then, so a step recorded while
    the files move (`record` truncates at the cursor) comes before it, as
    its archive change does: undo brings the photos back first, then takes
    that step back (`now_done` records the redo anew when that step
    dropped it). An undo there moves the cursor when it starts, so a step
    recorded meanwhile drops it like any redo branch; if its archive half
    fails, `now_done` makes the step done again. A redo whose undo brought
    nothing back (the Trash was emptied), or that moved nothing, still
    passes the cursor, with a note. `SystemTrash` wraps each call in an autorelease pool.
    Undo, redo and removals refuse while files move, and `is_idle` waits
    for them. The photos moving are not developable (`trash_blocker`, the
    sequence), and `browse::Shown` moves the Loupe off them when the job
    starts (also after an undo or redo that removed its photo).
  - Delete Rejected acts on every rejected photo of the source, before the
    filter, as Lightroom does; the dialog says how many the filter hides.
  - **Delete Permanently…** is separate from Move to Trash. It verifies
    reviewed file identities, skips shared originals and reports which
    files were deleted or kept. Permanent deletion marks the removed photo
    IDs so earlier undo snapshots cannot restore their rows.
  - `library.photos.remove` (`mode`, `rejected`, `ids`, `answer`) runs it;
    `ui.inspect`'s `library.remove_photos` reports the dialog.
- **UI.** `ui/relink.slint`:
  - `RelinkSheet` (Esc cancels, Return confirms) shows From, To, the
    plan's rows, the conflict choice and the note.
  - `MoveBanner` sits above the grid.
  - `LocateLine` is in the Info panel for a missing photo.

  `Source::Missing` is ARCHIVE's Missing Photos (shown while any photo is
  missing). Folder rows with missing photos get Find Missing Folder…, and
  every place row gets Remove from Archive…. The status line adds *N
  moves to review*.
- **Commands and inspection.**
  - `library.relink.folder` (`folder`, `to`, `apply`) and
    `library.relink.photos` (`to`, `apply`). Without `to`, they ask with
    a folder picker.
  - `library.relink.review` (`index`, optional `destination`, an index
    into the To list) and `library.relink.dismiss` (`index`).
  - `library.relink.confirm`, `library.relink.cancel` and
    `library.relink.conflicts` (`keep`).
  - `library.folder.remove` (`folder`, `volume`, `missing` or the
    selection; `confirm`).

  `apply: true` confirms once the plan is ready, for scripts.
  `ui.inspect`'s `library` gains:
  - `missing`;
  - `move_candidates` (`from`, `to`, `from_path`, `to_path`, `photos`,
    `alternatives`);
  - `relink` (`open`, `phase`, the plan's counts, `destinations`,
    `chosen`, `differs`,
    `keep_older`, `merges`, `confirm`, `plan_ms`, `elapsed_ms`, `error`);
  - `last_relink` (`relinked`, `merged`, `skipped`, `catalogued`, `ms`);
  - `removal` while the Remove dialog is open.

  The control demo's relink step mounts a disk image under /Volumes as the
  share. Its photos are content-unique copies, so files registered by
  earlier steps are not twins, plus one deliberate stray copy that must be
  offered and not proposed.
- **Cost.** Measured on an M-series laptop under heavy load (release),
  10,000 missing photos:

  | Operation | Time |
  | --- | --- |
  | Plan, fingerprints read from 10,000 files | 1,272 ms |
  | Plan, destination already registered | 24 ms |
  | Archive: proposals | ~50 ms |
  | Archive: subjects and destination rows | ~50 ms |
  | `relink` | 1.3–1.5 s |
  | `undo_relink` | ~1.0 s |

  The plan and the apply run off the UI thread. Rerun with `cargo test
  --release -p library-index --test relink_plan -- --ignored
  --nocapture` and `-p catalog-sqlite --test relink`.
