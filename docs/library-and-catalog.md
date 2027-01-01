# Archive Direction

## Purpose

The application should make large, long-lived photo collections practical to browse, cull, organize, edit, and preserve.

A primary target is a photographer whose collection spans decades, terabytes of originals, multiple storage devices, and periods when some originals are offline. Archive operations should remain fast because browsing and filtering use indexed metadata and cached previews rather than repeatedly reading original RAW files.

<a name="library-model"></a>

## Archive model

An **archive** contains:

- stable asset identities;
- references to originals and sidecars;
- normalized metadata;
- ratings, flags, labels, and keywords;
- nondestructive edits and versions;
- stacks, collections, and saved searches;
- preview and cache references;
- storage-volume and file-availability state;
- migration, integrity, and transfer records.

Original images remain ordinary user-controlled files outside the archive database.

A single library should be able to span:

- decades of photographs;
- multiple folders and storage volumes;
- internal, external, network, and archival storage;
- originals that are temporarily offline;
- archive, preview, and original files stored on different devices.

Users should not need to split a collection merely because it is large or distributed across several disks.

## Multiple open libraries

The application may open multiple independent libraries in one workspace. A useful arrangement is:

```text
Workspace
├── Working Library
│   └── Recent shoots and active projects on fast storage
└── Archive Library
    └── Long-term collection on large or occasionally offline storage
```

Each library should retain its own:

- archive database;
- edit and migration state;
- collections and saved searches;
- cache index;
- backup and repair lifecycle;
- storage configuration.

Assets should be addressed using a library identity and stable asset UUID rather than a database row number. One unavailable or damaged library should not prevent other libraries from opening.

Initial multi-library support may offer separate browsing and transfer. Unified read-only searches across open libraries can follow once single-library querying and identity handling are reliable.

## Working → Archive workflow

Moving completed work into an archive is a core multi-library workflow:

1. Import a shoot into a smaller Working Library on fast storage.
2. Cull, tag, rate, group, and develop the images.
3. Select the completed shoot and choose **Archive selected photos…** or **Move to Library → Archive**.
4. Review which originals, sidecars, metadata, edits, versions, and relationships will transfer.
5. Choose whether to move archive data only, move originals and archive data, or copy everything.
6. Copy records and files into a temporary destination state.
7. Verify sizes and cryptographic checksums.
8. Commit the destination assets and relationships.
9. Remove source records and, when requested, source files only after destination verification.
10. Retain a recovery record until cleanup completes.

The operation should behave like a resumable migration, not an ordinary file-manager drag.

## Transfer operations

The underlying transfer system should support:

- **Copy to library**: create a complete destination asset while retaining the source.
- **Move to library**: verify the destination before removing source records or files.
- **Link/import from library**: archive the same original in another library without duplicating the file.
- **Merge libraries**: transfer a large set with duplicate and metadata-conflict handling.
- **Export transfer package**: create a portable package for transfer through offline storage.

Users should be able to choose independently whether to transfer:

- archive records only;
- originals and archive records;
- sidecars;
- previews that are expensive to regenerate;
- collection or album structure;
- edit history or only the current edit state.

## Data associated with an asset

A transfer may need to preserve:

- original RAW, JPEG, PNG, and related files;
- RAW+JPEG pair relationships;
- sidecars;
- file checksums and storage provenance;
- capture and import metadata;
- ratings, flags, labels, captions, and keywords;
- nondestructive edit settings and history;
- virtual copies or versions;
- stacks, bursts, brackets, and duplicate groups;
- custom metadata;
- collection membership where an equivalent destination exists;
- cached previews when retaining them is useful.

Collection membership, shared keyword vocabularies, and destination conflicts require an explicit mapping policy rather than silent data loss.

## Stable identity

Every library, asset, edit version, collection, and transfer should have a stable UUID.

Recommended identity behavior:

- preserve the asset UUID when moving an asset;
- generate a new asset UUID for an independent copy;
- retain a relationship to the source identity when useful for provenance or duplicate detection;
- identify query results as `(library_id, asset_id)`;
- avoid using mutable file paths as asset identity;
- record file checksums independently from archive identity.

## Failure-safe transfers

Cross-library moves cannot rely on one atomic database transaction, especially when files cross devices. Use a persistent transfer journal and explicit states such as:

```text
Planned
→ Copying
→ Verifying
→ Importing metadata
→ Destination committed
→ Source cleanup pending
→ Complete
```

A transfer should be resumable after application failure, restart, volume removal, network interruption, or a full destination disk.

Safety requirements:

- never delete source files before destination verification;
- make repeated execution idempotent where practical;
- detect and explain partial transfers;
- preserve enough information to resume or safely roll back;
- allow cleanup to be retried independently;
- never let an older or incomplete transfer overwrite newer destination edits;
- show a clear final summary of moved, copied, skipped, conflicted, and failed assets.

