## Archive switching (#333)

`apps/desktop/src/catalogs/` owns archive selection, recent archives,
app-wide archive preference keys, and the lifetime lock. File's New/Open
commands use asynchronous sheets in `library/picker.rs`, including its
one-panel guard and the headless picker seam. No schema or process version
changes.

Switching restarts the process with Unix `exec` after the normal quit
path. It does not rebuild the Editor in-process: quit deliberately leaves
stalled read workers behind and closes a process-wide write gate. Reusing
either in a new Editor would risk crossing archive boundaries. Exec keeps
the PID and control directory, but replaces every old worker and global.
Session/layout/cache/LUT paths follow the selected archive; presets and
preferences stay app-wide. The default archive is recognised by canonical
path, so a restart onto it (always with `--catalog`) keeps the platform
cache folder.

Before quitting, the destination is exclusively locked, checked read-only
for Lysarkiv tables and supported component versions, then opened by the normal
migration runner, with its normal backups. New uses `create_new`, never
truncation, even if a save panel offers to replace an existing file.
The UI cancels photo imports through `stop_import`, waits for them to
settle, and drains Move to Trash through its archive commit before exiting
the event loop. Indexing and rendering then use the normal quit grace.
Only that settled exit execs: if the user quits while a switch waits, the
destination lock is dropped and the app quits normally. A New that fails
after creating its file removes that file (checked by device/inode), so a
retry is not refused as "existing".

The OS advisory lock is on a canonical-path `.lock` sidecar, never a PID
claim. Its descriptor is normally close-on-exec. Only the destination
descriptor is passed across exec; startup validates its PID, path and
device/inode before adopting it. The old lock stays close-on-exec until
replacement, so old workers cannot outlive ownership even briefly.
Failed exec unwinds both locks and shows
only an error window, not an archive-less Editor. A failed open after
restart does the same. A crash releases advisory locks without deleting
the sidecar, avoiding an unlink/recreate race. Network filesystems must
support advisory locking.

`catalog.launch`, `catalog.last`, and `catalog.recent` live in the existing
preferences file. Paths are JSON encoded, including spaces, quotes and
newlines. Archive writes preserve other settings verbatim. The main
preferences writer reads these keys afresh, so an appearance/overlay
change cannot restore an old recent list or erase an archive launch choice.
No preference version is taken.
