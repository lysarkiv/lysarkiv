# Lightroom import progress (#364)

Import preparation and writing use the same throttled observer as archive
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

No archive schema, settings schema or process version changes. The single
transaction and Library undo step remain.

## Running in the background

Continue in background (or Escape) hides the dialog and leaves the worker
running. Progress already lives in `LightroomState`, so the status bar
(`LightroomStatus`, beside the Export and file-import bars) shows the same
step, count and bar, with Show progress (`lightroom.show`) and Cancel Import
(`lightroom.stop`). `lightroom.cancel` is Continue in background while importing; it still cancels a
read, and the backfill's write still cannot be left. A background import
that is cancelled or fails sets `status-problem` until Dismiss. A finished
one reports in the Library header as before and leaves the dialog closed.
`lightroom.open` and the backfill are disabled while an import runs, and
the menu title says why. Still one transaction and one undo step, with no
partial commits: photos appear when it commits.

**Edits during an import.** The UI writes on its own connection. Reads
can continue under WAL. Opening an up-to-date archive and finding an
already-registered photo in Develop do not take a write lock.
The import's preparation does not hold the write
lock, so edits then are saved normally, and the write step reads each
photo's current state inside its transaction: fill-empty decisions, the
develop policy's "edited here" check and the undo step's before-state all
see those edits. The write step holds SQLite's write lock until it commits
or rolls back. `Library::import_lightroom_observed`
marks it as a long write (`LongWrite`), and the UI thread is marked
`fail_fast_during_long_writes` for the active archive: its busy handler
gives up at once for that archive's import, not another archive's, and
the error reads `LONG_WRITE_BUSY` ("Saving edits is paused while the
Lightroom import saves"), instead of freezing the UI for
the 5 s busy timeout and then failing with "database is locked". Other
threads keep the normal 5 s busy wait. A refused rating or metadata save
leaves the archive unchanged and says why. Develop checks the same
per-window write gate before previews and commits, including direct
slider, crop, spot, mask and preset callbacks. A refused interaction
cancels its uncommitted preview and says the change was not applied.
If the worker acquires the lock between the gate check and the save,
`record` restores the document and history it held before the attempt.
Thus no accepted-looking, unsaved step is left behind when navigating
away. Changes saved before the import takes the lock are visible to the
import's conflict policy. No edit queue or automatic retry is added.

Cancelling Masks or Spots while saving is refused before their undo
loops, leaving the tool open. Each loop also stops if Undo does not
advance history, including a save refused after passing the gate.
Crop input checks the gate before changing the tool session. A refusal
resets its geometry and guides to the saved document; the write-phase
wake does this even without further input, before completion reopens
editing. Done or navigation cannot later save the rejected crop.

An Info field still being typed (never submitted) is kept as a
field-level draft. On completion it is held back for the whole refresh,
so a refilter, selection change or collection update cannot commit it
early. The Library first adopts the imported rows and records the
import's undo step, then applies only the pending field against those
refreshed rows. For example, a pending title keeps a newly imported
caption. Undo follows the actual write order: the title first, then the
import. The draft's photos are found by ID, and those the refresh took
out of the source (a smart collection that no longer matches after the
import) are read from the archive, so the field still reaches them. A
photo no longer in the archive at all is reported instead of dropped
silently. Only this held draft uses the archive: an ordinary commit (for
example a draft left while switching to a source without its photo)
still covers only the photos the source shows, as before. A submitted
field whose save is refused (Return during the write)
is dropped and reports the error, as any failed save does; it is not
retried when the import completes.

The worker also sets a per-window atomic flag at the start of the write
phase. The registry disables archive-edit commands until the result is
drained, including command introspection and native menu enabled states.
`LightroomState.edits-paused` invalidates the menu bindings and displays
the reason with the progress count in the dialog and status area.
Navigation, reopening progress and cancelling remain available.

The ignored `measure_142k_write_phase` release test measured **5.031 s**
from the start of writing through commit for 142,416 synthetic Lightroom
images (142,412 links). This fixture shares three originals: it measures
link-writing throughput, not 142k unique photo inserts, full develop
imports, SMB traffic or the pause on a real archive.

### Quit and archive switches

`catalog.new`, `catalog.open` and
`catalog.recent` call `LightroomState.ask-cancel` once their path is
chosen. The window's close button returns `KeepWindowShown` while an
import runs. These and the `app.quit` command set
`confirm` ("quit" or "switch") and keep the action as `Pending`.
`lightroom.confirm {answer}`: keep forgets it; cancel cancels the import,
and the wake that sees the rollback quits or runs the archive command
again with its path.

On macOS, the app menu's Quit item and Cmd-Q are pointed at `app.quit`.
**Dock Quit and logout (#371).** These send the `quit` Apple Event
(`'aevt'/'quit'`), which AppKit's default handler turns into
`terminate:`. Winit 0.30's application delegate has no
`applicationShouldTerminate:` and cannot be replaced (despite its docs;
rust-windowing/winit#4458), so `quit_event` instead replaces AppKit's
`quit` handler through `NSAppleEventManager`, from an
`NSApplicationWillFinishLaunchingNotification` observer, as Apple
documents. Each event is suspended and goes through `app.quit` on the next
Slint turn; events arriving meanwhile join it. Every one is answered once:
`userCanceledErr` (-128) on Keep Importing, which cancels a logout, or
success just before `quit_event_loop`, after any rollback. `main` answers
any left when the event loop ends. A pending quit wins: an archive switch
asked while quitting is asked, rolling back, or rolled back but not yet
done, or while an event waits for its `app.quit`, is refused, and a waiting event that arrives during Cancel Import
and Switch turns the switch into a quit, so none is left unanswered or
answered no while the app quits. Force Quit, SIGKILL and forced OS
shutdown cannot be confirmed.
The control channel's `app.quit` method still quits directly for harness
cleanup; normal application commands use the confirmation path.
