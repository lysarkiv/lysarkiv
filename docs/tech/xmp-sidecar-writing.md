# XMP sidecar writing (#191, A1)

`raw-loader` can now write descriptive metadata into `.xmp` sidecars beside
photos. Nothing in the app calls it yet: the per-catalog switch (off by
default), the conflict and backup settings, the reworked `SidecarWriter`
hook and Library ▸ Metadata ▸ Save to Sidecars come with A2. There is no
schema change.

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
- **The reader doesn't change yet.** `read_xmp_sidecar` and
  `xmp_sidecar_stamps` keep #351's order, so a paired DNG still reads
  `NAME.xmp`. Changing that here would make every rescan of a catalog
  that stored `[NAME.xmp]` stamps for such a DNG see a change and replace
  the sidecar title, caption and keywords the user sees with the DNG's
  embedded ones. A2 decides how to move them over (for example, only
  when the DNG's own sidecar appears). Paired JPEGs aren't catalog
  photos (the library indexes RAW files only, `discover::is_supported`),
  so this only affects DNGs today.
- **Changed since we read it** (decision 4): with
  `SidecarExpectation::Unchanged(stamps)` the write is refused as a
  `Conflict` when the photo's sidecar stamps (#351's size and nanosecond
  mtime per candidate) differ. They are checked before reading, after
  reading and just before the rename, so a change during the write is
  caught too. `SidecarWritten::stamps` are the stamps after the write, for
  the catalog to expect next time. `Any` skips the first check only.
- **Backup** (decision 5): `SidecarBackup::Once` copies an existing sidecar
  to `SIDECAR.pwl-backup` before it is first changed, unless that file
  exists. The reader does not treat backups as sidecars.
- **Atomic:** the bytes go to a hidden temporary file in the same folder
  (`.NAME.xmp.pwl-PID-N.tmp`), which is flushed (`fsync`), keeps the old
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
  (`PWL_XMP_FUZZ_SECONDS`, default 1 s; `PWL_XMP_FUZZ_SEED` replays a
  case).
- File tests cover the file choice, a RAW+DNG pair (stamps as stored,
  writes and conflicts), conflicts, the backup, permissions, a read-only
  sidecar and a read-only folder, links and folders, and concurrent writers
  with a reader that must always see a whole sidecar.
- `library-index` `tests/paired_sidecar.rs` runs a real RAF+DNG pair through
  the catalog: import stores `[NAME.xmp]` stamps for the DNG; a rescan keeps
  its title, keywords and stamps; both photos then write with the stored
  stamps without a false conflict; and the next rescan still shows a sidecar
  title.
