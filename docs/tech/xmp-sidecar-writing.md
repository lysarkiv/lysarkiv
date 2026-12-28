# XMP sidecar writing (#191)

`raw-loader` merges descriptive metadata into `.xmp` sidecars beside photos.
The desktop writes on demand (**Library ▸ Metadata ▸ Save to Sidecars**) or
after a metadata edit when the current archive opts in (**Settings ▸ This
archive**). The original is never written.

## What triggers a save

- Automatic saving is off by default. It runs after descriptive edits,
  keyword assignments or tree changes, imports of archive metadata, and
  their undo and redo. All affected photo IDs are read from the archive,
  not just the current grid. Keyword lists and paths use the export view
  of the keyword tree. The desktop does not write culling or GPS.
- Explicit Save to Sidecars applies to the whole archive even when the
  switch is off. `library.sidecars.save` can also target the selection.
  Requests are processed in order off the UI thread, one photo at a time.
  Missing, offline, changed originals and write errors are reported
  without undoing archive edits.
- The policy is stored in `library_settings`. A sidecar changed since it
  was last read or saved is skipped by default. The user can retry with
  archive values for the reported conflicts, or prefer archive values on
  future saves. Both paths reread the changed file before applying archive
  edits and recheck the stamps, so file values without archive overrides
  are not rolled back.
  Merging other apps' sidecars is on by default and keeps a one-time
  backup. The app can instead merge only sidecars this archive created
  and that still match its last write.
- Library schema v18 records the archive's last installed sidecar stamp
  for each photo and whether this archive created the file. The stamps
  the indexer expects are updated without adopting the app's output as
  new file metadata, so Undo can return to the values before the edit.
  Neither the settings schema nor the render process version changes.
- The write is recorded just before the rename (`write_xmp_sidecar_with`
  gives the new file's stamp to a hook, which calls
  `Library::begin_sidecar_write`), so a rescan that sees the new file
  before the save finishes still treats it as ours. Recording can wait for
  a rescan to finish, so the sidecar is checked for outside changes after
  the hook, just before the rename. If that check or the rename fails,
  `cancel_sidecar_write` restores the previous record.
- A rescan also treats a sidecar as the archive's output when another
  photo in the same folder recorded that exact stamp. This is the RAW of
  a RAW+DNG or RAW+JPEG pair: its `NAME.xmp` is the shared file the DNG
  reads while it has no `NAME.dng.xmp`, so the RAW's archive values do not
  become the DNG's file metadata. A later change from outside the app has
  a new stamp and reaches both photos.
- v18 also keeps `photo_sidecar_pending`: each photo whose save was
  queued, with a generation that goes up on every new request. With
  automatic saving on, a metadata or keyword edit, a Lightroom import or
  backfill, and their undo and redo mark their photos in the same
  transaction that stores the change, so a crash before the save is
  queued cannot lose it. A save
  clears it only if the generation is still the one it read before
  reading the photo, so a newer edit is not lost. Conflicts and failures
  (offline volume, read-only file or folder) leave it set, and so does
  quitting or switching archives with saves still queued. With automatic
  saving on, the waiting photos are saved again at launch, when a volume
  comes back and when the switch is turned on. Save to Sidecars includes
  them too. Settings and the status bar show how many are still waiting.

## What we own

`SidecarField` lists the properties the writer owns: title (`dc:title`),
headline (`photoshop:Headline`), caption (`dc:description`), keywords
(`dc:subject`), keyword paths (`lr:hierarchicalSubject`), creators
(`dc:creator`), copyright (`dc:rights`), location (`Iptc4xmpCore:Location`,
`photoshop:City`, `State`, `Country`, `Iptc4xmpCore:CountryCode`), rating
(`xmp:Rating`) and label (`xmp:Label`), plus `xmp:MetadataDate` when the
caller gives one. A listed field is written, or removed when its value is
empty; a field that is not listed is left alone. Camera serial numbers are
not among the fields, so the writer cannot write them. Serials and anything
else another app put in the sidecar are kept as they are.

## Merging (`merge_xmp_packet`)

- The packet is edited in place, using byte positions the shared reader
  (`details::xmp`) now records while it parses. Its reading behaviour is
  unchanged.
- Our properties are removed from every top-level `rdf:Description`, as
  attributes or elements, and written again as elements into the first one.
  Every other byte stays: Lightroom's develop settings and history,
  darktable's history, Capture One's contact structure, comments, the
  packet wrapper, padding and a byte order mark.
- Other languages of a title, caption or copyright stay; ours becomes the
  `x-default` item.
- Namespace prefixes follow the packet: a prefix already bound to the
  namespace is reused; otherwise the usual one is declared, numbered if
  it is taken (`photoshop2`).
- Values are cleaned the way the reader cleans them (control characters
  dropped, trimmed), so what is written is what reads back. A value the
  reader would drop (over 4096 bytes, over 1024 items, a rating outside
  −1…5) is refused rather than cut. A result over 2 MiB is refused.
