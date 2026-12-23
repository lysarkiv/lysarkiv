# File metadata freshness (#191)

Library schema v16 adds `photo_sidecars`, keyed by photo id and relative
sidecar name, with byte size and nanosecond mtime. The indexer stats all
existing candidates in the reader's precedence order (`NAME.xmp`, `NAME.XMP`,
`NAME.EXT.xmp`), including invalid packets, and compares sorted stamps on
each scan. A sidecar-only change replaces `details_json`, `descriptive_json`
and file-origin keyword assignments in a transaction. Archive overrides,
culling, image fingerprints, thumbnails and previews are untouched.

The table is separate from capture metadata so the later sidecar writer can
add an independent last-written stamp. Names remain relative when folders
move; cascading deletion follows the photo. The table does not imply
permission to write, choose a conflict policy, or skip a one-time backup.
Those are later per-archive options.

Extractor version 6 refreshes old metadata once, including embedded XMP GPS
and initial sidecar stamps. GPS precedence is sidecar XMP, embedded XMP, EXIF;
the EXIF fallback is retained separately so removing a sidecar restores it.
The bounded, project-owned reader accepts XMP degree/minute or
degree/minute/second coordinates and rational altitude with altitude reference.
Malformed or out-of-range positions are absent; no new parser dependency.

`photos.import_file_culling` persists the import choice for pending photos.
It defaults to 0: only an import with the option ticked sets it, so folder
scans, rescans and other registrations never adopt. First metadata insertion
may adopt standard label names and 1–5 stars only, and only for an unreviewed
photo whose respective archive value is empty. Adoption does not set
`culled_unix_ms`, so the photo stays unreviewed and move detection and relink
do not treat adopted marks as work of its own.
Later refreshes never adopt culling. The desktop stores the checked-by-default
option in its existing archive-specific import settings file, not the
develop settings schema.
