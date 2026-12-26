## Opening photos and the archive

Lysarkiv opens the camera RAW files rawler decodes, such as Canon
CR2 and CRW, Nikon NEF, Fujifilm RAF and Pentax PEF (see
[Supported cameras and files](../../README.md#supported-cameras-and-files)).

- **File ▸ Import Photos…** (Shift-Cmd-I) brings photos from a memory
  card or a folder into the archive; see
  [Importing photos](#importing-photos). The empty Library's **Import
  Photos…** and **+** on FOLDERS open it too. From a terminal, pass a folder to open
  it in the Library (and add it to the archive), or one RAW file to open it
  straight in Develop:

  ```sh
  photo-workflow-desktop [--catalog ARCHIVE_PATH] [RAW_PATH | FOLDER]
  ```

  **File ▸ Open Files…**, and opening a RAW by path, open the photo's
  current version if it is already in the archive.

- On macOS, the app remembers the window's size, position, screen, and
  whether it was zoomed (maximized) or full screen. This is shared across
  archives, including when you open a photo or folder directly. If the
  old frame no longer fits, the window opens at its preferred size (or
  as large as fits) on the main screen.
- Opened without a photo or folder, the app **reopens where you left
  off**: the same view, source, filter,
  selection and grid scroll. It keeps them next to the archive
  (`ARCHIVE_PATH.session`) whenever they change and at quit, so a crash
  still restores.
  - A folder or volume that is gone, offline or not responding gives
    way to **All Photos**, with a note on the status line. A collection or keyword
    that was deleted does too.
  - If the current photo is gone, the nearest one in the source is
    selected instead.
  - Compare reopens on the same select and candidate, including two
    versions of the same photo. Survey reopens on the same photos. If
    a photo was removed or is hidden by the filter, the grid opens
    instead with the remaining photos selected.
  - Develop and the Loupe remember the zoom and where you were in the
    photo. A different photo, or one whose shape changed through
    cropping or rotation, opens at Fit.
  - **Lysarkiv ▸ Settings…** (**Cmd-,**) has an **At Launch**
    section. **Show the import screen** opens **File ▸ Import Photos…**
    at launch instead; **Reopen where I left off** is the default.
    The choice applies to every archive.
  - Without a session to reopen, the app bundle opens the Library. A
    source-checkout run on the default archive, without an explicit
    `--catalog`, opens the reviewed Pentax K10D fixture in Develop.
- Lysarkiv reads originals without writing edits into them. If you choose **Move
  to Trash** in the photo removal dialog, it moves files to the Mac's Trash
  or to a holding folder on a share. **Delete Permanently…** requires a
  separate confirmation and cannot be undone. See [Culling](culling.md#deleting-rejected-photos).
  Your work lives in the
  **archive**, a SQLite file: the Library's index, culling, and every
  photo's develop settings and undo history. It defaults to
  `~/Library/Application Support/Lysarkiv/catalog.sqlite3`; pass
  **File > New Archive...** to try things in a throwaway one, or pass
  `--catalog /tmp/try.sqlite3`. See [Archives](catalogs.md) for opening,
  switching, recent archives and the At Launch choice.
- If you used the app under its old name, quit the old build before opening
  Lysarkiv. On macOS, Lysarkiv moves the `Photo Workflow Lab` folder in
  `~/Library/Application Support` to `Lysarkiv`, keeping its archives,
  preferences, presets, LUTs and film packs together. If the new folder
  already exists, it is used and the old folder is left alone. If the move
  fails, the app keeps using the old folder and logs why. Thumbnails can be
  rebuilt, and macOS may ask again for access to files and folders.
- Thumbnails are cached in `~/Library/Caches/Lysarkiv/` (in
  `ARCHIVE_PATH.cache/` with an explicit `--catalog`), never next to the
  originals. Panel layout is kept in `ARCHIVE_PATH.layout`, the last
  session in `ARCHIVE_PATH.session` and imported LUTs in
  `ARCHIVE_PATH.luts/`.

### Importing photos

**File ▸ Import Photos…** (Shift-Cmd-I) opens the import sheet.

- **FROM** lists connected memory cards first, then other disks and
  shares, then the folders you imported from before (**RECENT**).
  **Choose Folder…** picks any folder. A card is listed as soon as the
  sheet opens if you have not chosen anything else. **Include
  Subfolders** (on) lists the folders inside the source too.
- The photos appear as they are found, grouped by the day they were
  taken, with their thumbnails. Every photo starts checked: click one (or
  its checkbox) to leave it out, or use **Check All** and **Uncheck
  All**. The line above says how many photos there are, their size, how
  many are already in the archive and what was skipped, for example
  *214 photos, 5.2 GB, 12 already in the archive, 3 videos and 2 other
  files skipped*. Videos and other files are never imported.
- A photo already in the archive is dimmed, unchecked and marked
  *Already in the archive* in Add; it cannot be checked.
- In Add, a photo you left unchecked when you added from this folder
  before starts unchecked and is marked *Left out before* (the line above
  counts them too); check it to add it now. What you
  leave out stays out of the archive, also when the folder is shown
  again from FOLDERS, checked or its card is connected again; the
  status line then says, for example, *12 photos left out by an earlier
  import*. With **Include Subfolders** off, so do the photos in its
  subfolders until you import them, unless a subfolder already has
  photos in the archive. Removing the folder from the archive forgets
  what was left out.
- **Add** brings the checked photos into the archive where they are: nothing is
  copied, moved or changed, and the source folder appears in
  [FOLDERS](library.md#folders).
- **Copy** copies the checked photos into a folder first and adds
  the copies; the card or folder you copy from is only read. Copy is
  chosen for a memory card and Add for anything else; the sheet
  remembers what you last used for each kind of source.
- **Add N Photos** or **Copy N Photos** (or **Return**) imports and
  closes the sheet; **Cancel** (or **Esc**) closes it without importing.
  The Library then shows **ARCHIVE ▸ Previous Import**, filling in as the
  photos are read, and a bar at the bottom shows the progress. **Cancel**
  on the bar stops the import: the photos taken in so far stay.
  **Dismiss** hides the bar once it has finished.
- **Previous Import** always shows the last import's photos, also after
  the app is restarted.

#### Copying from a card

With **Copy**, the sheet shows where the copies go:

- **Destination**: the folder the copies go into (**Choose…**);
  `~/Pictures` at first, then the last one you used. It appears in
  [FOLDERS](library.md#folders) with the copies.
- **Organise**: **By date** puts each photo in a folder of the day it
  was taken, `{YYYY}/{YYYY}-{MM}-{DD}` (for example
  `2026/2026-12-12`); edit the template to change it. **Into one
  folder** puts them all in the folder you name (*Imported* at first).
  **Keep the source's folders** copies the folders under the source as
  they are.
- **Rename**: **Original names**, or **Rename** with a template,
  `{date}-{original}` at first. The extension is always kept. Organise
  and Rename use the export's tokens; see
  [File-name templates](export.md#file-name-templates).
- **Preview** shows where the first photo would go.
- **Eject after import** (for a card, off each time) ejects the card
  once every photo and sidecar was copied and checked.

The choices are remembered. Every copy is written to a hidden temporary
file, read back and compared with the original (SHA-256) and only then
given its name, so an unplugged card or a full disk never leaves a
half-written photo behind. An existing file is never overwritten: a
different file of the same name makes the copy *IMG_0001-1.CR3*, and a
byte-identical one is kept and added to the archive instead of copied again. A
photo's XMP sidecar (*IMG_0001.xmp* or *IMG_0001.CR3.xmp*) is copied
with it. The import first checks the destination has room for all the
photos.

A photo is marked *Already imported* and starts unchecked when the
archive holds a photo with the same file name and size, taken at the
same time and with the same content where both are known; you can still
check it. Copied photos renamed by a template are not recognised this
way, but copying one again finds the identical file and adds nothing.

**Cancel** on the bar stops at once: the photo being copied is abandoned
and its partial copy removed, the photos already copied and checked stay
in the archive, and nothing half-copied is left. When it ends the bar says
what happened, for example *Copied 212 photos from EOS_DIGITAL to
~/Pictures, 2 failed: IMG_0040.CR3 (…)*. Photos that failed are not added
to the archive, and the card is not ejected if any photo or sidecar failed.

When a card is put in while the sheet is closed, the bar at the bottom
offers it: *EOS_DIGITAL connected* with **Import…** and **Dismiss**.
Nothing opens by itself.
