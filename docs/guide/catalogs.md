## Archives

An archive keeps your photo index, edits and culling. Photos stay where they
are; switching archives never moves or deletes them.

Use **File > New Archive...** to choose a folder and name for an empty
archive. Its name ends in `.lysarkiv`; existing items are never replaced.
**File > Open Archive...** opens a `.lysarkiv` archive. On macOS Finder shows
the archive as one item. Double-click it to open it in Lysarkiv.

The default is `~/Pictures/Lysarkiv.lysarkiv`. It starts empty. Older plain
`.sqlite3` archives, including the old default in Application Support, stay
where they are; Lysarkiv does not open or convert them.

**File > Open Recent** lists up to eight archives, with their folders.
Missing archives are dimmed and marked *missing*. **Missing Archives...**
explains where they were; reconnect their disks and use **Open Archive...**.
**Clear Menu** clears the list, not the archives or the last launch choice.

The window title names the open archive. **File > Archive Info...** shows
its full path. The archive contains its database, offline previews,
thumbnails, LUTs and archive settings. Quit Lysarkiv before copying or
moving an archive, then copy the whole `.lysarkiv` item. Back up the photos
separately. Time Machine skips only the thumbnails that Lysarkiv can
rebuild; it keeps the offline previews. App preferences and develop
presets are shared across archives.

Switching cancels an import at its normal safe boundary, lets a Move to
Trash finish and record its result, then restarts the app on the new
archive. Other background work follows the normal quit path. Quitting while a
switch waits just quits; the app reopens on the current archive. If restarting
fails, an error window explains what happened and lets you quit and reopen
the app. A second app cannot open an archive already in use. A crash releases
the lock automatically; do not remove the `lock` file inside the archive.

In **Settings > At Launch**, choose **Open the last archive** (the default)
or **Always open the default archive**. The separate reopen/import-screen
choice still controls what that archive shows. If the last archive is
missing, the app opens the default and explains why. `--catalog PATH.lysarkiv`
overrides both archive choices.