- A packet the reader cannot read (malformed, over 2 MiB, no `rdf:RDF`) is
  refused, never replaced.
- When our properties already read as planned, the packet is returned as it
  is, so writing the same values twice changes nothing on disk.
- Before a changed packet is returned it is read back through the reader:
  every other top-level property must be unchanged, and each of ours must
  be there once with its value (or gone, when removed). Otherwise nothing
  is returned.

## Writing the file (`write_xmp_sidecar`)

- **Which photos:** RAW files, JPEGs and DNGs (decision 3). Others are
  refused.
- **Which file:** the sidecar the reader reads first (`NAME.xmp`,
  `NAME.XMP`, `NAME.EXT.xmp`), keeping its name as it is on disk, else a
  new `NAME.xmp`. A JPEG or DNG that shares its name with another photo in
  the folder (a RAW+JPEG or RAW+DNG pair) only uses `NAME.EXT.xmp`, so it
  never writes into the other photo's sidecar. Its conflict check only
  counts that file's stamp, so writing the RAW's `NAME.xmp` is no
  conflict for the DNG.
- **Reading paired files:** a paired JPEG or DNG prefers its own
  `NAME.EXT.xmp` once that file is readable; until then the shared
  `NAME.xmp` still supplies the same metadata as before. Both names are
  stamped, so creation and removal are detected on scan. The v18 migration
  invalidates old DNG-specific stamps so a DNG that already has a private
  sidecar checks it on its next scan. The archive only indexes RAW (which
  includes DNG), so JPEG support is in the writer, not the Library.
- **Changed since we read it** (decision 4): with
  `SidecarExpectation::Unchanged(stamps)` the write is refused as a
  `Conflict` when the photo's sidecar stamps (#351's size and nanosecond
  mtime per candidate) differ. They are checked before reading, after
  reading and last, after the install hook and just before the rename, so
  a change during the write, or while the hook waits on the archive, is
  caught too. `SidecarWritten::stamps` are the stamps after the write, for
  the archive to expect next time. `Any` skips the first check only.
- **Backup** (decision 5): `SidecarBackup::Once` copies an existing sidecar
  to `SIDECAR.lysarkiv-backup` before it is first changed, unless that file
  exists. The reader does not treat backups as sidecars.
- **Atomic:** the bytes go to a hidden temporary file in the same folder
  (`.NAME.xmp.lysarkiv-PID-N.tmp`), which is flushed (`fsync`), keeps the old
  file's permissions, and is renamed over the sidecar; the folder is then
  flushed. Any failure leaves the old sidecar whole and removes the
  temporary file. A link or folder with the sidecar's name is refused.
- **Read-only sidecars:** the rename only needs a writable folder, so a
  sidecar that is read-only, owned by someone else or locked is refused
  as `NotWritable` and left alone, as Lightroom and Bridge do.
- No sidecar is made when there is nothing to write, and none is rewritten
  when the merge changes nothing (a new `xmp:MetadataDate` alone does not
  count).

## Checks

- Round-trips against synthetic Lightroom Classic, Capture One and
  darktable sidecars in `crates/raw-loader/fixtures/xmp` (hand-written in
  each app's layout; no file was copied from the apps).
- A time-bounded fuzz test mutates those sidecars and the values
  (`LYSARKIV_XMP_FUZZ_SECONDS`, default 1 s; `LYSARKIV_XMP_FUZZ_SEED` replays a
  case).
- File tests cover the file choice, a RAW+DNG pair (stamps as stored,
  writes and conflicts), conflicts, the backup, permissions, a read-only
  sidecar and a read-only folder, links and folders, another app saving
  while the install hook waits, and concurrent writers with a reader that
  must always see a whole sidecar.
- `catalog-sqlite` `tests/keywords.rs` checks that edits mark their
  sidecars waiting only when automatic saving is on, and that the marks
  survive closing the archive before any save is queued.
  `tests/lightroom_sidecars.rs` does the same for a Lightroom import, a
  backfill and their undo and redo; a backfill's dry run marks nothing.
- `library-index` `tests/paired_sidecar.rs` runs a real RAF+DNG pair through
  the archive: import stores `[NAME.xmp]` stamps for the DNG; a rescan keeps
  its title, keywords and stamps; both photos then write with the stored
  stamps without a false conflict; the next rescan reads the correct title
  for each photo. A second test saves the RAF into the shared `NAME.xmp`
  while the DNG has no sidecar of its own and rescans both before and after
  the save is confirmed: neither photo adopts the RAF's values, and a later
  outside edit still reaches both. A third checks that a cancelled write
  restores the previous record.
- The desktop UI check exercises opt-in, explicit saves, keyword renames
  across folders, conflict resolution and undo. Another makes a save fail
  in a read-only folder, stops the library, starts it again and checks the
  waiting sidecar is saved. `cargo xtask control-demo
  --only sidecar-writing` uses a copy of the downloaded PEF fixture and
  checks the default, the Settings switch, a real save and conflict.
