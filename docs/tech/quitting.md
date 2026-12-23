### Quitting (#234)

Quitting used to join every background thread, so it waited for whatever
decode or render was in flight: about 2.5 s with a photo just opened in
Develop and up to 3.3 s while developed thumbnails rendered (release,
load 40–60). It is now prompt whatever is in flight, with a 300 ms budget
in release, in two phases (`apps/desktop/src/quit.rs`):

1. **Stop.** Each owner of threads has `stop_threads`, which signals its
   threads (cancel flags, closed queues, stop commands) and hands over
   their `JoinHandle`s without waiting: the Library (indexer and its
   background synchronisations, thumbnail loader, developed-thumbnail
   renderer, Survey, offline previews, Lightroom thumbnails, volume
   monitor), export and the Develop pools. `shutdown` is `stop_threads`
   plus joining, for tests and `--commands`.
2. **Wait, then leave.** The app waits one shared grace (`quit::GRACE`,
   120 ms) for all of them together, logs the names of those still
   running (`quit: left 1 running: develop-open`) and exits without them.
   Then it closes the write gate (below) and logs each step's time
   (`quit: shut down in 121 ms (ui 0, stop 0, wait 120, writes 0)`) and
   the total once everything is dropped (`quit: released in 122 ms`).

Cancellation reaches into the long work so most threads finish inside the
grace: `RawDecoder::decode_with` checks its flag before reading the file
and between rawler's stages, `MosaicSource::with_options_cancellable`
before developing and in the lateral chromatic aberration loop (its
slowest part: 1.4 s of a GFX 50R's 2.4 s), and render-core's
`develop_source` between the decode and the develop and after the clarity
base. A read stuck in the kernel (a stalled volume) cannot be interrupted;
it is simply left.

Leaving a thread is safe because of what it can be doing:

- **Reading or decoding** (the thumbnail loader, which only reads cached
  JPEGs; the Develop pools, which write nothing): nothing to lose. The
  thumbnail loader also checks its closed queue after each read, so a
  stopped worker sends nothing more.
- **Writing a file**: every write of the thumbnail store
  (`write_atomically`: thumbnails, previews, developed thumbnails) and of
  exports (`export::write::place`) enters `render_core::writes::WRITES`
  and writes a temporary file renamed into place. Quitting closes the
  gate (`WriteGate::close`), waiting up to 2 s for writes already under
  way; a write that has not started is refused (`Interrupted`, or
  `ExportError::Cancelled`). A file is therefore whole or absent, never
  half written; a write still going after those 2 s (a stalled volume)
  can at worst leave its hidden temporary file, never a final name.
- **An archive transaction** (the indexer, offline previews, Lightroom
  thumbnails): SQLite rolls back a transaction that never committed when
  the archive is next opened. A thumbnail written but not yet recorded is
  an orphan file the next scan overwrites under the same key, as after a
  crash or a cancelled scan.
- **Moving thumbnails between the cache and the durable store** (the
  offline pass, when a volume's thumbnail keeping changes): the files and
  the archive rows naming their storage must change together, or a row
  would name a folder without its file. Each batch holds one write of the
  gate from its first move to the transaction recording it, so quitting
  waits for both or neither. A batch is small (`MOVE_BATCH`, 32 files)
  and stops moving after 250 ms, on cancel, or when a copy across disks
  is refused, and records what it moved, so it fits well inside the 2 s
  the gate waits.
  Lookups are tolerant as well, for a crash or a write past those 2 s:
  `ThumbnailStore::load`, `contains` and `entry_path` look for an
  embedded or Lightroom thumbnail in the other storage when it is missing
  from its own (one extra look, only on a miss), and `load` moves a file
  found there back to where its row says, so the next pass, which goes by
  the rows, keeps it where the volume's keeping wants it.
  `offline_quit.rs` closes the gate as the first files move and checks
  that every row names a folder holding its file.

A Lightroom import runs as one transaction. App-menu Quit, Cmd-Q, window
close, Dock Quit, logout and archive switches first ask **Cancel
import?**. Confirming cancels the import and waits for its rollback,
rather than letting it finish and commit. Dock Quit and logout arrive as
the `quit` Apple Event; see
[Dock Quit and logout](lightroom-import-progress.md#quit-and-archive-switches).
Before #371 they ran AppKit's `terminate:`, which exits inside the event
loop, so this shutdown sequence did not run for them at all.
On quit, an unfinished import is abandoned and rolled back, with nothing
partly committed and no resume on the next launch. Normal shutdown
cancels its worker and waits for rollback. Force Quit and SIGKILL leave
the open transaction for SQLite to roll back when the archive next opens.

The loaders' `Drop` no longer joins either (the developed-thumbnail
renderer, Survey's loader, the thumbnail loader): dropping one with a
decode stuck in a read returns at once, which
`dropping_the_*_does_not_wait_for_a_stuck_*` check with a FIFO standing in
for the RAW.

The control demo times each launch's quit from `app.quit`'s 100 ms delay
to the process's exit, prints it with the app's `quit:` lines and fails
the step over budget: 300 ms for a release build, 3 s for the debug build
it runs (generous, for loaded machines).

Measured (release, M2, load 75–115; external wall time from the quit to
the process's exit; three runs each):

| In flight | Before | After |
|---|---|---|
| Nothing | 19–25 ms | 14–22 ms |
| First scan of 30 RAWs | 385–806 ms | 94–104 ms |
| A photo just opened in Develop | 2162–3147 ms | 182–196 ms |
| Survey of 30 photos | 183–328 ms | 12–22 ms |
| Developed thumbnails after a paste | 2287–3320 ms | 147–152 ms |
| Export at original size | 1004–1785 ms | 21–32 ms |