Import's Copy mode (#305) is the first copy built on these rules, without
a journal because nothing is ever deleted: each file is written to a
hidden temporary file, verified by reading it back (SHA-256), and only
then given a name that no other file holds; a byte-identical file already
there is kept, so importing again is idempotent; an interrupted copy's
temporary files are removed by the next import into that folder (another
process's only once they are an hour old); the folders written in are
flushed to disk before the import reports done or the card is ejected;
and the import bar ends with a summary of what was copied and what
failed. The read-back checks what the file system returns after a full
flush with the copy kept out of the system's cache; a drive's own cache
is beyond what an app can check. See
[technical direction](tech/importing-photos.md#importing-photos-305).

## Culling

The library should support fast, keyboard-oriented culling with:

- pick, reject, and unflag;
- star ratings;
- color labels;
- auto-advance after rating or flagging;
- compare and survey modes;
- persistent multi-selection;
- stacks for bursts, brackets, and related images;
- RAW+JPEG pairing;
- filters for unreviewed, picked, rejected, or unrated images.

Selection, rating, and filtering feedback should not wait for original-file access or image development.

## Metadata and tagging

The archive should normalize and browse relevant EXIF, IPTC, and XMP metadata, including:

- capture and import dates;
- filename, format, dimensions, and storage location;
- camera, lens, focal length, aperture, ISO, and shutter speed;
- title, caption, creator, and copyright;
- hierarchical keywords;
- GPS and location fields;
- ratings, flags, labels, and custom metadata;
- online, offline, missing, or changed file state.

Metadata write-back should be explicit and should detect conflicts between archive state, sidecars, and changed originals.

## Archive and XMP authority

The archive is authoritative for nondestructive edits and application-specific metadata.

XMP sidecar mirroring is optional and disabled by default. Users may enable automatic mirroring per library, enable it for selected locations, or invoke it manually for selected assets.

Mirroring must:

- run asynchronously;
- expose pending, synchronized, failed, and conflicted states;
- avoid modifying original RAW files;
- detect sidecars changed outside the application;
- never silently overwrite conflicting external changes;
- preserve unsupported application-specific state in the archive;
- support retrying interrupted or failed writes.

Library transfers use archive data as the complete source of truth and include existing or newly generated sidecars according to the selected transfer policy.

Portable descriptive metadata such as ratings, captions, copyright, and keywords may be mirrored through XMP, but an XMP sidecar should not be presented as a complete backup of application-specific edits, history, relationships, or archive state.

## The durable archive

`crates/catalog-sqlite` is the one durable archive: a single SQLite file holds
the photo library and every photo's nondestructive edits, keyed by the same
stable photo ids. It rewrites the schema proven by the `catalog-preview`
experiment (roots, scans, file identity, availability, previews, culling) and
the #38 develop component into one forward-migrated database. The experiment
code has since been removed. It is one library per archive for now; multiple open
libraries and `(library_id, asset_id)` addressing remain the policy above.

**Components and migrations.** Each component records its own schema version
in `catalog_components` (SQLite's `user_version` is left alone, so a spike
database keeps its own number):

| Component | Version | Tables |
|---|---:|---|
| `develop` | 1 | `photos` (id, canonical path), `develop_state`, `develop_history` |
| `library` | 9 | `library_roots`, `folders`, `scans`, the full `photos` row, `photo_metadata`, `preview_cache`; v2 adds the in-camera aspect to `photo_metadata`, v3 its read-only details (`details_json`), v4 the file's descriptive fields (`descriptive_json`) and `photo_descriptive_edits`, v5 the Lightroom import log (`lightroom_imports`) and per-photo links (`lightroom_links`), v6 the `reference` preview kind and `lightroom` origin, v7 `volumes` with folders, roots and photos filed as (volume, relative path), v8 `collections` and `collection_photos` with the Quick Collection, and the keyword tables (`keywords`, `photo_keywords`, `photos.keywords_origin`) and `lightroom_items`, created empty and filled by the Lightroom import from #228 step 4, v9 the keyword tree: every photo's effective keywords moved into `keywords` and `photo_keywords` |

Migrations are forward-only and run in order, each in one `BEGIN IMMEDIATE`
transaction that re-checks the version, so two processes opening an old
archive at once migrate it once. A component version newer than the build
supports is refused (`NewerSchema`), never downgraded. `library` v1 rebuilds
`photos` in place (create, copy, drop, rename, then `foreign_key_check`) so
every existing photo id, and therefore every saved setting and history entry,
is kept. An archive written by #38 opens unchanged in content. `library` v2
(#87) only adds `photo_metadata.aspect_width` and `aspect_height`, so opening
an archive never waits on originals. Photos stay indexed, with their culling,
edits, metadata and thumbnail; the indexer re-reads the aspect in the
background (see *Extractor versions* below). `library` v3 (#191) likewise
only adds the nullable `photo_metadata.details_json`. `library` v4 (#191,
phase 2) adds the nullable `photo_metadata.descriptive_json`, backfilled in
the same transaction from each photo's `details_json` (no original is read),
and the new table `photo_descriptive_edits`; existing photos keep everything
and simply have no edits. `library` v5 (#185) only adds the tables
`lightroom_imports` and `lightroom_links` (see *Lightroom catalog import*
below); no existing row changes. `library` v6 (#185, phase 2) rebuilds
`preview_cache` the same way as v1 rebuilt `photos`, so its checks also
allow the kind `reference` and the origin `lightroom`; every row is copied
unchanged and no other table refers to it. `library` v7 (#227,
`library_v7_volumes`) adds `volumes` and rebuilds `library_roots`,
`folders`, `scans` and `photos` so each folder and root is a volume plus a
relative path and each photo a folder plus a file name; every id is kept,
so culling, edits, metadata, previews and Lightroom links carry over. Paths
under `/Volumes/<name>` become a volume of that name (a network or unknown
one, matched to the real disk or share when it is next mounted); everything
else is filed under *This Mac*. A volume with no folder on disk at the
migration (an unmounted share) is **offline**, not missing; photos the last
completed scan of a mounted folder did not see become **missing**. A copy of
a real 102-photo v6 archive with a Lightroom import migrates in 42 ms, a
synthetic 100,000-photo one in 1.1 s. `library` v8 (#228) only adds
tables (and the defaulted `photos.keywords_origin`) on top of v7 and inserts
the Quick Collection; no existing row changes (see
[Collections and keywords](design/collections-and-keywords.md)). Collection
ids use `AUTOINCREMENT`, so an id is never reused after a delete and undo
can put a deleted collection back under its own id. A v6 archive runs both
migrations in order. `library` v9 (#228, step 2) moves every photo's
effective keywords (its archive edit's list if it has one, otherwise its
file's) into the keyword tree, at the place the file's hierarchical keywords
give (`Places|Denmark|Copenhagen`), or at the top level; a name that only
occurs as a leaf joins the one keyword of that name if there is exactly one.
Photos whose keywords were edited here are marked `keywords_origin =
'catalog'`; the others follow their file: a rescan that reads changed
keywords from the file replaces them, while archive-owned keywords are
never touched by a scan. The keywords leave `photo_descriptive_edits`, so
the tree is the only place that holds them. A copy of a real 102-photo v6 archive
migrates to v9 in 28 ms, a synthetic 100,000-photo v8 one in 4.0 s.

**Backups.** Before the first pending migration changes an archive that already
holds data, the archive is copied with `VACUUM INTO` to
`<archive>.backup-<unix-ms>-before-<component>-v<version>` beside it (a
consistent copy, including WAL contents). The newest five are kept. A new
archive, or one that is already current, is not backed up. Restoring is
replacing the archive file with a backup while the app is closed.

**Photos and identity.** A `photos` row gives each canonical source path a
stable UUID the first time a scan finds it or the desktop app opens it. Its
file identity is size, modification time (ns) and an OS change token (device,
inode and change time on Unix). If only the change time differs, the scan
checks the content fingerprint. When it matches, the scan saves the new
token without re-indexing the photo. The `sha256-headtail-v1:` fingerprint
covers the size and the first and last 64 KiB: cheap enough for every file, it distinguishes
edited or replaced files and is meant for later move detection. It is not a
full-content hash; whole-file hashing (for transfer verification and
duplicate detection) is deferred until transfers exist. Moves are not yet
detected: a moved file is a new photo, and the old one goes missing.

**Volumes (#227).** Every folder is on a **volume**: *This Mac* (the
startup disk, always online), an internal or external disk, or a network
share. A disk is recognised by its file-system UUID
(`NSURLVolumeUUIDStringKey`), a share by its normalised `smb://host/share`
(user, port 445 and case dropped), so `/Volumes/photo-1` is still *photo on
nas*. A volume's `mount_path` is where it is mounted now; a photo's path is
derived from it, so a remount rewrites one column per folder and photo in
one transaction (1.4 s for 100,000 photos) and nothing else. A share under
another host name, or a disk with a new UUID, that resembles a known volume
(same mount path, name or share name) is checked against up to eight of that
volume's photos (size, and the fingerprint of two); if they match, the user
is asked once and the answer is kept as an alias or a refusal. An unbound
volume (from the migration) is bound silently when the photos match.

The **volume monitor** (`library_index::VolumeMonitor`, its own thread) keeps
`volumes.state` (`online`, `offline`, `unresponsive`, `no-access`) current:
the desktop's `NSWorkspace` mount, unmount, rename and wake notifications and
app activation ask it to look at once, and it polls the mount table every
30 s with `getfsstat(MNT_NOWAIT)`, which never waits on a file system. A
network volume is probed (stat and list its mount point) with a 3 s deadline
on a wake, an activation, a mount and before a scan; one that misses it is
`unresponsive` and retried with back-off (5 s to 60 s). Nothing it does runs
on the UI thread.

**Roots, scans and availability.** Opening a folder records a library root
(the roots table is also the recent-folders list); the path is canonicalised
on the scan's thread, under a deadline. Each scan registers the files it
finds in batches: new paths get new ids, unchanged files cost one `stat`,
and a changed file is reset to `pending` while keeping its id, culling and
edits (its previous metadata and thumbnail stay visible until replaced).

A photo's availability is derived: **offline** when its volume is not
online, otherwise what the last scan saw (**online** or **missing**). So a
volume going away writes one `volumes` row and no photo rows; its photos keep
their metadata, cached thumbnail, culling and edits and come back with it. A
scan checks the volume before it trusts an empty listing: it does not start
on a volume that is not online (`volume-offline`), not mounted where it
should be, or not answering; a root folder that is gone from a mounted volume
is `folder-missing` (its photos become missing); a root macOS will not let
the app read is `no-access`, with the hint to allow it in System Settings ▸
Privacy & Security ▸ Files and Folders. Only a scan that walked the whole
root (`completed`), or every folder but some unreadable ones (`partial`,
which leaves photos under those folders alone), marks the photos it did not
see missing, and only if the volume is still the same mount when it
finishes. A cancelled or failed scan changes no availability, and pending
photos resume on the next scan. Root membership is a path-prefix range on
the unique `source_path` index, so nested roots and photos opened outside
any root work.

**Index state.** `pending`, `indexed`, `unsupported` (a listed format the
loader cannot read, such as an unsupported camera) or `failed` (with a
message). Unsupported and failed files are shown, not hidden, and are not
retried until their identity changes, with one exception: when the decoder
learns to open files it refused before, the indexer's `SUPPORT_VERSION`
grows (1 since #279 added LinearRaw DNGs), and a scan reads each
`unsupported` photo indexed before the archive first saw that version once
more. The archive keeps `version:unix_ms` under
`library_settings.index.support_version`. Results are recorded only if the photo
still has the identity they were computed for.

**Extractor versions.** `photo_metadata.extractor_version` records which
version of the indexer's extraction wrote a row. When the indexer's version
is newer (2 since #87 added the in-camera aspect, 3 since #191 added the
read-only details, 7 since #519 stored the developed size without the
margins some files keep around the image), a scan that finds an
indexed photo online queues it again in the background, like a changed
file, but the photo stays `indexed` and keeps showing its metadata and
thumbnail until the new result replaces them. A re-read that fails (for
example because the volume went away mid-scan) is not recorded; the photo is
tried again on a later scan. Offline photos are re-read once they are back.

**Metadata.** `photo_metadata` holds normalized capture time (camera-local
`YYYY-MM-DDTHH:MM:SS`, so text order is time order) and UTC offset, make,
model, lens, ISO, aperture, exposure time as a rational, focal length, EXIF
orientation, the developed dimensions (stored orientation), and the in-camera aspect ratio (RAF
`RawImageAspectRatio`, in stored orientation; the default crop), with the
extractor version. Capture time and camera are indexed.

**Details (#191, read-only).** `photo_metadata.details_json` holds the rest
of what the file records, as `photo_metadata::PhotoDetails` in a versioned
JSON encoding (`DETAILS_SCHEMA`): full Exif (exposure compensation, program,
mode, metering, flash, light source, white balance, 35 mm focal length,
sub-seconds, GPS, body and lens serials, lens specification, firmware), the
Fujifilm MakerNote recipe (film simulation, grain strength and size, Colour
Chrome Effect and FX Blue, white balance and its R/B shift, highlight and
shadow tone, colour, sharpness, noise reduction, clarity, dynamic range),
embedded IPTC-IIM and XMP descriptive fields (title, headline, caption,
keywords and hierarchical keywords, creators, copyright, location, rating,
label), and the descriptive fields of an existing `<name>.xmp` sidecar.
Sidecars are only read, never written or created; a sidecar's field wins over
the same embedded field when both are shown. Raw codes are stored and turned
into labels on display, so a better label never needs a re-read. Malformed or
oversized data reads as absent. The column is not indexed or searched yet;
`Library::photo_details` decodes it for one photo on demand (the Info panel
asks for the selected photo only), and an unreadable or newer-schema value
reads as no details. A sidecar edited outside the app is picked up the next
time the photo is re-read (a changed original or a newer extractor);
watching sidecars is a later phase.

**Descriptive edits (#191, phase 2).** The Info panel's Edit Metadata
fields change a photo's title, caption, keywords, creator, copyright and
location (sublocation, city, state, country, country code) in the archive
only; originals and sidecars are never written. `photo_metadata.descriptive_json`
holds what the file says (the sidecar's field over the embedded one), copied
out of the details at index time so a grid row carries it without decoding
the details document. `photo_descriptive_edits` holds one
`photo_metadata::DescriptiveEdits` JSON document per edited photo (photo id,
`edits_json`, `updated_unix_ms`; deleted with the photo): only the fields the
user set, each a value or an explicit empty, so clearing a field the file
fills is kept as a clearing. The effective value of a field is the edit when
there is one, otherwise the file's (`LibraryPhoto::effective_descriptive`).
Edits are keyed by photo id, so re-indexing a changed original refreshes
`descriptive_json` and keeps the edits on top. `Library::set_descriptive_edits`
writes complete per-photo edit documents for a selection in one transaction
(an edit that equals the file's value is dropped); the Library's undo and
redo write the before and after documents back the same way.
`Library::descriptive_keywords` lists every keyword in the archive, once
regardless of case, for the keyword completion and the filter bar's
suggestions.

**Sidecar writing (later, #171).** Writing the edits to `<name>.xmp`
sidecars will be a per-archive option in Settings, off by default.
The desktop app already calls a `SidecarWriter` hook
(`apps/desktop/src/library/describe.rs`) with every changed photo's path and
effective descriptive metadata after each edit, undo and redo; it is not
installed until #171 adds the option.

**Preview cache index.** `preview_cache` has one row per photo and kind
(`thumbnail`; `reference`, Lightroom's preview of the photo, see *Lightroom
reference previews* below; `preview` reserved for quick previews) recording
cache key, pipeline version, origin (`embedded`, `developed` or
`lightroom`), encoding, dimensions,
byte size, source fingerprint and edit revision. Bytes live outside the
database in a sharded cache directory (see [Preview and cache
model](#preview-and-cache-model)) and may disappear: a missing file is
regenerated by the next scan.

**Culling.** `photos.flag` (-1 reject, 0, 1 pick), `rating` (0–5) and
`color_label` (none, red, yellow, green, blue, purple) with `culled_unix_ms`
(NULL = never reviewed). `Library::set_flag`, `set_rating` and
`set_color_label` apply to a selection atomically. `Library::restore_culling`
writes complete per-photo states back in one transaction (culling undo/redo),
including "never reviewed". `PhotoFilter` composes flags, minimum rating,
labels, "unreviewed" and availability as indexed SQL, then the search text
and keywords (#191) in Rust over the rows the query returns: every
whitespace-separated term must appear, ignoring case, in the file name,
title, headline, caption, creators, copyright, a location field
(sublocation, city, state, country, country code) or a keyword, and every chosen keyword must be one of the
photo's (ignoring case). `PhotoFilter::matches` decides it the same way for
a list the UI already holds.

**Develop state and history.** `develop_state` holds the settings JSON (see
[Develop settings, controls, and process versions](tech/develop-settings.md#develop-settings-controls-and-process-versions))
plus its `schema_version` and `process_version` as columns (the process is
indexed), so a future "photos on an old process" query does not have to parse
JSON. `develop_history` stores one row per committed interaction: sequence
number, label, and complete before/after settings snapshots. The cursor and
next sequence number live in `develop_state`, so undo/redo and the redo branch
survive restart. Saving rewrites the state row, inserts new entries, and
deletes evicted or abandoned redo entries in one transaction; a multi-photo
save is one transaction across all photos. History is bounded (100 entries per
photo by default). Uncommitted slider and crop-tool previews are never
written. Crop and rotate (#61) are part of the settings document
(`adjustments.geometry`, schema 2), so they share its history and atomic
saves; no column holds geometry.

**Group steps (#26, #58).** `EditCatalog::apply_group` applies one change to
many photos in a single transaction: each changed photo gets one ordinary
history entry, and the call returns the members (photo and entry sequence
number). `undo_group` and `redo_group` take those members back, again in one
transaction, and touch only photos whose history still has that entry on top,
so a photo edited since keeps its edit. An unknown photo rolls the whole
group back. The group itself is not persisted: it is a step on the Library's
session undo stack, while the per-photo entries survive relaunch.

**Legacy spike import.** When `develop` is first created inside a database
that contains the archive/preview spike's `assets` and
`edit_state.exposure_ev` tables, each non-synthetic edited asset is imported
once, keeping its spike asset id and exact exposure, under process 1 with no
history. The spike's tables are read, never modified, and later spike writes
are not re-imported. The new tables do not collide with the spike's
(`assets`, `previews`, `scan_runs`, `edit_state`).

**Concurrency.** WAL with a busy timeout. The background indexer writes
through its own `Library` handle while the UI reads, culls and edits through
others; every write is a short transaction. Write transactions are
`IMMEDIATE`: in WAL mode a deferred transaction that reads before writing
fails at once, without waiting, if another connection commits in between.
Several connections may open an archive that does not exist yet at the same
time (the indexer and the editor at first launch). Switching to WAL is
retried within the busy timeout, because SQLite does not wait for that
lock. The migration check runs under the write lock, and connections in one
process migrate one at a time, so none of them backs up an archive that
another has only just created.

**Failure behavior.** The desktop app opens the archive at `--catalog PATH`
or the platform data directory. If the archive cannot be opened or a save
fails, editing continues in memory with a visible warning; viewing never
depends on the archive.

Open: integrity checks and repair tooling, a restore command, path remapping
for the Library's own roots (the Lightroom import remaps only Lightroom's)
and move detection, full-content hashes, multiple libraries, and XMP
mirroring.

### Lightroom catalog import

**File ▸ Import Lightroom Catalog…** (#185, phase 1) imports culling and
descriptive metadata from a Lightroom Classic `.lrcat`, working only from
files on disk. `crates/lightroom-import` reads the catalog and plans the
import; `catalog-sqlite` stores the result; the desktop app shows the dry
run and makes the import one Library undo step.

- **Strictly read-only.** The `.lrcat` is opened through SQLite's
  `file:…?immutable=1` URI with `SQLITE_OPEN_READ_ONLY` and
  `query_only`: no lock, no journal, no `-wal`/`-shm`, and Lightroom's `.lrcat.lock` is never
  looked at. Tests check that the catalog's bytes and its lock file are
  unchanged.
- **Schema.** Only the tables and columns the import needs are read (root
  folders, folders, files, images, keywords, collections, IPTC fields,
  creator, and the per-image XMP packet for the title). The schema was
  learnt clean-room from SQLite introspection of catalogs; see
  `crates/lightroom-import/src/catalog.rs` and
  [the technology register](legal/technology-register.md).
- **Matching.** A Lightroom image's original is root folder + folder path
  + file name. The dry run looks it up in this archive by canonical path
  (so offline photos the Library already knows match too), then on disk.
  Each root folder can be remapped to a replacement folder the user
  chooses (a moved drive or folder); the plan is matched again and the
  remapping is recorded in the import log. Only the RAW formats the app opens
  are imported; other formats are counted by extension. Virtual copies are counted and
  skipped. Matched originals the archive has not seen get a pending
  `photos` row with no file identity, so the next scan of their folder
  indexes them and keeps the id, culling and edits.
- **Fields.** Pick/reject → flag; rating → stars; the colour label *name*
  → one of the five colours (Lightroom's default names, its Review Status
  set, Bridge's names and Danish names; anything else is not imported and
  reported); title (from the image's XMP packet), caption, creator and
  copyright → descriptive edits; keywords → their paths in the keyword
  tree, under the same policy (#228 step 4). The keyword tree (the
  applied keywords and their ancestors, or all with "Also import unused
  keywords") and the sets and collections, empty ones included, are
  placed in this archive, found again through `lightroom_items` or merged
  by path; photos join their collections under every policy. Smart
  collections are skipped and listed with their first rule. See
  [the technical direction](tech/lightroom-keywords-and-collections-and-the-backfill.md#lightroom-keywords-and-collections-and-the-backfill-228-step-4).
- **Conflicts.** A field conflicts when both sides have a value and they
  differ (keywords as sets). *Fill only empty fields* (default) fills each
  empty field; *take Lightroom's values* replaces where Lightroom has a
  value and never clears; *keep ours* leaves every photo that has any
  conflict untouched and fills the others.
- **Records.** `Library::import_lightroom` writes the whole import in one
  `BEGIN IMMEDIATE` transaction: created photos, culling, descriptive
  edits, one `lightroom_links` row per photo (catalog path, Lightroom image
  `id_local` and UUID, the path Lightroom recorded, and the keyword and
  collection paths as `[{"path": [...], "id": n}]`; the first imports
  stored strings joined with `|` and `/`) and one `lightroom_imports` row (catalog path and id,
  policy, and the dry-run report as JSON, including the label mapping and
  root remapping). It returns every touched photo's before and after state;
  the desktop app keeps them as one Library step, and
  `restore_lightroom_import` puts either side back atomically and marks the
  import undone (or not), together with the keywords and collections it
  placed (`TreeChange`; created ones used since are kept). Links and
  created photo rows stay after undo: they record what Lightroom says,
  not our values.
- **Backfill.** **Library ▸ Apply Lightroom Collections and Keywords…**
  (`Backfill` in `lightroom-import`, `Library::backfill_lightroom`) places
  the keywords and collections of links still in the first form, reading
  the `.lrcat` read-only when it is at its recorded path and splitting the
  stored strings otherwise. It has a dry run (a rolled-back transaction),
  rewrites the links to the new form and is one Library undo step.
- **Not converted.** Develop settings are not converted (the two raw
  pipelines differ; see #185). Lightroom's own previews are shown instead,
  as a reference (below).

**Lightroom reference previews (phase 2).** `lightroom_import::ensure_reference`
starts from the latest import's `Library::lightroom_links(photo)` row: its
catalog path gives the `<name> Previews.lrdata` folder beside the `.lrcat`,
and its image `id_local` finds the preview in that folder's `previews.db`
(`ImageCacheEntry`: preview uuid, digest and orientation code; `Pyramid`:
colour profile and quality; `PyramidLevel`: the sizes), opened like the
catalog through SQLite's immutable URI with `query_only`. The preview's
files in `<U>/<UUUU>/` are either `<uuid>-<digest>.lrprev` (every level in
one file) or, from recent Lightroom versions, one JPEG per level named
`<uuid>-<digest>_<long edge>`; they are read with plain reads, and nothing
in the Lightroom folder is written, locked or created. One level (at least
2560 px on the long edge, else the largest) is decoded, scaled to 2560 px
at most, converted to sRGB, turned upright and written to this archive's
preview cache (`references/xx/yy/<key>.jpg`, quality 92) with a
`preview_cache` row of kind `reference`, origin `lightroom`. The row's
source fingerprint records the preview (uuid-digest), level, quality,
profile and orientation code; the key covers the photo, catalog path,
preview and `REFERENCE_PIPELINE_VERSION`. Once cached, the reference is
read from the cache only; a reference is never a version of the photo and
is never trimmed. Photos with no reference say why: not linked, no
previews folder, never rendered, file missing, or unreadable.
`lightroom_import::preview_status` answers the same question from
`previews.db` alone, for the dry run's `Lightroom previews` count and the
Info panel. The layout of the folder is described in
`crates/lightroom-import/src/previews.rs`.

### Library indexing

`crates/library-index` keeps the archive in step with a folder on background
threads ([`IndexService`](../crates/library-index/src/service.rs)):

1. Starting a scan first publishes the archive's rows under the root, so a
   folder opened before shows its cached thumbnails without touching an
   original.
2. A coordinator walks the folder depth-first in path order (hidden entries
   and symbolic links skipped; RAW formats only, from the one registry in
   `raw_loader::formats`) and registers files in batches of 16 growing to 256.
3. New and changed files go to a bounded worker pool (cores − 1, at most 6).
   Visible photos can be prioritized. A worker fingerprints the file, reads
   capture metadata and the embedded preview through `raw-loader`'s
   `RawDecoder::inspect` (no sensor decode), downsizes it to a 512 px long
   edge, applies the EXIF orientation with the same mapping the develop
   pipeline uses, and writes a JPEG atomically to the cache.
4. The coordinator records results in batches and publishes changed rows.
   Every event carries the scan's generation; a new scan cancels the old one,
   whose late events are dropped.

Indexing opens originals read-only and writes nothing beside them. Move to
Trash, share holding, and permanent deletion are separate, explicit actions.
Measured with `cargo run --release -p library-index --example index_folder` on an
Apple-silicon Mac (6 workers):

| Folder | First row | First thumbnail | Cold scan | Warm rescan |
|---|---:|---:|---:|---:|
| 3 RAW test fixtures | 10 ms | 126 ms | 0.28 s | 4 ms |
| 10 private RAFs (GFX 50R, X-Pro2, XF10) | 11 ms | 188 ms | 0.44 s | 4 ms |
| 1,002 APFS clones of the fixtures | 6 ms | 98 ms | 20.4 s (49 files/s) | 70 ms (all 1,002 cached rows at 10 ms) |

Cold throughput is bounded by decoding the cameras' large embedded JPEGs
(the GFX 50R's is 4000×3000); a warm open is one archive query plus one
`stat` per file.

### The Library view

The desktop app's Library (`apps/desktop/src/library/`, `ui/library.slint`)
is the window's starting point when there is no photo to open:

- **Bringing photos in.** File ▸ Import Photos… (Shift-Cmd-I; #305) lists
  a card or folder (Choose Folder… is a native `NSOpenPanel` on macOS
  through `objc2-app-kit`) and registers the checked photos in place;
  ARCHIVE ▸ Previous Import shows them (the archive's `imports` and
  `import_photos`). A folder path on the command line opens it in the
  Library; a RAW file path still opens Develop directly. (File ▸ Open
  Folder…, Open Recent and Add Folder to Archive… were removed with #305.)
- **Indexing.** `IndexService` notifies a coalesced wake-up through
  `slint::invoke_from_event_loop`. The UI thread then drains the events,
  replaces the rows on `Snapshot`, upserts by `PhotoId` on `Updated` (keeping
  path order), and shows progress in the status line.
- **A virtualised grid.** `GridLayout` reflows to the window width (cells at
  least 168 px wide). The grid holds only enough tile slots for the visible
  rows plus one overscan row, positioned absolutely in a `ScrollView` and
  recycled by `index % slots`, so a 10,000-photo folder creates no more
  tiles than a 30-photo one. Two worker threads decode cached JPEG
  thumbnails into pixel buffers, framed with each photo's crop, rotation and
  in-camera aspect (#87; see technical-direction's Crop and rotate). The UI thread keeps a bounded LRU of
  `slint::Image`s: at least 192, or three screens of tiles. Queued decodes
  that scroll out of view are dropped. Visible photos that are still pending
  are passed to `IndexService::prioritize`.
- **Tile states.** A tile is pending ("Indexing…"), ready, offline (dimmed,
  with any cached thumbnail and an OFFLINE badge), missing (dimmed, with a
  red MISSING badge), unsupported, or failed, and shows the reason. The
  status line names a volume that is away (*photo on nas is not
  connected*) and counts offline and missing photos.
- **Keyboard and selection.** The arrow keys, Home/End and PageUp/PageDown
  move the current photo; with Shift they extend the selection from its
  anchor. Cmd-click (Ctrl elsewhere) adds or removes a photo, Shift-click
  selects a range, Cmd-A selects all and Esc collapses the selection to the
  current photo. Enter or a double-click opens the current photo in Develop;
  Esc or G returns to the grid. The current photo and the selection are
  `PhotoId`s, so they survive row upserts, rescans and Develop round trips.
  Offline, missing and unsupported photos stay in the grid with a notice
  instead of opening.
- **Culling (#53).** The same keys work in the Library, on the selection,
  and in Develop, on the open photo: P pick, X reject, U unflag, 0–5 stars,
  6–9 toggle the red, yellow, green and blue labels (a key toggles a label
  off only when every target already has it). The Photo menu lists them.
  `library::culling` decodes the keys. `LibraryController::cull` writes
  through the archive's atomic setters and updates the rows in place, so the
  badges change without a rescan. A few session overrides are re-applied
  over index events that were read before the write. Tiles show the flag on
  the thumbnail and the label dot and stars beside the name; rejected photos
  are dimmed. Develop shows a chip at the bottom left. Auto-advance is
  Photo ▸ Auto Advance (for the session), Caps Lock (read from `NSEvent` on
  macOS when the key is pressed), or Shift with P, X or U. It applies only
  when one photo was culled: in the grid the selection moves to the next
  photo, and in Develop the next developable photo of the sequence opens.
  The digits used to pick zoom presets in Develop; zoom presets are now
  Cmd-0 (Fit), Cmd-1 (100 %) and Cmd-2 (1:2), with Z and F unchanged.
- **Library undo.** The Library has its own session-only history, separate
  from each photo's persisted develop history. It is bounded to 100 steps.
  A culling step holds every target photo's complete before and after
  state, and a key applied to a multi-photo selection is one step; a
  settings paste or sync onto the selection is one step too (see **Group
  steps** above). Cmd-Z and Shift-Cmd-Z undo and redo Library steps in the
  Library and develop edits in Develop; Photo ▸ Undo/Redo (Alt-Cmd-Z,
  Alt-Shift-Cmd-Z) reach Library steps from either mode. The values persist
  immediately, but the history does not survive relaunch.
- **Filtering (#47).** The filter bar above the grid combines flags
  (Picked, Unflagged, Rejected; any of those chosen), a minimum star rating
  (click a star; the same star again clears it), colour labels (any of
  those chosen) and Unreviewed (never culled), with AND between the groups.
  Clear, or Clear Filter in the empty state, removes it. Every chip and
  View ▸ Filter run the `library.filter` command (#109), which scripts
  and the control channel use too. The filter is a
  `catalog_sqlite::PhotoFilter`, evaluated in memory with
  `PhotoFilter::matches` over the rows the scan already read; the archive
  tests prove it agrees with the SQL in `Library::photos_under`. No original
  is read, and the grid follows culling live: a photo culled out of the
  filter leaves the grid at once and the next shown photo becomes current,
  so culling a filtered set walks through it. Rows that leave the filter
  also leave the selection. The grid, keyboard navigation, Select All and
  the sequence all use the filtered list, and the status line reads
  "12 of 340 photos". The filter is kept per folder for the session, not in
  the archive. On 1,000 photos a filter change takes well under 100 ms; the
  headless check asserts the budget, and the app logs each change's time.
- **Metadata browser (#413).** The Library builds a compact per-source
  bucket index from the archive's normalized capture metadata and file
  type as it loads or updates rows. The display never needs to open an
  original. Each column's count excludes its own choices but applies the
  other columns and the existing filters. The count worker uses a snapshot
  of bucket IDs and matches, folding rapid changes into the latest request.
  The column layout, visibility and height are app preferences. The last
  source's selections are saved with the rest of the session filter.
- **The photo sequence.** `library::sequence::PhotoSequence` is an
  immutable, cheaply cloned snapshot of the photos the grid shows (after
  the filter), in order, with `step`, `next_developable` and `neighbours`
  (a prefetch order). `LibraryController::sequence()` rebuilds it lazily
  when the rows or the filter change and bumps its `generation`. Develop's
  stepping and prefetch (#52), auto-advance and the filmstrip use it.
- **The filmstrip.** Develop shows the sequence as one row of thumbnails
  under the photo, with its position ("3 of 120, filtered"). It is
  virtualised like the grid (`library::filmstrip::StripLayout`): only the
  visible slots plus one exist, and they share the grid's thumbnail cache
  and decode workers. The open photo is outlined and scrolled into view, and
  badges and dimming match the grid. A click opens that photo through
  `browse::step_to`, the same entry as Left/Right and auto-advance, so it
  gets the stand-in and prefetch and moves the grid selection with it. A
  photo culled out of the filter in Develop stays open but leaves the strip;
  Left/Right and auto-advance then step from where it would sit
  (`LibraryController::sequence_gap`). View ▸ Show Filmstrip hides it.
- **Library ↔ Develop.** The grid and Develop are two modes of one window. A
  photo opened from the grid takes the same path as a RAW file on the
  command line (`Editor::open_photo`). It loads the photo's settings and
  undo history from `EditCatalog`, under the `PhotoId` the scan created, and
  `DevelopController::open_photo` opens it under its stored process version.
  The tiled compositor on Slint's wgpu device is kept, so only the photo's
  `DevelopView` is replaced. The previous view stops without blocking the
  UI thread, and at most two stopped views wait for the joined shutdown.
  Returning to the grid keeps its scroll position and selection. Reopening
  the photo that is still open keeps its view.
- **Quitting while indexing.** After the event loop returns,
  `LibraryController::shutdown` cancels the scan and joins the indexer and
  decode threads. Each worker finishes only the file it is on (about 0.1 s
  in a release build). Its result is recorded in one archive transaction,
  and the thumbnail is written atomically. The rest stays pending, and
  photos are not taken offline, so the next open resumes the scan. The
  headless check
  `library_shutdown_during_indexing_joins_promptly_and_keeps_the_catalog_consistent`
  covers this.

Each `.lysarkiv` archive keeps its remakeable thumbnails in `thumbnails/`
and its offline previews in `previews/`. On macOS, Time Machine skips
`thumbnails/` but keeps `previews/`. No thumbnail cache is written beside
the originals. Edited photos' developed thumbnails (#108) live in
`thumbnails/developed/`, keyed by their settings and trimmed to 512 MiB;
see [Developed
thumbnails](tech/developed-thumbnails.md#developed-thumbnails-108). The headless check
`library_indexes_navigates_opens_develop_and_returns_by_id` (in
`apps/desktop/tests/ui_check/mod.rs`) indexes `fixtures/raw` into a temp archive,
renders the grid with Slint's software renderer, selects a photo with the
keyboard, opens it in Develop and returns with the selection kept by id.

The ignored `library_bench` test drives the real grid on a folder. It
scrolls by mouse wheel on every frame while indexing runs, renders with the
software renderer (a pessimistic stand-in for the GPU window), and keeps the
archive and cache in a temp dir. To run it:

```sh
LYSARKIV_LIBRARY_BENCH=/path/to/folder cargo test --release \
  -p lysarkiv library_bench -- --ignored --nocapture
```

Measured on an Apple-silicon Mac (8 cores, shared with other work):

| Folder | First thumbnail drawn in the grid (cold / warm) | Cold scan with the UI scrolling | Frame time while scrolling and indexing (p50 / p95 / max) |
|---|---:|---:|---:|
| 1,002 APFS clones of the fixtures | 101–140 ms / 31–39 ms | 36.5 s (bare indexer on the same machine: 35.0 s) | 3.8 / 6.8 / 51 ms (one run: 4.1 / 14.3 / 248 ms) |
| 10 private RAFs (GFX 50R, X-Pro2, XF10) | 188 ms / 29 ms | 0.35 s | 3.5 / 3.8 / 4.0 ms |

The release app (`lysarkiv --catalog <tmp> <folder>`, woken
through its event loop) had the first of the 1,002 thumbnails in the grid
after 589 ms, including startup, and a 17.3 s cold scan. The window could
not be drawn in that unattended session, so frame times come from the
software-rendered bench. Frame-time outliers come from the indexer's six
workers competing with the UI thread for the CPU, not from draining events:
draining took at most 5 ms in every slow frame.

After the cold and warm passes, the bench pastes a strong edit (white
balance, exposure, saturation −100) onto every photo, as syncing an edit to
all does, scrolls until every thumbnail is developed, and then scrolls the
developed thumbnails after a relaunch (#108). Measured on the same Mac at a
load average of 40–60, release:

| Folder | Paste returns | Every thumbnail developed | Frame time meanwhile (p50 / p95 / max) | Developed, after a relaunch: first thumbnail / frame time (p50 / p95 / max) |
|---|---:|---:|---:|---:|
| 500 hard links of the K10D and X-Pro2 fixtures | 16.5–20.7 ms | 107–119 s | 6.0 / 8.1 / 63 ms (one run: 6.8 / 10.4 / 149 ms) | 34 ms / 2.7 / 6.3 / 8.5 ms |
| 10 private RAFs (GFX 50R, X-Pro2, XF10) | 2.1 ms | 5.4 s | 4.0 / 4.6 / 10.5 ms | 32 ms / 3.9 / 4.6 / 11.8 ms |

Visible tiles render first, so the screen is developed after the first
few renders; the rest render in the background at the utility QoS class.

## Browsing and filtering

Filtering should be indexed, faceted, composable, and saveable. For example:

```text
Capture year: 2008
AND rating: >= 3
AND camera: Nikon D700
AND keyword: family
AND file status: original online
```

Useful facets include:

- timeline;
- folder and volume;
- collection;
- rating, flag, and color;
- keyword hierarchy;
- camera and lens;
- focal length, aperture, ISO, and shutter speed;
- location;
- file type and dimensions;
- edited or unedited;
- online, offline, missing, or changed;
- stack and duplicate status.

Searches should paginate or stream results and should not load every matching record into the UI at once.

## Preview and cache model

Archive browsing must not require full RAW development. Prefer the source's
embedded thumbnail or preview when available, then generate project-rendered
derivatives asynchronously when useful.

Large high-bit-depth raster sources also require this separation. The local
performance corpus includes approximately 8k x 8k, 16-bit TIFF medium-format
film scans. Their thumbnails and quick previews should be cached without keeping
the complete decoded raster resident, while 100% editing should later request
appropriate resolution levels or visible tiles.

Keep these artifacts distinct:

- a small thumbnail for grids;
- a larger quick preview for immediate single-image display;
- transient scene-linear resolution levels or tiles for live editing;
- a fresh full-resolution result for export.

The archive records preview identity, state, dimensions, encoding, source
fingerprint, edit revision, pipeline version, and cache key. Encoded bytes may
initially live in a sharded cache directory behind a replaceable storage
interface. The database must not assume that cache entries are durable or
irreplaceable.

Preview generation should prioritize currently visible records, then the
selected image, then background fill. Requests and results carry exact asset,
source, edit, and generation identities so obsolete work cannot overwrite a
newer preview. Cache reads, ratings, filtering, and selection must remain useful
when the original is offline.

A cached quick preview may appear immediately and be replaced by a current
developed viewport result. The viewport texture itself is not the cache's
authoritative value, and ordinary edit interaction must not add recurring GPU
readback.

## Large-library behavior

The archive should:

- become usable without rescanning the complete library at launch;
- answer metadata queries without reading RAW originals;
- index incrementally in the background;
- prioritize visible thumbnails and active previews;
- keep useful previews available while originals are offline;
- detect moved folders and volumes and support path remapping;
- separate durable previews from disposable caches;
- back up archive data without copying all originals;
- provide migrations, integrity checks, repair tools, and recovery documentation;
- tolerate interrupted indexing and resume safely.

The durable archive and `library-index` (see [The durable
archive](#the-durable-archive)) now implement background incremental indexing,
interrupted-scan resume, visible-first thumbnails, offline originals that keep
their previews, volumes that tell offline from missing (#227), and
pre-migration backups. Relinking moved folders, offline previews,
integrity checks and repair tooling remain open.

Archive performance depends primarily on asset count, metadata volume, preview strategy, and indexes, not only on the byte size of the originals.

## Initial priorities

1. One very large library spanning multiple folders and volumes.
2. Fast culling, tagging, metadata browsing, and saved filters.
3. Offline-original and storage-relocation handling.
4. Archive backup, integrity checking, migration, and repair.
5. Multiple libraries open in one workspace.
6. Failure-safe Working → Archive transfers.
7. Unified read-only searches across open libraries.
8. General copy, link, and merge operations between libraries.

## Open questions

- Which metadata and edit-history fields transfer when destination policies differ?
- How should hierarchical keywords be merged when names match but hierarchies differ?
- Should two libraries be allowed to edit the same linked original?
- How should archive transfers behave when the archive volume is offline?
- Which previews are durable enough to transfer rather than regenerate?
- How should a copied asset retain provenance without being treated as the same mutable asset?
- What is the minimum safe and understandable conflict-resolution UI?
