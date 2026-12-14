# Lightroom import progress (#364)

Import preparation and writing use the same throttled observer as catalog
reading. `LightroomState` owns the current step, count, elapsed time and
Cancel state, not the dialog view. The UI polls every 100 ms as well as
receiving worker wakes, so a system permission prompt cannot lose the
latest progress or completion. Preparation counts photos and versions;
writing counts matched originals.

`Plan::apply_with_observed` prepares metadata and develop settings before
taking the write lock. `Library::import_lightroom_observed` checks for
cancellation before writing, between photos and immediately before commit.
An error drops the transaction: photos, versions, links, edits, keywords,
collections and sidecar pending markers all roll back together. The UI
never joins a worker from the Cancel callback. A filesystem or SQLite
operation already in progress must return before cancellation takes effect.
The commit itself is atomic: a cancellation arriving after its last
checkpoint can finish as a completed import.

## Orientation without whole-file reads

The old orientation lookup called `RawDecoder::inspect`. rawler mapped the
whole original with `WillNeed` and `Sequential` advice; macOS could fetch
the whole RAW over SMB. The import now uses a seek-based reader with a
128 KiB **total** read budget per call and no mmap or pixel decode:

- TIFF IFD0: NEF/NRW, CR2, ARW/SR2/SRF, DNG, PEF and other TIFF containers.
  ORF/ORI and RW2/RWL use the same bounded IFD reader with their header magic.
- RAF and JPEG: seek past JPEG segments to the Exif TIFF IFD0, without
  reading the preview or even the rest of the Exif segment.
- CR3: seek through a bounded number of BMFF box headers to Canon's
  descriptor UUID and its CMT1 TIFF. No `mdat` payload is read.
- CRW: seek to CIFF heap tables (including tables at the end of the file)
  and read the ImageInfo rotation, skipping raw data and previews.
- Other containers: read at most the remaining budget as a prefix into
  memory, then use the existing maker/decoder metadata readers. This is
  not a whole-file inspect.

Counts, offsets, nesting and total reads are bounded. Values follow normal
inspection: once a header parses, a missing tag, another field type, or a
value outside 1–8 (including an unknown CRW rotation) is upright, and a
SHORT array uses its first value. Only a header that cannot be read or
parsed, or would go over the budget, is absent; the existing conversion then
assumes Lightroom's orientation, as it does for offline originals.
Some uncommon containers can keep metadata outside the prefix, so the
fallback cannot promise orientation for every file.

Known indexed orientation avoids file I/O. Otherwise, each on-disk original
is read once per import, including failed lookups, and reused for its copies.
Lightroom orientation 1 alone is **not** enough to skip the read: the user
may have turned a sideways original back to upright. Reads are skipped when
develop settings are off, the policy keeps the existing develop, or the
original is offline.

## Measurement

`cargo test --release -p raw-loader --lib orientation -- --nocapture`
includes a counting `Read + Seek` wrapper over the reviewed local corpus.
The old column is the byte range advised for prefetch, **not** a measurement
of SMB traffic or actual physical reads:

| Original | Old mmap advice (bytes) | New reader (bytes) |
|---|---:|---:|
| Pentax K10D PEF | 9,561,139 | 246 |
| Fujifilm X-Pro2 RAF | 26,801,696 | 238 |
| Fujifilm GFX 50R RAF | 52,148,704 | 202 |
| Nikon Z 50 NEF (12-bit) | 26,472,394 | 354 |
| Canon EOS 5D CR2 | 12,841,893 | 186 |
| iPhone 16 Pro Max DNG | 10,218,436 | 474 |
| Canon EOS 10D CRW | 7,787,330 | 192 |

These are application reads; SMB and filesystem caching can fetch larger
blocks. There is no network-share timing claim from the local tests. A
synthetic TIFF also puts IFD0 4 MiB into a file and still reads only 30 bytes.
The demo exercises progress and cancellation in both preparation and writing
without using a network share or real photo data.

No catalog schema, settings schema or process version changes. The single
transaction and Library undo step remain.

## Running in the background

Close (or Escape) during an import hides the dialog and leaves the worker
running. Progress already lives in `LightroomState`, so the status bar
(`LightroomStatus`, beside the Export and file-import bars) shows the same
step, count and bar, with Show (`lightroom.show`) and Cancel Import
(`lightroom.stop`). `lightroom.cancel` is now Close; it still cancels a
read, and the backfill's write still cannot be left. A background import
that is cancelled or fails sets `status-problem` until Dismiss. A finished
one reports in the Library header as before and leaves the dialog closed.
`lightroom.open` and the backfill are disabled while an import runs, and
the menu title says why. Still one transaction and one undo step, with no
partial commits: photos appear when it commits.

**Edits during an import.** The UI writes on its own connection. Reads
never block under WAL. The import's preparation does not hold the write
lock, so edits then are saved normally, and the write step reads each
photo's current state inside its transaction: fill-empty decisions, the
develop policy's "edited here" check and the undo step's before-state all
see those edits. The write step holds SQLite's write lock until it commits
or rolls back (seconds on a large catalog). `Library::import_lightroom_observed`
marks it as a long write (`LongWrite`), and the UI thread is marked
`fail_fast_during_long_writes`: its busy handler then gives up at once and
the error reads `LONG_WRITE_BUSY` ("the catalog is saving a Lightroom
import; try again when it has finished"), instead of freezing the UI for
the 5 s busy timeout and then failing with "database is locked". Other
threads keep the normal 5 s busy wait. A failed rating or metadata save
leaves the catalog unchanged and says why; a develop edit stays in memory
and is saved with the next change (`edit not saved: …` until then). No
queue, retry or lock-free staging was added.

**Quit and catalog switches.** `catalog.new`, `catalog.open` and
`catalog.recent` call `LightroomState.ask-cancel` once their path is
chosen. The app menu's Quit item (muda's `terminate:`, which cannot be
refused) is pointed at the `app.quit` command, and the window's close
button returns `KeepWindowShown`, while an import runs. All three set
`confirm` ("quit" or "switch") and keep the action as `Pending`.
`lightroom.confirm {answer}`: keep forgets it; cancel cancels the import,
and the wake that sees the rollback quits or runs the catalog command
again with its path. Shutdown itself cancels a running import and waits
for its rollback (Dock Quit or logout still send `terminate:` directly;
the open transaction is then never committed). The control channel's
`app.quit` method still quits at once, for the demo harness.
