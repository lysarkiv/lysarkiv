# Library and Catalog Direction

## Purpose

The application should make large, long-lived photo collections practical to browse, cull, organize, edit, and preserve.

A primary target is a photographer whose collection spans decades, terabytes of originals, multiple storage devices, and periods when some originals are offline. Catalog operations should remain fast because browsing and filtering use indexed metadata and cached previews rather than repeatedly reading original RAW files.

## Library model

A **library** is a logical catalog containing:

- stable asset identities;
- references to originals and sidecars;
- normalized metadata;
- ratings, flags, labels, and keywords;
- nondestructive edits and versions;
- stacks, collections, and saved searches;
- preview and cache references;
- storage-volume and file-availability state;
- migration, integrity, and transfer records.

Original images remain ordinary user-controlled files outside the catalog database.

A single library should be able to span:

- decades of photographs;
- multiple folders and storage volumes;
- internal, external, network, and archival storage;
- originals that are temporarily offline;
- catalog, preview, and original files stored on different devices.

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

- catalog database;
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
5. Choose whether to move catalog data only, move originals and catalog data, or copy everything.
6. Copy records and files into a temporary destination state.
7. Verify sizes and cryptographic checksums.
8. Commit the destination assets and relationships.
9. Remove source records and, when requested, source files only after destination verification.
10. Retain a recovery record until cleanup completes.

The operation should behave like a resumable migration, not an ordinary file-manager drag.

## Transfer operations

The underlying transfer system should support:

- **Copy to library** — create a complete destination asset while retaining the source.
- **Move to library** — verify the destination before removing source records or files.
- **Link/import from library** — catalog the same original in another library without duplicating the file.
- **Merge libraries** — transfer a large set with duplicate and metadata-conflict handling.
- **Export transfer package** — create a portable package for transfer through offline storage.

Users should be able to choose independently whether to transfer:

- catalog records only;
- originals and catalog records;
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
- record file checksums independently from catalog identity.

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

The catalog should normalize and browse relevant EXIF, IPTC, and XMP metadata, including:

- capture and import dates;
- filename, format, dimensions, and storage location;
- camera, lens, focal length, aperture, ISO, and shutter speed;
- title, caption, creator, and copyright;
- hierarchical keywords;
- GPS and location fields;
- ratings, flags, labels, and custom metadata;
- online, offline, missing, or changed file state.

Metadata write-back should be explicit and should detect conflicts between catalog state, sidecars, and changed originals.

## Catalog and XMP authority

The catalog is authoritative for nondestructive edits and application-specific metadata.

XMP sidecar mirroring is optional and disabled by default. Users may enable automatic mirroring per library, enable it for selected locations, or invoke it manually for selected assets.

Mirroring must:

- run asynchronously;
- expose pending, synchronized, failed, and conflicted states;
- avoid modifying original RAW files;
- detect sidecars changed outside the application;
- never silently overwrite conflicting external changes;
- preserve unsupported application-specific state in the catalog;
- support retrying interrupted or failed writes.

Library transfers use catalog data as the complete source of truth and include existing or newly generated sidecars according to the selected transfer policy.

Portable descriptive metadata such as ratings, captions, copyright, and keywords may be mirrored through XMP, but an XMP sidecar should not be presented as a complete backup of application-specific edits, history, relationships, or catalog state.

## Durable develop state and history

The first durable catalog component is deliberately narrow:
`crates/catalog-sqlite` stores, per photo, the current develop settings
document and its bounded undo history. It is not yet the library model above
(no libraries, scans, culling, metadata, or previews), and it does not adopt the
catalog/preview spike's schema.

- **Identity.** A `photos` row gives each canonical source path a stable UUID
  the first time it is opened. This is an interim identity for the
  single-file desktop app; library-level asset identity, moves, and
  `(library_id, asset_id)` addressing remain the policy above.
- **Settings.** `develop_state` holds the settings JSON (see
  [Develop settings, controls, and process versions](technical-direction.md#develop-settings-controls-and-process-versions))
  plus its `schema_version` and `process_version` as columns (the process is
  indexed), so a future "photos on an old process" query or migration audit
  does not have to parse JSON.
- **History.** `develop_history` stores one row per committed interaction:
  sequence number, label, and complete before/after settings snapshots. The
  cursor and next sequence number live in `develop_state`, so undo/redo and the
  redo branch survive restart. Saving rewrites the state row, inserts new
  entries, and deletes evicted or abandoned redo entries in one transaction;
  a multi-photo save is one transaction across all photos. History is bounded
  (100 entries per photo by default). Uncommitted slider previews are never
  written.
- **Versioning.** The component records its own schema version in
  `catalog_components` instead of `PRAGMA user_version`, so it can live inside
  a database another component already versions. A newer component version is
  refused rather than downgraded.
- **Legacy import.** When the component is first created inside a database
  that contains the catalog/preview spike's `assets` and
  `edit_state.exposure_ev` tables, each non-synthetic edited asset is imported
  once, keeping its spike asset id and exact exposure, under process 1 with no
  history. The spike's tables and `user_version` are read, never modified, and
  later spike writes are not re-imported: the migration is forward-only.
- **Failure behavior.** The desktop app opens the catalog at `--catalog PATH`
  or the platform data directory. If the catalog cannot be opened or a save
  fails, editing continues in memory with a visible warning; viewing never
  depends on the catalog.

Open: catalog integrity checks/repair, backups, multi-process writers, XMP
mirroring of develop settings, and how this component merges into the full
library schema.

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

Catalog browsing must not require full RAW development. Prefer the source's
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

The catalog records preview identity, state, dimensions, encoding, source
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

The catalog should:

- become usable without rescanning the complete library at launch;
- answer metadata queries without reading RAW originals;
- index incrementally in the background;
- prioritize visible thumbnails and active previews;
- keep useful previews available while originals are offline;
- detect moved folders and volumes and support path remapping;
- separate durable previews from disposable caches;
- back up catalog data without copying all originals;
- provide migrations, integrity checks, repair tools, and recovery documentation;
- tolerate interrupted indexing and resume safely.

The `spikes/catalog-preview` browser adapter now validates the "index
incrementally in the background," "tolerate interrupted indexing and resume
safely," and "keep useful previews available while originals are offline"
bullets at spike scale: a bounded worker pool indexes a live source folder
off the UI thread, publishes small committed batches while scanning
continues, and safely cancels/resumes across restarts and folder changes.
Path remapping, multi-volume detection, catalog repair/integrity tooling, and
backup remain open — this is one adapter's prototype evidence, not the
durable library implementation.

Catalog performance depends primarily on asset count, metadata volume, preview strategy, and indexes—not only on the byte size of the originals.

## Initial priorities

1. One very large library spanning multiple folders and volumes.
2. Fast culling, tagging, metadata browsing, and saved filters.
3. Offline-original and storage-relocation handling.
4. Catalog backup, integrity checking, migration, and repair.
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
