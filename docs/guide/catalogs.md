## Archives

An archive keeps your Library, edits and culling. Photos stay where they
are; switching archives never moves or deletes them.

Use **File > New Archive...** to choose a folder and name for an empty
archive. The suggested name ends in `.sqlite3`; existing files are never
replaced. **File > Open Archive...** opens an existing Photo Workflow Lab
archive. Both panels are sheets on the Library window and can be cancelled.
Older archives use the normal migrations and backups. Newer archives and
other files are refused without changing their contents.

**File > Open Recent** lists up to eight archives, with their folders.
Missing archives are dimmed and marked *missing*. **Missing Archives...**
explains where they were; reconnect their disks and use **Open Archive...**.
**Clear Menu** clears the list, not the archives or the last launch choice.

The window title names the open archive. **File > Archive Info...** shows
its full path. Each archive has its own `.session`, `.layout`, `.cache/`
and `.luts/` beside it. The default archive stays in Application Support,
and its cache always stays in the normal platform cache folder, also after
switching back to it. Preferences and develop presets are shared.

Switching cancels an import at its normal safe boundary, lets a Move to
Trash finish and record its result, then restarts the app on the new
archive. Other background work follows the normal quit path. Quitting while a
switch waits just quits; the app reopens on the current archive. If restarting
fails, an error window explains what happened and lets you quit and reopen
the app. A second app cannot open an archive already in use. A crash releases
the lock automatically; do not remove its `.lock` sidecar.

In **Settings > At Launch**, choose **Open the last archive** (the default)
or **Always open the default archive**. The separate reopen/import-screen
choice still controls what that archive shows. If the last archive is
missing, the app opens the default and explains why. `--catalog PATH`
overrides both archive choices.
