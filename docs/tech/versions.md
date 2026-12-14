### Versions inside one photo (#320, step 1)

A photo can have several named looks of the same original, one of them
current ([the proposal's model B](https://github.com/tkjaer/photo-workflow-lab/issues/320)).

- **What is shared and what is not.** The file, its sidecars, the camera
  metadata, the culling (flag, stars, colour label) and the description
  (keywords, title, caption) stay on the photo. A version owns its develop
  settings and history, its thumbnail and previews, its places in
  collections and its Lightroom develop reports.
- **Schema: library v17.** A `versions (id, photo_id, name, position,
  created_unix_ms)` table, cascading on photo deletion, and
  `photos.current_version`. `develop_state`, `develop_history`,
  `preview_cache`, `collection_photos` and `lightroom_develop` are rebuilt
  keyed on `version_id`, with their other columns unchanged.
  `current_version` has no foreign key (the photo and its versions would
  point at each other, and SQLite cannot drop such a column); the catalog
  calls keep it pointing at one of the photo's versions.
- **The migration keeps every id.** Each photo gets one version named
  "Original" whose id is the photo's id, so every saved edit, history
  step, thumbnail, collection place and Lightroom row keeps its key. The
  rows are copied as they are; the migration counts them before and after
  each rebuild and checks that every photo has exactly one version and a
  current one, and the runner's `foreign_key_check` and the `VACUUM INTO`
  backup taken before migrating still apply.
- **New photos.** A trigger on `photos` adds the Original version and sets
  `current_version` for each new row, so scans, Open Files and Lightroom
  imports need no change. Relink's undo puts back photo rows with
  `current_version` already set, which skips the trigger, and restores the
  versions from its snapshot.
- **Photo calls act on the current version.** Every existing call that
  takes a `PhotoId` for a look (load and save settings, group edits,
  thumbnails and previews, Lightroom develop reports, smart collection
  rules) works on the photo's current version. `load_version` and
  `save_version` take a `VersionId`. A multi-photo step (`GroupMember`,
  also a Lightroom import's develop step) records the version it wrote
  to, and its undo and redo act on exactly that version even after
  another has become current; step numbers are per version, so the
  version is what tells one version's step 1 from another's. A version
  deleted since is left alone.
- **The versions API** in `catalog_sqlite::versions`: `versions`,
  `version`, `current_version`, `create_version` (copies the source's
  settings with one history step "Created from …", goes last and becomes
  current; the default name is the first free "Version N"),
  `rename_version`, `make_current`, `reorder_versions`, `delete_version`
  and the undo calls. Each change returns what its undo needs: the old
  name, the previous current version, the previous order, or for a
  delete a `DeletedVersion` snapshot of its rows. Names are trimmed,
  NFC-normalised, at most 255 bytes and unique within the photo, compared
  as collection names are. The last version cannot be deleted; deleting
  the current one makes the next one current. Deleting a version never
  touches the file. Cache keys do not include the version (a fresh
  version renders the same preview as its source, under the same key),
  so only the preview files no other version uses are handed back for
  the caller to remove; they are not restored by undo.
- **Collections (decision 3).** Adding a photo to a collection adds its
  current version, and that version stays in the collection when another
  version becomes current. A photo that already has a version in the
  collection is not added again; removing a photo removes all its
  versions. Counts count photos.
- **`{version}` in export names (decision 4).** `NamingFacts::version`
  carries the version's name. It prints nothing for "Original" (or when
  unknown), and a `-` written directly before the token goes too, so
  `{original}-{version}` gives `DSCF1234.jpg` and `DSCF1234-B&W.jpg`.
  Other names are sanitised like every token.

### Develop, Export and Compare (#320, step 2)

- Develop pins a `VersionId` for loading and saving edits. Opening a file
  by path or opening from the grid chooses the current version. Opening
  an exact version does not move that current pointer. The header names
  the open version.
- Compare and the Develop pool distinguish requests by version as well
  as file. Both panes can show the same original, even if their versions
  have identical edits. Stand-ins also use version identity, while the
  files on disk retain their content keys. A non-current version can
  reuse its stored preview or a developed thumbnail that matches its
  committed edits without taking over the grid thumbnail.
- Export uses the open look in Develop, or the current look in the grid.
  `pwl render` and `pwl export` can read current looks with `--catalog`
  without writing to the catalog.
- Library undo records create, rename, make current and delete as
  `Versions` steps. Undoing a delete restores the exact settings, history
  and collection places. Cache files no other version uses are removed
  on delete and may be regenerated after undo.
- `library.versions.*` exposes the same actions over the control channel.
  `ui.inspect` reports `version_name`; `control-demo --only versions`
  walks through editing, naming an export and comparing versions.

The Library grid still shows only the current look. Showing the stack and
selecting exact versions in collections come in the next Library step.

### Lightroom copies (step 4)

The dry run groups Lightroom's `masterImage` references before matching
files. Only the master is matched, so root remaps and offline imports
apply to all its copies. The master supplies culling and descriptive
fields; the union of its keywords and the copies' is passed to the usual
metadata conflict policy. The report lists each copy's differing culling
and keywords. The master's develop settings target the Original
version where it still exists, never an imported copy. The master link
and reference preview still describe the master; ΔE is measured only
against master previews.

Each matched copy gets a version at the end of the stack without
changing the current version. Its version id is derived from the local
photo id, the Lightroom catalog's identity (canonical path if absent)
and the copy's global image id (local image id if absent). This makes
re-import independent of the copy name, with no new schema. The name
defaults to "Copy 1" and gains a suffix if already taken. Re-import keeps
existing version names; the report lists a differing Lightroom name.
Master collection memberships are deduplicated against local versions
of the photo, excluding imported copies from that check. Develop
settings and reports go to that exact version, and collection memberships
use its version id even when the master belongs to the same collection.
Undo and redo use those ids too, including when a different version has
since become current. No settings schema or process version changes.
