## Catalogs

A catalog keeps your Library, edits and culling. Photos stay where they
are; switching catalogs never moves or deletes them.

Use **File > New Catalog...** to choose a folder and name for an empty
catalog. The suggested name ends in `.sqlite3`; existing files are never
replaced. **File > Open Catalog...** opens an existing Photo Workflow Lab
catalog. Both panels are sheets on the Library window and can be cancelled.
Older catalogs use the normal migrations and backups. Newer catalogs and
other files are refused without changing their contents.

**File > Open Recent** lists up to eight catalogs, with their folders.
Missing catalogs are dimmed and marked *missing*. **Missing Catalogs...**
explains where they were; reconnect their disks and use **Open Catalog...**.
**Clear Menu** clears the list, not the catalogs or the last launch choice.

The window title names the open catalog. **File > Catalog Info...** shows
its full path. Each catalog has its own `.session`, `.layout`, `.cache/`
and `.luts/` beside it. The default catalog stays in Application Support,
and its cache always stays in the normal platform cache folder, also after
switching back to it. Preferences and develop presets are shared.

Switching cancels an import at its normal safe boundary, lets a Move to
Trash finish and record its result, then restarts the app on the new
catalog. Other background work follows the normal quit path. Quitting while a
switch waits just quits; the app reopens on the current catalog. If restarting
fails, an error window explains what happened and lets you quit and reopen
the app. A second app cannot open a catalog already in use. A crash releases
the lock automatically; do not remove its `.lock` sidecar.

In **Settings > At Launch**, choose **Open the last catalog** (the default)
or **Always open the default catalog**. The separate reopen/import-screen
choice still controls what that catalog shows. If the last catalog is
missing, the app opens the default and explains why. `--catalog PATH`
overrides both catalog choices.
