# User guide

How to use Photo Workflow Lab, view by view. The [README](../README.md)
has the short version; [Development](development.md) covers building and
tooling.

Keys are given as on macOS: **Cmd** is Ctrl and **Option** is Alt on other
platforms. Every menu item and key runs a named command (`cull.flag`,
`view.zoom`, …); `photo-workflow-desktop --commands` prints them all, with
their menus and keys, as JSON.

- [Opening photos and the catalog](#opening-photos-and-the-catalog)
- [Library](#library)
- [Collections](#collections)
- [Keywords](#keywords)
- [Culling](#culling)
- [Loupe](#loupe)
- [Info panel](#info-panel)
- [Compare](#compare)
- [Survey](#survey)
- [Develop](#develop)
- [Crop & Straighten](#crop--straighten)
- [Spot Removal](#spot-removal)
- [Copying, pasting and resetting settings](#copying-pasting-and-resetting-settings)
- [Export](#export)
- [Panels, layout and appearance](#panels-layout-and-appearance)
- [Help and the command line](#help-and-the-command-line)
- [Keyboard shortcuts](#keyboard-shortcuts)
- [Menus](#menus)

## Opening photos and the catalog

Photo Workflow Lab opens the camera RAW files rawler decodes, such as Canon
CR2 and CRW, Nikon NEF, Fujifilm RAF and Pentax PEF (see
[Supported cameras and files](../README.md#supported-cameras-and-files)).

- **File ▸ Import Photos…** (Shift-Cmd-I) brings photos from a memory
  card or a folder into the catalog; see
  [Importing photos](#importing-photos). The empty Library's **Import
  Photos…** and **+** on FOLDERS open it too. From a terminal, pass a folder to open
  it in the Library (and catalogue it), or one RAW file to open it
  straight in Develop:

  ```sh
  photo-workflow-desktop [--catalog CATALOG_PATH] [RAW_PATH | FOLDER]
  ```

- Opened without a photo or folder, the app **reopens where you left
  off**: the same view (the grid, the Loupe or Develop), source, filter,
  selection and grid scroll. It keeps them next to the catalog
  (`CATALOG_PATH.session`) whenever they change and at quit, so a crash
  still restores.
  - A folder or volume that is gone, offline or not responding gives
    way to **All Photos**, with a note on the status line. A collection or keyword
    that was deleted does too.
  - If the current photo is gone, the nearest one in the source is
    selected instead.
  - Develop and the Loupe open the photo as a click would, at Fit (the
    zoom is not kept). Compare and Survey come back as the grid, with
    their photos selected.
  - **Photo Workflow Lab ▸ Settings…** (**Cmd-,**) has an **At Launch**
    section. **Show the import screen** opens **File ▸ Import Photos…**
    at launch instead; **Reopen where I left off** is the default.
    The choice applies to every catalog.
  - Without a session to reopen, the app bundle opens the Library. A
    source-checkout run opens the reviewed Pentax K10D fixture in
    Develop.
- Originals are only read, never written. The one exception is **Move to
  Trash** (Photo ▸ Delete Rejected Photos… and Remove Photo…), which moves
  files to the Trash when you ask, never deletes them, and can be undone.
  Everything else lives in the
  **catalog**, a SQLite file: the Library's index, culling, and every
  photo's develop settings and undo history. It defaults to
  `~/Library/Application Support/Photo Workflow Lab/catalog.sqlite3`; pass
  `--catalog /tmp/try.sqlite3` to try things in a throwaway one.
- Thumbnails are cached in `~/Library/Caches/Photo Workflow Lab/` (in
  `CATALOG_PATH.cache/` with an explicit `--catalog`), never next to the
  originals. Panel layout is kept in `CATALOG_PATH.layout`, the last
  session in `CATALOG_PATH.session` and imported LUTs in
  `CATALOG_PATH.luts/`.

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
  many are already in the catalog and what was skipped, for example
  *214 photos, 5.2 GB, 12 already in the catalog, 3 videos and 2 other
  files skipped*. Videos and other files are never imported.
- A photo already in the catalog is dimmed, unchecked and marked
  *Already in catalog* in Add; it cannot be checked.
- In Add, a photo you left unchecked when you added from this folder
  before starts unchecked and is marked *Left out before* (the line above
  counts them too); check it to add it now. What you
  leave out stays out of the catalog, also when the folder is shown
  again from FOLDERS, synchronised or its card is connected again; the
  status line then says, for example, *12 photos left out by an earlier
  import*. With **Include Subfolders** off, so do the photos in its
  subfolders until you import them, unless a subfolder already has
  photos in the catalog. Removing the folder from the catalog forgets
  what was left out.
- **Add** catalogues the checked photos where they are: nothing is
  copied, moved or changed, and the source folder appears in
  [FOLDERS](#folders).
- **Copy** copies the checked photos into a folder first and catalogues
  the copies; the card or folder you copy from is only read. Copy is
  chosen for a memory card and Add for anything else; the sheet
  remembers what you last used for each kind of source.
- **Add N Photos** or **Copy N Photos** (or **Return**) imports and
  closes the sheet; **Cancel** (or **Esc**) closes it without importing.
  The Library then shows **CATALOG ▸ Previous Import**, filling in as the
  photos are read, and a bar at the bottom shows the progress. **Cancel**
  on the bar stops the import: the photos taken in so far stay.
  **Dismiss** hides the bar once it has finished.
- **Previous Import** always shows the last import's photos, also after
  the app is restarted.

#### Copying from a card

With **Copy**, the sheet shows where the copies go:

- **Destination**: the folder the copies go into (**Choose…**);
  `~/Pictures` at first, then the last one you used. It appears in
  [FOLDERS](#folders) with the copies.
- **Organise**: **By date** puts each photo in a folder of the day it
  was taken, `{YYYY}/{YYYY}-{MM}-{DD}` (for example
  `2026/2026-12-12`); edit the template to change it. **Into one
  folder** puts them all in the folder you name (*Imported* at first).
  **Keep the source's folders** copies the folders under the source as
  they are.
- **Rename**: **Original names**, or **Rename** with a template,
  `{date}-{original}` at first. The extension is always kept. Organise
  and Rename use the export's tokens; see
  [File-name templates](#file-name-templates).
- **Preview** shows where the first photo would go.
- **Eject after import** (for a card, off each time) ejects the card
  once every photo and sidecar was copied and checked.

The choices are remembered. Every copy is written to a hidden temporary
file, read back and compared with the original (SHA-256) and only then
given its name, so an unplugged card or a full disk never leaves a
half-written photo behind. An existing file is never overwritten: a
different file of the same name makes the copy *IMG_0001-1.CR3*, and a
byte-identical one is kept and catalogued instead of copied again. A
photo's XMP sidecar (*IMG_0001.xmp* or *IMG_0001.CR3.xmp*) is copied
with it. The import first checks the destination has room for all the
photos.

A photo is marked *Already imported* and starts unchecked when the
catalog holds a photo with the same file name and size, taken at the
same time and with the same content where both are known; you can still
check it. Copied photos renamed by a template are not recognised this
way, but copying one again finds the identical file and adds nothing.

**Cancel** on the bar stops at once: the photo being copied is abandoned
and its partial copy removed, the photos already copied and checked stay
catalogued, and nothing half-copied is left. When it ends the bar says
what happened, for example *Copied 212 photos from EOS_DIGITAL to
~/Pictures, 2 failed: IMG_0040.CR3 (…)*. Photos that failed are not
catalogued, and the card is not ejected if any photo or sidecar failed.

When a card is put in while the sheet is closed, the bar at the bottom
offers it: *EOS_DIGITAL connected* with **Import…** and **Dismiss**.
Nothing opens by itself.

## Library

![The Library grid](img/library.jpg)

The Library indexes the folder in the background and shows a thumbnail
grid as thumbnails arrive: first the RAW files' embedded previews, then
thumbnails developed with each photo's settings, cropped and rotated like
the developed photo. A file with no embedded preview that the app can
develop, such as an iPhone ProRAW DNG or a film scanner's DNG, shows
**Developing…** and then a thumbnail developed with the default settings.
While its drive or share is away it keeps the last thumbnail it showed,
even if its settings change meanwhile.
A RAF shot at an in-camera aspect such as 1:1 shows that crop until it is
changed. The header shows the source and the photo
count.

**The sidebar**

The Library sidebar, left of the grid, lists the **sources** the grid can
show; click one (or use **Up**/**Down** and **Enter** in the sidebar) to
show it. **Tab** in the grid (or **Library ▸ Show Library Sidebar**) hides
and shows it; drag its edge to widen it. Click a section's heading to
fold it. The Library remembers all of this with the layout.

- **CATALOG**: **All Photos** (every photo in the catalog), the
  **Quick Collection** and, while any photo is missing, **Missing
  Photos**.
- **FOLDERS**: every catalogued folder, grouped by the disk or share it is
  on; see [Folders](#folders).
- **COLLECTIONS**: your [collections](#collections) and the sets that
  group them. **+** on the heading makes a new one.
- **KEYWORDS**: your [keyword tree](#keywords), with how many photos have
  each keyword (or one below it) and checkboxes for the selection. The
  magnifier on the heading filters the tree; **+** makes a keyword.

**Folders**

FOLDERS lists each volume (*This Mac*, a disk, a share) with the folders
you have catalogued on it, and their subfolders below them (**▸** opens
one). The counts include subfolders' photos. A folder you open or add
inside one already catalogued is shown inside it; a folder added around
catalogued ones becomes their parent. **+** on the heading opens
[Import Photos…](#importing-photos), which adds folders to the catalog.

- Click a folder to show it; it is scanned again for new and removed
  photos. Click a volume to see every catalogued photo on it, straight from
  the catalog.
- **Library ▸ Include Subfolders** (also **Subfolders** in the header)
  decides whether a folder shows its subfolders' photos too. It is on
  until you turn it off, for as long as the app runs.
- **Library ▸ Synchronize Folder** (or **Synchronize** on a row's
  right-click menu) reads a folder, or every catalogued folder of a
  volume, again in the background: new photos are added and removed ones
  marked missing.
- When a disk or share connects, its catalogued folders are synchronised
  in the background. Background reading is slow on purpose and waits
  while you open a folder; three dots turn on the volume's row while it
  runs (they stand still with **Reduce Motion**).
- An unplugged disk or share stays in the list, dimmed and marked
  *offline*; a folder no longer found is marked *missing folder*. Its
  right-click menu has **Connect** for a share, **Show in Finder**,
  **Synchronize**, **Include Subfolders** and, on a volume, **Rename…**
  (the name this app shows; the disk keeps its own).
- Click the source's name in the header to find its row in the sidebar.

**Missing photos and relinking**

A photo whose file is no longer where the catalog says shows *MISSING*,
with its thumbnail, culling and edits. (A photo on a disk or share that is
just not connected is *OFFLINE* instead, and comes back by itself.)
Relinking points the catalog at where the files are now. Each photo keeps
its place in the catalog, so its flags, ratings, edits, keywords,
collections and cached previews follow it. Nothing on disk is changed.

The usual case is moving a folder to a NAS. Copy it to the share (in the
Finder or with `rsync`), put the local copy in the Trash, and let both be
scanned: the share when it connects or you synchronise it, the local
folder when you open or synchronise it. The Library then notices that the
missing photos and the share's new copies are the same files, and a
banner above the grid asks *"Rome moved to NAS ▸ 2024 ▸ Rome? 214 missing
photos match."* (The status line says *1 move to review*, also from
**Library ▸ Review Detected Moves…**.)

- **Review…** shows the plan: how many photos were found, how many differ,
  and what happens to the share's copies. **Relink** applies it.
- When some of the photos also have copies in another catalogued folder,
  the banner says so (*"Copies also in NAS ▸ Selects."*). The folder that
  holds the most of them is proposed, and Review…'s **To** list offers
  the others.
- **Dismiss** stops asking about that move.
- Nothing is relinked without asking.

To point the catalog at a folder yourself:

- **Library ▸ Find Missing Folder…** (or the right-click menu of a folder
  with missing photos) asks where the folder is now.
- **Library ▸ Locate…** asks where the selected photos are now.

A dry run comes first, on a background thread, and the sheet shows the
result before anything changes:

- **Found**: the same relative path or name, the same size and content,
  and the same capture time when both are known.
- **Found by name**: the same file name elsewhere below the folder you
  picked.
- **Differs**: a file with the right name that is not the same photo.
  These are left alone.
- **Not found**.
- **Catalogued twice**: when the copy is already in the catalog, the two
  become one. The missing photo's work is kept, and the copy's own row
  goes, unless the copy has culling or edits of its own. Then the sheet
  offers **Keep the older photos' work** or, by default, leaves both.

A folder you relink to that is not catalogued yet becomes catalogued.

**Library ▸ Show Missing Photos** (or **Missing Photos** in CATALOG) shows
every missing photo.

**Library ▸ Remove from Catalog…** takes the selected photos out of the
catalog, and with them their culling, edits, keywords and collection
memberships. The files stay on disk. The confirmation says what would be
lost. A folder's or volume's right-click menu removes it with everything
below it; Missing Photos' menu has **Remove All from Catalog…**. A removed
photo whose file is still there stays out of the catalog when its folder is
synchronised or opened again; to bring it back as a new photo, check it in
**File ▸ Import Photos…**, where it is marked *Left out before*. Relinking and removing are each one undo
step; **Edit ▸ Undo** restores a removal while the app is open.

**Selecting**

- **Arrow keys**, **Home**/**End** and **PageUp**/**PageDown** move the
  selection; **Shift** extends it.
- A click selects, **Cmd-click** adds or removes a photo, and **Cmd-A**
  (Edit ▸ Select All) selects all.
- **Esc** reduces a multiple selection to the current photo.

**Opening**

- **E**, **Space** or **Enter** opens the selected photo in the
  [Loupe](#loupe).
- **D** or a double-click opens it in [Develop](#develop) with its saved
  settings.
- **C** [compares](#compare) two photos and **N** [surveys](#survey) the
  selection.
- **G** or **Esc** in any other view returns to the grid, with the same
  scroll position and selection.

**Filtering**

The filter bar above the grid narrows it by flag (**Picked**,
**Unflagged**, **Rejected**), a minimum star rating, colour labels, and
**Unreviewed** (photos never culled). The groups combine; click a chip
again to turn it off. **View ▸ Filter** has the same choices and **Clear
Filter**.

The availability menu beside them shows only the photos that are
**Online**, **Offline**, **Missing**, **Available offline** (here now or
with an offline preview, so they can be viewed while away) or **Thumbnail
only** (on a disk or share, with no offline preview: away, they show only
their thumbnail).

The **Search** field filters as you type: every word must appear, in any
case, in the file name, title, caption or keywords (with the levels above
them, and their synonyms). Keywords whose name or synonym matches what you type appear beside
it as **+ keyword** chips (with the levels above in brackets when two
keywords share a name, e.g. *Georgia (Places)*); click one, or press
**Tab** for the first, to filter on that keyword instead. A keyword chip
also finds the photos with a keyword below it. Keywords you filter on show
as chips with **×**; click to remove. **Return** leaves
the field with the filter in place, and **Esc** clears it (or, when it is
empty, leaves it).

The filtered grid is the photo sequence: arrow keys in the grid, Left and
Right in the Loupe and Develop, auto-advance and the filmstrip all follow
it. The filter is kept per source until the app quits.

## Collections

A **collection** is a named group of photos, kept in the catalog: picking
a book's photos, a client's selects, a trip's best. A photo can be in any
number of collections, and taking it out of one never touches the file or
its other collections. **Collection sets** group collections (and other
sets) in the sidebar; a set holds no photos of its own, and showing one
shows every photo of the collections in it.

- **Library ▸ New Collection…** (**Cmd-N**) asks for a name and the set to
  put it in, and can add the selected photos, move the Quick Collection's
  photos into it, and make it the target collection. **New Collection
  Set…** makes a set.
- Right-click a collection in the sidebar to set it as the target
  collection, add the selected photos, rename it, move it to another set
  or delete it (after asking). A set's menu adds a collection or set
  inside it.
- **The target collection** is the one **B** adds to; it shows **●** in
  the sidebar, and every photo in it shows **●** on its thumbnail, in the
  filmstrip, in Survey and on the Loupe's and Develop's culling chip. It
  starts as the **Quick Collection**; **Library ▸ Target:** shows which it
  is.
- **B** puts the selected photos (in the grid), the photo shown (Loupe,
  Develop, Compare's active side) or the active photo (Survey) in the
  target collection, or takes them out when they are all in it already.
  **Shift-B** does the same and moves on to the next photo, so you can
  pick a book's photos with one key. In the crop, spot and mask tools B
  does nothing: leave the tool first.
- **Library ▸ Add to Collection…** opens a list of collections: type to
  filter it, **Up**/**Down** and **Enter** (or a click) to add the photos.
- With a collection shown in the grid, **Delete** or **Backspace** takes
  the selected photos out of it; they stay in the catalog and on disk.
- **Library ▸ Clear Quick Collection** empties the Quick Collection.
- The [Info panel](#info-panel) lists the photo's collections; **×**
  takes it out of one and **+** opens Add to Collection….
- Every change (adding, removing, creating, renaming, moving, deleting) is
  one Library undo step: **Cmd-Z** in the grid undoes it.

### Smart collections

A **smart collection** holds no photos of its own: it shows whichever
photos match its rules now, such as "five stars, captured in the last 12
months" or "has the keyword Places › Denmark and is not rejected". It
shows in COLLECTIONS with a gear (⚙) and a count that keeps up as you
rate, flag, keyword or add photos.

- **Library ▸ New Smart Collection…**, the **+** menu beside COLLECTIONS, or a
  set's **New Smart Collection Inside…** opens the rules editor. Name it,
  choose the set it goes in, and whether it matches **all** or **any** of
  the rules.
- Each rule is a row: a field, how it compares, and a value. **+** adds a
  rule after the row and **−** removes it; **Add Rule** adds one at the
  end. **Add Group** adds a group of rules with its own all/any, one level
  deep, for "five stars and (Rome or Copenhagen)".
- As you change the rules, the editor counts what they match ("88 photos
  match"). Counting happens in the background, so typing never waits. A
  rule that cannot be read yet (an unknown keyword, a date that is not a
  date) is marked and explained, and is left out of the count until it
  can be read.
- **Return** (or **Create**/**Save**) keeps it, **Esc** cancels.
- Right-click a smart collection and choose **Edit Rules…** to change
  them; rename, move and delete work as for any collection. Deleting one
  deletes only its rules: the photos stay in the catalog and on disk.
- A smart collection is never the target collection and takes no photos:
  Add to Collection… does not offer it, and **Delete** does nothing while
  it is the source. To change what it shows, change the photos (or the
  rules).
- Creating one and changing its rules are each one Library undo step.

| Field | Compares | Value |
|---|---|---|
| Flag | is, is not | picked, unflagged, rejected |
| Rating | is at least, is at most, is, is not | 0 to 5 stars |
| Colour label | is, is not, is any of | a label; for *any of*, several (`red, blue`) |
| Reviewed | is | yes or no |
| Keyword | has, has not (including the keywords below it) | a path, `Places > Denmark` |
| Keyword | has none, has any | — |
| Keyword | name contains, names contain all of, no name contains, name starts with | words, matched in the keyword's name, the names above it and its synonyms |
| Collection | is in, is not in | its name, or `Set ▸ Name` when names repeat |
| Folder | is in, is not in (including its subfolders) | the folder's path, `/Volumes/Photos/2024` |
| Volume | is on, is not on | a volume, from the list |
| Availability | is, is not | online, offline, missing |
| Capture date | is in the last, is not in the last | a number of days, weeks, months or years |
| Capture date | is before, is after, is on, is between | dates, `2024-05-17` |
| Camera, lens, file name, title, caption | contains, contains all of, does not contain, starts with, ends with, is, is not, is empty, is not empty | text, ignoring case and accents |
| Format | is, is not | raw, jpg, heic, tif, or an extension (`raf`) |
| ISO, focal length, aperture, shutter speed | is at least, is at most, is, is between | a number; a shutter speed as `1/250` |
| Develop settings | is | yes (edited here) or no |
| Lightroom link | from the catalog, from any catalog, none | a `.lrcat` path |

"In the last 12 months" counts back from today in your own time zone.
Photos without a capture date match no date rule. A smart collection that
names a keyword, collection, folder or volume that has since been deleted
matches nothing for that rule; edit its rules to fix it.

## Keywords

Keywords form one tree: `Copenhagen` inside `Denmark` inside `Places`,
shown as **Places › Denmark › Copenhagen**. A photo given Copenhagen is
also found under Denmark and Places, which are not stored on it, so moving
a keyword in the tree moves its photos with it. Two keywords can share a
name in different places (`Places › Georgia`, `People › Georgia`), but not
inside the same keyword, where names are compared ignoring case (`ÆRØ` and
`ærø` are the same). Names cannot contain `,`, `>` or `|`.

A photo's keywords come from its file when it is first indexed (a file's
hierarchical keywords, such as Lightroom's `Places|Denmark|Copenhagen`,
put each keyword at its place) and keep following the file while you have
not changed them here. Once you change them, they are the catalog's.

**Giving photos keywords**

- **Library ▸ Add Keywords…** (**Cmd-K**, in the grid, the Loupe and
  Develop) asks for keywords for the selected photos (or the photo shown).
  Type names separated by commas, or a path with `>` (Shift and the key
  left of Z on a Danish keyboard): `Places > Denmark > Copenhagen` makes
  any level that is missing. Pasted `|` paths work too. Matching keywords
  are suggested below the field: click one, or press **Tab** for the
  first. **Return** adds them and closes.
- The **Keywords** field of [Edit Metadata](#editing-metadata) does the
  same, listing the photo's keywords by name.
- In the sidebar's **KEYWORDS**, each keyword's checkbox shows whether the
  selected photos have it: **✓** all of them (or a keyword below it), **–**
  some, empty none. Click it to give it to all of them, or to take it (and
  the keywords below it) off all of them. With no photo selected there are
  no checkboxes.
- A bare name that is in several places (Georgia) asks for its path:
  type `Places > Georgia`, or pick it from the suggestions.

**The KEYWORDS section**

- Counts include the keywords below, each photo once. Keywords no photo
  has are dimmed; **Library ▸ Purge Unused Keywords** deletes them.
- Click a keyword to show its photos and those of the keywords below it:
  Denmark shows Copenhagen's and Aarhus's photos. The filter bar still
  narrows it.
- The magnifier on the heading shows a field that filters the tree by
  name or synonym, keeping the levels above each match. Click it again to
  hide it.
- Right-click a keyword to assign it to or remove it from the selected
  photos, show its photos, make a keyword inside it, or:
  - **Rename…**;
  - **Edit Keyword…**: its name, **synonyms** (other words for the same
    thing, such as København for Copenhagen, which the Search field also
    matches) and its export choices: **Include on export**, **Export
    parents** and **Export synonyms**. A keyword left out of exports shows
    a padlock (see [Export](#export) for what each choice writes).
  - **Move to…**: type to filter the list of keywords (or **Top Level**),
    **Up**/**Down** and **Return** or a click to move it there.
  - **Merge Into…**: its photos and the keywords below it go to the keyword
    you pick, and its name becomes one of that keyword's synonyms.
  - **Delete…**: after saying how many keywords and photos it affects, it
    deletes the keyword and those below it, taking them off their photos.
- Every change is one Library undo step: **Cmd-Z** in the grid undoes it.

**Disks and shares: offline and missing**

The catalog knows which disk or network share each folder is on (its
**volume**: *This Mac*, an external disk, or a share such as *photo on
nas*), so it can tell a photo that is away from one that is gone:

- **OFFLINE** (dimmed): the photo's disk is unplugged or its share is not
  connected, not responding, or not allowed (see below). Its thumbnail,
  culling, metadata and edits stay, and nothing about it changes in the
  catalog. When the disk or share is back, the photos are available again
  by themselves and an open folder is checked again. The status line says
  which volume is away, e.g. *photo on nas is not connected*.

  A disk or share that stops answering (a sleeping NAS, a failing disk)
  says **not responding** in the sidebar. The app asks it once and then
  leaves it alone until it answers again or is ejected and connected
  again; the rest of the Library keeps working, and **Quit** still
  closes the app. Disks the catalog has no folders on are never asked at
  all, so a stuck drive you are not using cannot slow the app down.
- **MISSING** (dimmed, in red): the volume is here but the file was not
  found when its folder was last scanned, e.g. it was moved to the Bin.
  The status line counts them (*2 missing*).

Missing photos cannot be opened or exported; the Loupe and Develop step
past them. Offline photos open read-only from what is kept of them (see
below) and cannot be exported.

An **unsupported** file (see
[Supported cameras and files](../README.md#supported-cameras-and-files))
shows the picture it carries, if any, marked **UNSUPPORTED** in the grid.
It opens read-only in the Loupe and Develop like an offline photo, with
the chip **Not supported · embedded preview** (or **Not supported · no
preview**); Develop's notice says why it cannot be developed. Culling,
ratings, labels, keywords and metadata still work; Export leaves it out.

**Offline previews**

Photos on an external disk or a share stay visible while it is away:

- **Thumbnails** of every such photo are kept with the catalog (in
  *catalog*`.previews`, beside it), not in a cache macOS may empty.
- **Offline previews**, 2048 pixels wide and about 0.6 MB each, are kept
  for some photos, by the volume's **policy**: *None* (thumbnails only),
  *As viewed* (photos you open in the Loupe, Compare, Survey or
  Develop), *Selected* (as viewed, plus the photos its rules pick: picked
  ones by default; also, if turned on, rated at least N stars, captured
  in the last N months, or in a collection) or *All*. *Selected* with
  picked photos is the default for now.
- An edited photo's preview shows its edits. When you change them, the
  preview is made again while the volume is connected.
- Previews the policy picks are made in the background at low priority
  while the volume is connected, the open folder's first; scrolling the
  grid never makes them. The app stops making them when less than 10 GB
  is free.
- Previews kept because you looked at a photo share a budget (20 GB by
  default); the ones shown longest ago go first, but never while their
  volume is away.
- **Available Offline** on a folder or collection keeps all its photos'
  previews whatever the policy; **Not Offline** on a folder keeps none.
- Changing the policy is cheap: going down (from *All* to *Selected*,
  say) deletes nothing at once; the previews no longer needed join the
  budget and are trimmed over time.

**Library ▸ Offline Previews…** lists each external disk and share:

- its policy, one click to change, each choice with what it would cost:
  the disk it takes and, while the volume is connected, about how long
  making the previews takes (*All: 49 GB · about 3 h*);
- how many of its photos have an offline preview and the disk they take,
  how many are still to make or to update, and how many have only a
  thumbnail;
- **Selected keeps**, a disclosure with the rules for *Selected*: picked,
  a minimum rating (click to step ★1+ … ★5+), captured in the last 3–60
  months, in a collection;
- **Discard Previews**, which deletes the volume's previews (those the
  policy keeps are made again while it is connected).

Below them: the budget for viewed previews (**−**/**+** in 5 GB steps)
and what they use now, **Keep thumbnails for offline use**, **Free Space
Now** (trims viewed previews to the budget at once, away volumes'
included) and **Done** (or **Esc**).

**Marks.** Right-click a folder or volume in FOLDERS for **Available
Offline** or **Not Offline**, or a collection or set in COLLECTIONS for
**Available Offline**. A marked row shows a small badge (an arrow into a
tray, or a barred circle); choose the mark again to remove it, and the
folder follows its parent again.

**Viewing offline.** While a disk or share is away its photos still open
in the Loupe, Compare, Survey and Develop, read-only and at Fit, from the
best that is kept, with a chip saying what shows:

- **Original offline**: the offline preview, with its edits;
  **Original offline · earlier settings** when the settings changed
  while away (the grid shows ↻ until it is made again);
- **Lightroom preview · original offline**: the photo's preview from a
  referenced Lightroom catalog's *Previews.lrdata*;
- **Thumbnail only · original offline**: only the thumbnail (the grid
  shows ◌);
- **No preview · original offline**: nothing is kept.

Culling, ratings, labels, keywords and metadata still work. Develop
shows its controls disabled with a notice, e.g. *The original is on
“photo on nas”, which is not connected*, and for a share a **Connect**
button that mounts it again. Export leaves offline photos out and says
so: *2 photos skipped: their originals are offline on “photo on nas”*.

A share mounted under another name (`/Volumes/photo-1` when
`/Volumes/photo` was taken) or a disk mounted elsewhere is recognised
without asking. A share reached by another host name (`192.168.1.20`
instead of `nas`), or a disk that was reformatted, is recognised by its
photos: a handful of them must be there with the same size and content.
Then the app asks once, e.g. **Is "photo on 192.168.1.20" the same as
"photo on nas"?**, and remembers the answer: **Use It** makes it the same
volume, **Keep Separate** keeps them apart. **Esc** puts the question
away until the app starts again. A different disk that happens to have
the same name is never taken for the known one.

If macOS refuses access to a folder, the status line says so: allow
Photo Workflow Lab in **System Settings ▸ Privacy & Security ▸ Files and
Folders** (or Full Disk Access). A folder the app cannot read is never
taken for an empty one.

## Culling

Culling works from the keyboard in the Library (on the selection), the
Loupe and Develop (on the open photo), and Compare and Survey (on the
active photo). The keys are also in the **Photo** menu.

| Key | Action |
|---|---|
| **P** | Toggle Pick |
| **X** | Toggle Reject |
| **U** | Unflag |
| **0**–**5** | Star rating (0 clears it) |
| **6**, **7**, **8**, **9** | Toggle the red, yellow, green or blue colour label |
| **Shift-P**, **Shift-X**, **Shift-U** | Flag and move to the next photo |

- **P**, **X** and the colour label keys toggle: on photos that all have
  that flag or label already, they clear it (the undo step and the message
  say **Unflag** or **Clear Label**). On a selection where only some have
  it, they set it on all. Star ratings do not toggle; **0** clears them.
  In Compare, **Return** always picks.
- With **Photo ▸ Auto Advance** or Caps Lock on, the next photo follows
  every culling key, including one that clears a flag.
- Badges show on the grid and filmstrip tiles and at the bottom left of
  the Loupe; in Develop a short message says what the key did. Rejected
  photos are dimmed in the grid.
- Culling is saved in the catalog at once. **Cmd-Z** in the Library,
  Compare or the Loupe (and **Photo ▸ Undo Library Step**, Option-Cmd-Z,
  anywhere) undoes the last culling change or multi-photo settings paste;
  Option-Shift-Cmd-Z redoes it. That undo lasts for the session and is
  separate from each photo's develop history.

### Deleting rejected photos

**Photo ▸ Delete Rejected Photos…** (**Cmd-Backspace**) acts on every
rejected photo of the folder, collection or other source the grid shows,
including those the filter hides (the dialog says how many are hidden),
as in Lightroom. **Photo ▸ Remove Photo…** (**Delete** or **Backspace** in
the Library grid and the Loupe; **Remove N Photos…** with several selected)
acts on the selection. With a collection shown, **Delete** still only takes
photos out of the collection; use the menu item to remove them.

The dialog names the photos and says what the catalog would lose. It
offers:

- **Remove from Catalog** (the default, **Return**): the photos leave the
  catalog with their culling, edits, keywords, collection memberships and
  snapshots. The files stay on disk, and synchronising or opening the
  folder again does not bring them back.
- **Move to Trash**: each photo's original goes to the Trash with its XMP
  sidecars and, for a RAW+JPEG pair, the JPEG, and the photo leaves the
  catalog. Nothing is ever deleted: empty the Trash yourself when you are
  sure.
- **Cancel** (**Esc**).

Offline or missing photos can only be removed from the catalog: when every
photo is, Move to Trash is not offered. A volume without a Trash (some
network shares, read-only media) cannot take the files either. Photos that
were not moved stay in the catalog, the status line says how many
were moved and why the rest were not, and a second dialog offers to remove
them from the catalog instead (**Keep** leaves them).

Either choice is one undo step (**Cmd-Z** in the Library, or **Photo ▸ Undo
Library Step**): it puts the photos back in the catalog with everything
they had and, after Move to Trash, moves their files back from the Trash.
A file you already put back with Finder's **Put Back** counts as back. With
many files, moving them (and an undo's moving back) runs in the background,
with progress in the status line; undo waits until it is done, and a
photo on its way to the Trash cannot be opened in Develop (the Loupe moves
on to the next photo). A flag or other change made while photos move to
the Trash is a step of its own: undo brings the photos back first, then
takes the change back. A photo
whose original is no longer in the Trash (or whose folder is gone, or whose
name is taken) stays out of the catalog, and the undo's status line says
so; a sidecar or JPEG that cannot come back is reported the same way. This is the one place the
app changes your files; originals are otherwise only read.

## Loupe

![The Loupe with the Info panel](img/loupe-info.jpg)

The Loupe (**E**, or **View ▸ Loupe**) shows one photo large with its edits
applied and no develop controls, for looking and culling. **E** opens it
from the Library, Develop, Compare and Survey.

- The [Info panel](#info-panel) is on the right (**Tab** or **Shift-I**
  hides it) and the filmstrip below; click a filmstrip thumbnail to show
  that photo.
- **I** cycles the [info overlay](#info-overlay) over the photo: **Off**,
  **Info 1**, **Info 2**.
- Zoom and pan as in [Develop](#zoom-and-pan). **Space** toggles the zoom
  as **Z** does: Fit and 100 %, or the last zoom used.
- **Left** and **Right** step through the grid's filtered order. The
  neighbours are prefetched, so a cached preview shows at once. The
  camera's preview stays until the developed photo is complete, which then
  fades in (a cut with Reduce Motion on); a part-developed photo never
  shows.
- **Enter**, **Esc** or **G** returns to the grid, **D** opens
  the photo in Develop, **C** compares it with the next and **N** surveys
  the grid's selection.

## Info panel

**I** in the grid and **Shift-I** in the Loupe (**View ▸ Show Info
Panel**) show or hide the current photo's read-only metadata: beside the
grid in the Library (hidden at first), and as the Loupe's side panel. Its sections are **Camera & Lens**, **Exposure**,
**Capture**, the **Fujifilm Recipe** for a RAF (film simulation, grain,
colour chrome, white balance and shift, tone, sharpness, noise reduction
and dynamic range) or the **Nikon Picture Control** for a NEF (its name,
and the one a custom Picture Control is based on), **IPTC** when the file, its XMP sidecar or your edits
have any, and **File**. Its **Collections** row lists the
[collections](#collections) the photo is in. For a camera that opens but
has no pinned reference file, **Camera & Lens** has a
**Support: Camera not validated** row: the photo develops fully, but
without the in-file lens corrections a validated camera gets, except a
Fujifilm camera's, whose embedded lens profile applies to every RAF (see
[Supported cameras and files](../README.md#supported-cameras-and-files)).

### Info overlay

In the Loupe and Develop, **I** (**View ▸ Info Overlay**) shows up to three
lines of the photo's metadata over the top left of the photo, under the
edit-summary chip, and cycles **Off**, **Info 1** and **Info 2**. By
default it shows for a few seconds when you press **I** or move to another
photo, then fades (a cut with Reduce Motion on); choose **Always show** in
**Settings ▸ Info Overlay** to keep it up. It hides while the crop, spot or
mask tool is open, and in Compare and Survey. The choice of set lasts for
the session; the grid has no overlay, and its **I** stays the Info panel's.

**Settings ▸ Info Overlay** chooses each set's lines, with a live preview
of the current photo (a sample photo when there is none). Type text and
tokens: `{filename}`, `{folder}`, `{date}`, `{time}`, `{camera}`, `{lens}`,
`{focal}`, `{aperture}`, `{shutter}`, `{iso}`, `{exposure}` (shutter,
aperture, ISO and focal length), `{dimensions}`, `{rating}` (stars),
`{flag}` (Pick or Rejected), `{label}`, `{keywords}`, `{title}`,
`{caption}`, `{copyright}`, `{film_sim}` (a Fujifilm RAF's film
simulation) and `{process}` (the photo's process version). The values are
the Info panel's. A token the photo has no value for drops out with the
separator before it (`{camera} · {lens}` is just the camera without a
lens), text before a line's first token goes with that token, and a line
with nothing to show leaves no gap. Return or leaving a field saves it. The
defaults are:

| Set | Line 1 | Line 2 | Line 3 |
|---|---|---|---|
| **Info 1** | `{filename}` | `{date} {time}` | `{dimensions}` |
| **Info 2** | `{camera} · {lens}` | `{exposure}` | `{rating} {flag}` |

### Editing metadata

**Edit Metadata** at the top of the Info panel (or **Photo ▸ Edit
Metadata**) opens fields for the **Title**, **Caption**, **Keywords**,
**Creator**, **Copyright** and the location (**Sublocation**, **City**,
**State**, **Country**, **Country code**). They edit the grid's selection,
or in the Loupe the photo it shows. Edits are kept in the catalog only:
the original file and any XMP sidecar are never changed. Exports embed
them (see [Export](#export)).

- Type in a field and press **Return** (or click elsewhere) to store it;
  each stored field is one step that **Edit ▸ Undo** takes back. **Return**
  also gives the keys back to the grid, so culling keys work again; **Esc**
  drops what you typed. While you type, letters never cull, and **Cmd-Z**
  undoes the typing, not the Library.
- **Keywords** are comma-separated names or `>` paths in the
  [keyword tree](#keywords). As you type one, keywords already in the
  catalog are suggested below the field: click one, or press **Tab** for
  the first. A name in several places is suggested as its path. The paths
  of keywords in the tree show below the field.
- With several photos selected, a field whose value differs shows
  **Mixed**; typing a value sets it on all of them, and leaving it empty
  changes nothing. The Keywords field shows the keywords all of them share,
  and lists below it those only some have: a keyword added to the field is
  added to every photo, one removed is removed from every photo, and the
  others are kept.
- An empty field clears the value, also one the file had.

## Importing a Lightroom catalog

**File ▸ Import Lightroom Catalog…** brings the culling and metadata of a
Lightroom Classic catalog (a `.lrcat` file) into the Library. Lightroom
does not need to be installed: the catalog is read from disk, **read
only**. It is opened as an immutable SQLite file, so neither it nor its
lock file is ever changed, and nothing is written to this app's catalog
until you click **Import**.

1. Choose the `.lrcat`. The dialog reads it in the background and shows a
   **dry run**: how many photos Lightroom has, how many are RAW files
   this app opens, how many are other formats or virtual
   copies (both skipped), how many it found **on disk** by their full path,
   how many are **missing**, how many are new to this catalog and how many
   would change. **Lightroom previews** counts the matched photos
   Lightroom has a preview of (see *The Lightroom reference* below); a note
   names the first photos it has none of, or says the catalog's
   `… Previews.lrdata` folder is not beside it.
2. **Folders** lists Lightroom's root folders. If a drive or folder has
   moved since Lightroom last saw it, click **Choose…** beside it and pick
   the folder it is now; the dry run matches again. **Reset** goes back to
   Lightroom's path.

   A root on a disk or share that is not connected (for example a NAS
   that is switched off) is not missing: it reads *Photos: not connected;
   24,904 photos will be imported as offline*, and **Imported as offline**
   counts them (see *Roots and offline photos* below). A root whose volume
   *is* connected but whose folder is gone is still missing, and its
   photos are skipped unless you choose its new folder. When this catalog
   knows a volume that is not connected, **Choose…** also offers **This
   root is on** *photo on nas*, so a root Lightroom recorded somewhere
   else imports its photos as offline on that volume.
3. The field table shows, for **Pick / reject**, **Rating**, **Colour
   label**, **Title**, **Caption**, **Keywords**, **Creator** and
   **Copyright**, how many photos have a value in Lightroom, how many of
   those differ from the value here, and how many would change.
   **Colour labels** shows how Lightroom's label names map to this app's
   colours: its default names, the Review Status set, Bridge's names and
   the Danish colour names are known; any other name is listed as **not
   imported**.
4. **When a photo has values** chooses what happens when a photo here
   already has a value:
   - **Fill only empty fields** (the default): Lightroom's value is used
     only where this field is empty here.
   - **Take Lightroom's values**: Lightroom's value replaces this one
     wherever Lightroom has one; an empty Lightroom field never clears a
     value here.
   - **Keep ours**: a photo with any value that differs from Lightroom's is
     left alone; the others are filled.
5. **Import N Photos** writes it all in one step: **Cmd-Z** in the Library
   (or **Photo ▸ Undo Library Step**) takes the whole import back, like a
   culling change. Like culling undo, it lasts for the session; every
   import is also logged in the catalog with the dry run you confirmed.

### Keywords and collections from Lightroom

The dry run's **COLLECTIONS AND KEYWORDS** section says what the import
brings to the [keyword tree](#keywords) and to
[COLLECTIONS](#collections), and **Show Details (N)** lists what needs a
closer look: keywords whose names had to change, smart collections, and
collection memberships of Lightroom images that are not imported.

- **Keywords** come with their place in Lightroom's tree:
  `Places › Denmark › Copenhagen` lands as Copenhagen under Denmark under
  Places, created where it is missing and reused where it is already here
  (names match ignoring case). Synonyms and the export choices
  (**Include on export**, **Export parents**, **Export synonyms**) come
  too. Only the keywords Lightroom has on at least one photo are imported,
  with the keywords above them; tick **Also import unused keywords (N)**,
  below the policy, to bring the rest of Lightroom's tree as well.
- Each photo gets its Lightroom keywords following **When a photo has
  values**, like the other fields. A photo whose keywords here are the
  same names as Lightroom's, only flat (for example `Places`, `USA` and
  `New York` side by side, as some files store them), is tidied to the
  single path `Places › USA › New York` whatever the policy, and flat
  keywords left on no photo are removed.
- A keyword name containing `,` `;` `>` `›` or `|` (which this app reads as
  separators) has them replaced with `-`; the details list each one.
- **Collections and collection sets** keep their nesting and go at the
  top level of COLLECTIONS, empty ones included. One of the same name and
  kind at the same place is reused, so importing again adds to it rather
  than making a copy; if a set has the name of a collection there (or the
  other way round), it is named “… (Lightroom)”. Photos join their
  collections whatever the policy. Lightroom's Quick Collection becomes a
  collection named **Quick Collection (Lightroom)**; this app's own Quick
  Collection is not changed.
- **Smart collections** are imported, with their rules, when every rule
  has a counterpart here (rating, flag, label, keywords, dates, camera and
  lens, file name, title, caption, folders, collections, format, ISO,
  focal length, aperture, shutter speed and the like). One with a rule
  that does not (for example Lightroom's *Has GPS data*, *Video* or *Edit
  date*) is skipped, and the details list it with that rule. Importing
  again keeps a smart collection already imported as it is, rules and all.
- Importing the same catalog again finds the keywords and collections it
  made last time, even if you renamed or moved them here.

Undo takes the keywords and collections back with the rest of the import.
Any you have used since (given to a photo or added to) are kept, and the
undo step's name says how many.

Each photo also keeps a link to its Lightroom image, which the **Info**
panel (**I**) shows in a **Lightroom** section: the catalog, the path
Lightroom recorded, and the photo's **Reference** (see below). Virtual
copies are not imported.

### Develop settings from Lightroom

Tick **Import develop settings** in the dry run to bring each photo's
Lightroom develop along as a starting point. It is a close start in this
app's own tools, not a copy of Lightroom's rendering: adjust from there.

- The **DEVELOP SETTINGS** section says how many matched photos were
  edited in Lightroom, how many will be imported, what is carried (crops,
  masks and spots) and what is not. **Fields** counts the Lightroom fields
  met, and **Show Details (N)** lists each one with how many photos had it
  **mapped**, **approximated** or **skipped**, after the lines that are
  not carried.
- What comes: the global adjustments the [preset import](#presets) maps
  (white balance, including a custom one, tone, presence, HSL, colour
  grading, curves and the like), the **crop** and straightening, **lens
  corrections** on or off, **linear and radial gradient** masks with their
  local adjustments, and **spots** (healing and clone).
- What does not: **AI masks** (Subject, Sky, People, Objects…) and **AI
  Denoise** are never brought, as this app does not use AI tools; brush
  masks, noise reduction and Upright are not carried yet. Each is listed
  in the report and on the photo. Virtual copies stay skipped.
- The menu beside the option chooses what happens to a photo you have
  already developed in this app:
  - **Only photos not edited here** (the default): it keeps its edits;
    **Edited here** counts them.
  - **Also photos edited here**: Lightroom's develop replaces its edits
    whole; the note under the option turns red and says how many.
- The develop is written with the rest of the import, in the same single
  step: **Cmd-Z** takes the develop back too, and Develop shows the
  photo's previous settings.

Each imported photo keeps its report: the **Info** panel's **Lightroom**
section shows **Develop** (what was carried), **Not carried** (what was
left out, or **Nothing**) and **ΔE**. After the import, a background task
renders each photo at preview size and compares it with Lightroom's own
preview, which it reads into the reference cache (see *The Lightroom
reference*): **ΔE** is the mean CIEDE2000
difference, lower is closer (under about 2 is hard to see; Lightroom's
Creative profiles and AI masks add to it). The Library status shows the
mean over the import when it is done. A photo without a Lightroom preview,
or whose original was offline, says **Not measured**; the next import
that brings develop settings tries those again, unless the photo has been
edited here since.

### Roots and offline photos

Lightroom's root folders become folders of this catalog: after the
import they are listed under **FOLDERS** in the Library sidebar, each
under its volume, so the tree matches Lightroom's. A root on
`/Volumes/<name>` that this catalog does not know yet adds a volume of
that name.

Photos on a volume that is not connected are imported as **offline**: they
are in the catalog with their culling, metadata, keywords and collections,
and they show in the grid with the **OFFLINE** badge. Their thumbnails come
from Lightroom's own previews: after the import, a background task takes
a 512 px thumbnail of each from the catalog's `… Previews.lrdata`, the
photos on screen first, and for the photos the volume's offline-preview
policy keeps (by default the picked ones; see *Offline previews*) also
Lightroom's larger preview, for the Loupe. A photo Lightroom has no
preview of shows **No preview**. Nothing is written to Lightroom's files.

When the disk or share is connected, the first scan finds the photos where
Lightroom said they are: they keep everything imported, and get
thumbnails of their own from the RAW files in place of Lightroom's.

Importing a catalog again is safe: photos already imported are linked
again rather than added twice, and a catalog imported before roots became
folders gains its roots under **FOLDERS**.

### Photos imported before keywords and collections

Photos imported from Lightroom before this version got their keywords as
the last level only (`Copenhagen`), and no collections. **Library ▸ Apply
Lightroom Collections and Keywords…** fixes them from what the import
kept with each photo, without importing again:

- It shows a dry run first: how many linked photos there are, how many
  will change, and what will be created. Nothing is written until you
  click **Apply**.
- Each photo's keyword moves to its place in the tree, flat copies of its
  levels are tidied away as above, and the photo joins the Lightroom
  collections it was in. A keyword you have taken off a photo since is not
  added back.
- If the `.lrcat` is still where it was imported from, it is read (read
  only) to tell a name containing `/` or `|` from nesting and to bring
  synonyms and export choices. If it is not, the stored paths are split
  at those characters; the details list the collection paths that were
  split, so you can check them.
- Empty collections, empty sets and smart collections were not kept with
  the photos, so they are not created; importing the catalog again brings
  them.
- **Cmd-Z** in the Library takes it back as one step. Running it again
  says there is nothing to apply.

### The Lightroom reference

Develop settings imported from Lightroom (see above) are a starting
point, not Lightroom's rendering, so to match a photo's old look by eye,
**O** in Develop (**View ▸ Show Lightroom
Reference**) shows Lightroom's own preview of it on the left and this
app's develop on the right, each half the stage. **O** again (or the menu
item) goes back to one pane. It is off when the app starts, and it shows
only in Develop, not in Compare or the Loupe. The chip below the
reference says what it is, for example **Lightroom · standard preview**.

- The reference is the preview Lightroom rendered and kept in the
  catalog's `… Previews.lrdata` folder beside the `.lrcat`, with
  Lightroom's crop and develop, in the size Lightroom kept (up to 2560 px
  on the long side here), turned upright and converted to sRGB. It is
  what Lightroom last *rendered*, which can be older than the photo's
  final Lightroom develop.
- The first time a photo's reference shows, it is read from Lightroom's
  folder (read only, like the catalog) and kept in this app's preview
  cache. For a photo given develop settings by the import whose original
  is connected, that happens right after the import instead, to measure
  its **ΔE**. After that,
  Lightroom's files are not read again for it, so the reference stays
  even if the Lightroom folder is moved or deleted.
- When there is none, the pane says why: the photo was not imported from
  Lightroom, the `… Previews.lrdata` folder is not beside the catalog,
  Lightroom never rendered a preview of it, or the preview's file is gone.
  The Info panel's **Reference** row says the same: **Cached** with its
  size, **Available (O in Develop)** before it is first read, or **None:**
  and the reason.
- If a photo was imported from more than one Lightroom catalog, the
  latest import's preview is used.

## Compare

**C** (or **View ▸ Compare**) compares two photos side by side: the two
selected in the grid, or the selected (or open) photo and the next.

- Zoom and pan stay in sync, pixel for pixel at 100 %; **L** unlinks them.
- **Left** and **Right** bring in another candidate on the right.
- **Shift-Left** and **Shift-Right**, **Tab** or a click choose the active
  side (outlined), which the culling keys apply to.
- **S** swaps the sides.
- **Return** picks the active side, keeps it on the left and brings in the
  next candidate.
- **D** opens the active side in Develop and **E** in the Loupe.
- **Esc**, **G** or **C** returns to the grid with both photos selected.

The header's **Swap**, **Linked**, **Pick**, **Develop** and **Done**
buttons do the same.

## Survey

**N** (or **View ▸ Survey**) surveys the photos selected in the grid, for
culling a burst: all of them tiled to fit the stage, each as large as the
layout allows (Fit only; one selected photo shows alone). Tiles show the
photos' edits.

- The arrows, **Home** and **End** move the active photo (outlined), which
  the culling keys apply to; a click makes a photo active.
- **/** (Shift-7 on a Danish keyboard), **Backspace**, **Delete** or the ×
  on a hovered tile takes a photo out of the survey; it stays selected in
  the grid.
- **D** opens the active photo in Develop and **E** in the Loupe.
- **G**, **Esc** or **N** returns to the grid with the active photo
  current.

## Develop

![Develop](img/develop.jpg)

Develop (**D**) shows the photo with its edits and the develop panel. A
draft of the whole photo appears first, then sharp tiles for what is on
screen; a **DRAFT** badge shows until the view has settled at full
quality.

- **Left** and **Right** step to the previous and next photo of the grid,
  skipping missing ones, each with its own
  settings and history. The embedded preview shows at once, then the developed photo;
  the neighbours are decoded ahead, so stepping is quick.
- The filmstrip below follows the grid's filter; click a thumbnail to open
  that photo.
- **Esc** or **G** returns to the grid; **E** opens the Loupe and **C**
  Compare.

### Zoom and pan

These work in Develop, the Loupe, Compare and the crop and spot tools.

- **Click** the photo to zoom to 100 % with the clicked pixel kept under the
  pointer; click again to return to Fit. **Drag** pans and never zooms.
- **Trackpad pinch** zooms around the pointer.
- A **two-finger trackpad drag** or the **mouse wheel** pans (never past
  the photo's edges); **Shift** turns a plain wheel sideways. Scrolling
  never zooms.
- **Z** toggles Fit and 100 % at the pointer, or Fit and the last zoom
  used: after **1:2** and back to Fit it returns to 1:2, and the zoom is
  kept from photo to photo. **F** or **Cmd-0** fits,
  **Cmd-2** is 1:2 and **Cmd-1** is 100 %; the **Fit**, **1:2** and
  **100%** buttons and the **View** menu do the same. (The bare digits are
  star ratings.)
- 100 % means one developed pixel per screen pixel. EXIF orientation is
  applied.

### The develop panel

The panel's header shows the photo's process version, with **Undo** and
**Redo**. Click a section heading to collapse or expand it: its rows grow
open or shrink shut, and its caret turns (at once with the system's
**Reduce Motion** on). The app remembers which are collapsed. The panel
scrolls when the window is short (on a 13" screen it scrolls for the
lower sections);
its scroll bar sits in a narrow gutter of its own at the right edge, so it
never covers a slider's value (the Crop & Straighten and Info panels do the
same). Scroll with the wheel or trackpad anywhere over the panel, drag the
bar, or click the gutter to jump.

**Sliders.** Drag a slider and release it: the photo updates while you
drag, and the release is one undo step. Double-click a slider or its label
to reset it. The knob grows under the pointer and follows it exactly; a
light fill runs from the default's tick to the knob, and the value turns
brighter once it differs from the default. Temp, Tint and the
hue sliders show their colours on the track instead. **Cmd-Z** and **Shift-Cmd-Z** (or **Edit ▸ Undo** and
**Redo**) undo and redo; each photo keeps its own history, saved in the
catalog, so it survives a relaunch.

| Section | Controls |
|---|---|
| **Histogram** | Red, green, blue and luminance of what the view shows, live while you drag. See [clipping](#histogram-and-clipping). |
| **Presets** | Your presets by group: preview, apply, Amount. See [Presets](#presets). |
| **White Balance** | A menu (**As Shot**, **Auto**, Daylight, Cloudy, Shade, Tungsten, Fluorescent, Flash, **Custom**), **Temp** and **Tint**. **Pick** (or **W**) and click something neutral in the photo to balance on it; **Esc** cancels. |
| **Light** | **Exposure** (−5 to +5 EV), **Contrast**, **Highlights**, **Shadows**, **Whites**, **Blacks** |
| **Colour** | **Vibrance**, **Saturation**, and the **Mixer** disclosure: the [Colour Mixer](#colour-mixer-and-calibration) (Hue, Saturation and Luminance for eight colour bands). |
| **Black & White** | The **Black & White** button (or **Photo ▸ Black & White**) converts the photo; a filter menu (Neutral, Red, Orange, Yellow, Green, Blue) sets the mix, and the eight colour sliders fine-tune it. |
| **LUT** | Applies a `.cube` 3D LUT as a look (collapsed until opened). See [LUTs](#luts). |
| **Sharpening** | **Amount**, **Radius**, **Detail**, **Masking**. From process 11, photos shot above ISO 100 are masked by themselves so that flat areas' noise is not sharpened (the mask preview shows it even at Masking 0); Masking can ask for more. |
| **Presence** | **Texture** (medium-scale detail: positive brings it out, negative smooths it, e.g. skin) and **Clarity** (large-scale midtone contrast without halos at strong edges). Its **Detail** disclosure adds Texture's **Threshold** and Clarity's **Size**. |
| **Transform** | **Vertical** and **Horizontal** perspective (collapsed at first). Guided perspective is in the [crop tool](#crop--straighten). |
| **Lens** | Corrects the lens (collapsed at first; the heading says what is changed, such as "Distortion −12 · Vignetting +60 · Defringe Purple 5"). Four groups, one under the other: **Profile corrections** (on by default) applies the lens corrections embedded in Fujifilm RAFs: the distortion (process 7 and later) and, from process 12, the red and blue colour fringes along edges towards the corners (lateral chromatic aberration). For the Nikon Z 50 it applies the distortion correction the camera records in the NEF (process 7 and later); other Nikon bodies have none yet. It is greyed out, with a tooltip saying why, when the file has no profile or the photo needs a newer process; **Distortion** corrects distortion by hand; **Vignetting Correction** removes the lens's own vignetting by hand (process 10); **Defringe** removes the purple and green fringes fast lenses leave along high-contrast edges (process 6). Click **Vignetting Correction** to show its **Amount**, **Midpoint**, **Hardness**, **Roundness** and the centre's **X** and **Y**; closed, it shows the amount when it is set. Click **Defringe** to show **Purple** (its amount) with its **Hue Min** and **Hue Max**, then **Green** with its own two; closed, it shows the amounts that are set, such as "Purple 5, Green 2". See [vignettes](#vignettes) and [defringe](#defringe). |
| **Effects** | The **Post-Crop Vignette**, a creative vignette: **Amount** (negative darkens), with **Style**, **Midpoint**, **Roundness**, **Feather** and **Highlights** behind its **Detail** toggle; and **Grain**, film grain: **Amount**, **Size** and **Roughness** under its own sub-heading (both collapsed at first). A collapsed heading says when a vignette or grain is on. See [vignettes](#vignettes) and **Grain** below. |
| **Tone Curve** | The parametric curve (**Highlights**, **Lights**, **Darks**, **Shadows** and three splits) and point curves for RGB, red, green and blue, as in Lightroom (collapsed at first, below Effects; the heading names the edited curves). See [Tone Curve](#tone-curve). |
| **Colour Grading** | Tints the shadows, midtones and highlights, as Lightroom's Colour Grading and split toning: a row of **Shadows**, **Midtones**, **Highlights** and **Global** buttons chooses the range whose **Hue**, **Saturation** and **Luminance** show, then **Blending** and **Balance** (collapsed at first; the heading names the tinted ranges, such as "Shadows, Highlights"). See [Colour Grading](#colour-grading). |
| **Calibration** | **Shadows** ▸ **Tint**, then the **Red**, **Green** and **Blue Primary** ▸ **Hue** and **Saturation** (collapsed at first; the heading says which are changed, such as "Shadows, Blue"). See [Calibration](#colour-mixer-and-calibration). |
| **Profile** | The camera profile the photo's colour starts from, such as Adobe Standard (last, collapsed at first; the heading names the profile). See [Camera profiles](#camera-profiles). |

**Colour Mixer and Calibration.** These match looks made with HSL and
calibration sliders, such as Lightroom or VSCO presets.

- **Colour ▸ Mixer** opens the mixer. Its row of eight swatches (Red,
  Orange, Yellow, Green, Aqua, Blue, Purple, Magenta) chooses a band and
  shows its **Hue**, **Saturation** and **Luminance**; a dot under a
  swatch means that band is changed. **H**, **S** and **L** at the end of
  the row show one slider for every band instead, such as every band's
  Saturation. The mixer remembers the view while the app runs.
- **Hue** turns a band's colours towards its neighbour (+ towards the
  next band round the wheel, so Red goes towards Orange, − towards the
  previous). **Saturation** makes them more or less colourful (−100 is
  grey); a boost stops short of clipping, so colours never change hue
  however far it goes. **Luminance** makes them lighter or darker (up to
  1.5 stops) without changing their hue; it hardly affects nearly grey
  pixels, so it does not darken a white sky or lift shadows.
- The bands overlap smoothly, so a gradient (a sky, skin, a sunset)
  never shows a break where one band hands over to the next.
- The **target tool** (the crosshair button at the end of the swatch
  row) changes the colours you drag on: press on a colour in the photo
  and drag up to raise, down to lower, the bands under the pointer, in
  proportion to how much of each band it is. It works on the channel
  last shown with H, S or L (Saturation at first) and switches the mixer
  to that view; click it again, choose a swatch or press **Esc** to end.
  A drag is one undo step, named like "Saturation (Target)".
- The mixer does nothing while the photo is black & white (the
  **Black & White** sliders mix its greys instead); its settings are
  kept for when it is colour again.
- **Calibration** (its own section, last, after the Tone Curve) shifts the camera's
  primaries for the whole picture: each **Primary**'s **Hue** turns the
  colours made of that primary (Red Primary + makes reds more orange and
  skin warmer, Blue Primary − makes blues more cyan), and its
  **Saturation** makes them more or less colourful. **Shadows ▸ Tint**
  adds magenta (+) or green (−) to the shadows only. Calibration keeps
  each pixel's brightness, keeps greys grey, and works with black &
  white too (it changes the colours the greys are mixed from).

With every slider at 0 the photo is exactly as before. `pwl render
--set color_mixer.blue_saturation=-20` and `calibration.*` set them from
the command line.

**Previews while dragging.** Dragging any slider renders the photo live.
Hold **Option** while dragging a Sharpening, Presence, Vignetting
Correction or Post-Crop Vignette slider to see it in greys instead:
Sharpening's **Masking** shows the edge mask (white is sharpened), the
other Sharpening and Presence sliders the detail they add around mid grey,
Vignetting Correction its falloff and the Post-Crop Vignette its mask.
The preview shows only while Option is held, so pressing or letting go of
it mid-drag switches between the preview and the photo. Hovering such a
slider for a moment says so. **View ▸ Show Sharpening Mask** keeps the
mask on. Previews are never exported.

**Vignettes.** There are two, and they do different jobs. Hover either
heading for a reminder.

- **Lens ▸ Vignetting Correction** fixes the lens: it brightens the
  corners the lens darkened, over the whole uncropped frame, before
  exposure, on top of any profile in the RAF. +100 lifts the corners 2 EV
  and +200 lifts them 4 EV, for fast or adapted lenses that vignette
  strongly; negative values darken them (for a profile that
  over-corrects). Midpoint, Hardness, Roundness and the centre shape it.
  It does not move with a crop: the corners it fixes are the lens's.
- **Effects ▸ Post-Crop Vignette** is a creative effect: it darkens or
  lightens the edges of the cropped picture and follows the crop. Its
  default **Style**, **Exposure**, changes the edges' exposure in the scene
  (±2 EV at ±100, ±4 EV at ±200) before the Light sliders, the curve and
  the LUT, so the edges keep their tones: brightened edges roll off below
  white instead of clipping, and **Highlights** keeps bright skies from
  darkening (and makes the brightening roll off harder). **Paint**, the
  vignette of earlier versions, paints the finished picture darker or
  towards white; beyond ±100 the black or white reaches further into the
  picture. Photos that already had a vignette keep it, so they look as
  before.

Both amounts run from −200 to +200; values within ±100 look exactly as
they did when the sliders stopped at 100.

**Grain.** **Effects ▸ Grain** adds film grain, with Lightroom's three
sliders: **Amount** (0 is off), **Size** (default 25) and **Roughness**
(default 50: lower is smoother and more even, higher clumpier). It is
grain in brightness only, strongest in the mid-tones and fading towards
black and white, laid on the finished picture after the tone and colour
sliders, the curve, the LUT and the vignette, so they do not change its
look. The grain belongs to the photo: the same photo always gets the same
grain, at 100 % it is exactly the grain the export has, and it does not
crawl when you pan or zoom, with perspective and lens corrections too. At Fit, in thumbnails and in a smaller export
it is the same grain seen from further away, finer and softer, as a print
of a grainy negative looks when you step back. Click **Grain** to open or
close its sliders; closed, it shows the Amount. A Lightroom preset's
grain imports onto these sliders, and a preset's grain fades with its
Amount. `pwl render --grain 35,25,50` (Amount, Size, Roughness) sets it
from the command line.

**Defringe.** A fast lens wide open often leaves a purple or green rim
along the edges of bright things: branches against a bright sky, specular
highlights on metal or water, backlit hair. This is axial (longitudinal)
chromatic aberration; it is not the red/blue shift towards the corners
that **Profile corrections** already removes, and no lens profile covers
it. **Lens ▸ Defringe** finds pixels of the fringe colour right next to a
strong brightness edge and gives them the colour of the neutral pixels
around them, keeping their brightness.

- **Purple** and **Green** (the amounts, 0 to 20, off at 0) set how
  strongly, and how wide a band (up to a few pixels), each colour is
  removed. Start around 5 and raise it until the rim is gone at 100 %
  zoom.
- **Hue Min** and **Hue Max** under each (degrees round the colour
  wheel) choose which colours count as the fringe: purple 250°–320° and
  green 90°–150° by default. Narrow a range if Defringe also greys
  something it should not; widen it if part of the fringe stays. A range
  whose **Max** is below its **Min** wraps round through red (330° to
  20° covers magenta and red).
- Only colour next to an edge is touched, and an area that is mostly of
  the fringe colour (a purple flower, a green leaf against the sky) is
  protected, its edges included, so genuinely purple or green things
  keep their colour. A rim clearly more colourful than the faintly
  purple thing it sits on still counts as a fringe. A fringe as wide as
  the band can look like an object: raise the amount to widen the band.
  The protection is also why a very wide hue range does little: when
  almost every colour counts as fringe, almost everything looks like a
  coloured object.

Defringe needs process 6 or later; before that its group says "Needs
process 6". It changes the photo only where it finds fringes, and at 0
the photo is exactly as before. There is no eyedropper yet: set the hue
ranges with the sliders.

**Process versions.** A photo is rendered by the process version it was
edited under, so an improvement to the rendering never changes an edited
photo by itself. A photo from an older process shows "Process 2 of 13" in
the panel header, and controls it lacks say "Needs process N" with an
**Update** button. **Photo ▸ Update to Current Process** (or that
button) moves the photo, or every selected photo in the Library, to the
current process, keeping every adjustment, as one undo step. The look may
change, so this is never done silently. See
[Process versions](technical-direction.md#process-versions) and
[Look stability](technical-direction.md#look-stability-199).

### Histogram and clipping

The histogram's triangles light up when shadows (left) or highlights
(right) clip, in the colour of the clipped channels. **J** (or **View ▸
Show Clipping**) marks clipped pixels in the photo: blown highlights red,
crushed shadows blue, and stripes in a channel's colour where only some
channels clip. Click a triangle to show one side, or hover it to peek.
Exports never show it. On a 13" screen, collapse the histogram (click its
heading) to see more controls without scrolling.

### Before and after

**Y** or **\\** (**View ▸ Before / After**) shows the photo's *before*:
its as-shot defaults under its own process version, keeping the crop, with
a **Before** badge. Any edit returns to *after*.

### Camera profiles

The **Profile** section chooses a DNG camera profile (`.dcp`) for the
photo: **Adobe Standard**, the camera-matching profiles (such as Camera
PROVIA/STANDARD) and third-party packs installed for Lightroom or Camera
Raw. PWL reads them where Lightroom keeps them (your and the system's
Camera Raw profile folders and Lightroom Classic's own) and never copies
them. The menu lists **None** and the profiles made for the photo's
camera; the list fills in a moment after launch, once the folders have
been read. **None** (the default) is PWL's own colour.

A DNG that embeds its own profile and renders with it (Apple ProRAW, from
process 14) lists **Embedded (<name>)** before **None**: the profile the
file carries, which is its default. **None** is then a remembered choice
of PWL's own colour instead. It drops only the embedded profile: Apple's local
tone map (the file's gain map) still applies, so it is not the photo's
look under an older process. Choosing **Embedded** explicitly renders the
same as the default but is remembered, so Copy/paste, Sync and presets
carry it to other photos.

A profile changes the photo's starting colour: its colour matrices and
hue/saturation map act before Exposure, its look table after the tone
and colour sliders, and its tone curve, if it has one, replaces PWL's
base curve. Every slider keeps working on top.

The photo remembers the profile's name and file. If neither is installed
on this Mac for the photo's camera (another computer, a profile removed),
the photo shows with PWL's own colour and the section says **Missing**
until it is installed again; PWL checks the profile folders every few
seconds, so installing, removing or updating a profile (a Lightroom
update) takes effect without restarting, in Develop, in a comparison, in
the grid's thumbnails, Survey and the offline previews. Right after a
photo opens it may show for a moment without its profile while the file
is read, and a thumbnail keeps its previous look until then. Copy/paste, Sync and presets carry the
profile by name (**Profile** in their checklists), so it applies to other
cameras that have a profile of the same name. A Lightroom preset's or
catalog's **CameraProfile** maps here too; Lightroom's creative profiles
(**Look**, `.xmp`) and its `.xmp` camera profiles are not supported yet.

From the command line, `pwl render --profile "Adobe Standard"` (or a
`.dcp` path; `pwl export` takes the same) chooses one. `--profile
embedded` chooses a DNG's embedded profile and `--profile none` (or
`off`) chooses **None**, PWL's own colour even for a DNG that embeds a
profile. `--camera-profiles DIRS` reads profiles from other folders.
Both warn for a photo whose camera has no such profile.

### LUTs

**Import…** copies a `.cube` LUT into the catalog's LUT library, by content
hash, so moving or deleting the original never breaks a photo; the menu
lists the imported LUTs. **Input** says what the LUT expects: **Display**
(most creative LUTs) grades the finished picture, while **F-Log** and
**F-Log2** (Fujifilm's camera-log LUTs, such as ETERNA) take the photo
after white balance, exposure and the tone sliders, in place of the base
tone curve. **Strength** blends it in; 0 % is exactly no LUT. If the
library file goes missing, the photo shows without the LUT and the section
says so until the same file is imported again. No LUTs are bundled.

### Tone Curve

The Tone Curve shapes the finished picture's tones, after the Light
sliders and any LUT, the way Lightroom's does, so a Lightroom or VSCO
preset's curves can be typed in and look the same. It sits last in the
panel and starts collapsed, so a 13" screen still shows every other
section. Its tabs choose what the plot shows:

- **Parametric**: four region sliders under the plot, **Highlights**,
  **Lights**, **Darks** and **Shadows** (−100 to +100), each raising or
  lowering its part of the curve smoothly. The three handles under the
  plot are the splits between the regions (25 %, 50 % and 75 % of the
  input by default); drag one to move it, double-click it to put it back.
  Drag on the plot to move the region beneath the pointer: the curve at
  the input where you pressed follows the pointer up and down, as far as
  that region can bend it (a region bends most at its centre). The ends
  of the curve are pinned at black and white, so a press right at either
  end takes the curve a little way in, where the region can still bend
  it. A click without a drag changes nothing. While you
  hover or drag, the region is shaded and named with its amount
  ("Lights +23"), and a dot marks where you took the curve.
- **RGB**, **R**, **G** and **B**: point curves. **RGB** applies to all
  three channels (Lightroom's master curve); **R**, **G** and **B** to one
  channel each, after RGB. Drag a point to move it (between its
  neighbours); drag anywhere else on the plot to add a point where you
  pressed and move it with the pointer; drag a point well off the plot, or
  double-click it, to remove it. Double-click an end point to send it
  back to its corner, and double-click the plot away from the points to
  straighten the curve. A curve holds up to 16 points. While you drag,
  the plot shows the point's input and output ("64 → 80").

A tab with a dot is edited. The parametric curve applies first, then RGB,
then the colour channels; all of them together are one curve per channel.
Every press and drag is one undo step.

**Target adjustment.** The button at the right of the tabs arms the
target adjustment tool: drag up or down on the photo and the shown curve
moves where the tone under the pointer falls (the region of the
parametric curve, or a point of a point curve, added if none is near),
one curve step per point of the drag on any screen.
On **R**, **G** and **B** it reads that channel; otherwise the
brightness, each as it reaches the shown curve (after the curves before
it). The point never leaves the plot. Hovering the photo marks the tone on the plot. **Esc** or the
button ends it; it has no key of its own, and the white balance
eyedropper ends it.

Each curve is also a command (`develop.tone_curve.points`,
`.splits`, `.reset`, `.channel` and `.target`), and the parametric amounts
are ordinary settings (`tone_curve.highlights` and so on). Points are
written `X:Y,X:Y` in 0–255, the numbers Lightroom's point curve shows.

### Colour Grading

Colour Grading tints the finished picture by tone, as Lightroom's Colour
Grading (and the split toning before it) does, so a preset's tints can be
typed in or imported and look the same: cool shadows and warm highlights,
a faded midtone tint, or one colour over everything. It sits after the
Tone Curve and starts collapsed; the heading names the ranges that tint,
such as "Shadows, Highlights".

- The row of four buttons chooses a range: **Shadows**, **Midtones**,
  **Highlights** or **Global** (the whole picture). A dot under a button
  means that range tints or changes brightness. The section shows the
  chosen range's sliders and remembers the choice while the app runs.
- **Hue** (0–360°, the slider shows the colours) picks the tint and
  **Saturation** (0–100) how strong it is; at 0 the Hue does nothing.
  **Luminance** (−100 to +100) makes the range lighter or darker.
- **Blending** (50 by default) sets how far the ranges overlap: low
  values give a sharp hand-over between shadows and highlights, 100 a
  gradual one. **Balance** moves the hand-over: + gives more of the
  picture to the highlights' tint, − to the shadows'.
- The tints fade out towards pure black and white, so they stay neutral,
  and greys take the chosen colour. It works on black & white
  photos too, the classic split-toned print.

Every slider is an ordinary setting (`color_grading.shadow_hue`,
`color_grading.blending` and so on); the range buttons are the command
`develop.color_grading.view`. `pwl render` grades with
`--grade shadows=220,25` (range, hue, saturation and optionally
luminance).

### Presets

A preset is a saved set of develop settings: some groups of them, such as
Tone and Colour, or all of them. Presets are yours, not the catalog's:
they live in `~/Library/Application Support/Photo Workflow Lab/Presets/`,
one `.json` file each, in a folder per group, so every catalog sees the
same presets. A preset that uses a LUT keeps a copy of it next to the
presets, so the LUT follows the preset into another catalog.

The **Presets** section is first in the Develop panel, under the
histogram. It lists the groups and their presets; click a group to open
or close it (the app remembers which are closed). Each preset says what
it sets in short, such as "Tone, Colour +4" (two groups of settings and
how many more), or **LUT missing** in red if its LUT cannot be found (the
rest of the preset still applies).

- **Rest the pointer** on a preset to preview it on the photo. Nothing is
  recorded; moving from preset to preset keeps a preview on the photo,
  and moving off the list takes it away at once.
- **Click** a preset to apply it, as one undo step. The **Amount** slider
  that appears under the list blends it in from 0 % to 100 %, amending
  that same step; collapsed, the section's heading names the preset and
  its Amount. What can fade, fades in proportion: every slider, the white
  balance (in mireds), a LUT's strength (a preset without a LUT fades the
  photo's out), the Tone Curve, both its point curves (RGB, Red,
  Green, Blue) and its splits, and Colour Grading (a tint's hue turns
  the short way round the colour wheel, and a tint faded in from none
  keeps its own hue). A post-crop vignette takes the style of
  whichever end gives the most of it. Choices that cannot fade (Black &
  White, the camera Profile, the crop, Profile Corrections, Spot Removal,
  Masks, and a LUT that replaces the photo's other LUT) are the preset's
  at any Amount above 0, so a black & white preset turns a colour photo
  grey even at 1 % (its mix sliders still fade); a line under the slider
  names them, such as "Applied fully at any amount above 0: Black &
  White", and stays at 0 % so it warns you before you drag.
- **L** goes to the section (opening it, and the side panel, if needed)
  and puts the keys in its filter: type to filter the presets by name,
  **Up**/**Down** to preview them one by one, **Left**/**Right** to close
  and open a group, **Enter** to apply and return to the photo, and
  **Esc** to return without applying (closing the section again if **L**
  opened it).
- **＋** on the heading (or **Photo ▸ Save Current Settings as
  Preset…**, **Shift-Cmd-N**) saves the photo's settings as a preset: a
  name, a group (or **New Group…**) and the groups of settings to save.
  The look (Tone, Colour, Black & White, LUT, Detail, Effects) is ticked;
  White Balance, Exposure, Lens, Crop, Spot Removal and Masks, which belong
  to one photo, are not, nor is Profile (tick it to save the camera
  profile). A name already in the group asks before replacing.
- A preset's **⋯** button at the end of its row (or a right-click) has **Rename**, **Move to Group…**,
  **Update from Current Settings…** (saves the photo's settings into the
  same groups it had), **Duplicate**, **Export…** and **Delete…**.
- The heading's **⋯** has **Import Presets…** (below) and **Show Presets
  Folder**.
- **Photo ▸ Apply Preset** lists every preset by group. In Develop it
  applies to the photo; in the Library, to every selected photo (one
  Library step, at 100 %).

### Importing presets

**Import Presets…** (the Presets heading's **⋯**, or the **Photo**
menu) imports develop presets: PWL's own (exported from another Mac, say)
and Lightroom Classic and Camera Raw presets, which become PWL presets.
Choose a preset file or a folder (read with its subfolders, where files
ending `.json`, `.lrtemplate` or `.xmp` are considered). Each file's format
is read from its content, not its name: a preset pack whose Lightroom
templates are named `.json` imports like any `.lrtemplate`. The formats:

- **PWL**: a preset saved or exported by Photo Workflow Lab (`.json`).
- **lrtemplate**: Lightroom Classic's own presets (its presets folder, or a
  preset pack), whatever the file is named.
- **XMP**: Camera Raw's `Settings` folder, or presets exported from newer
  Lightroom.

The files are only read: nothing in them is run, and they are never
changed. A file that is none of these (JSON that is not a preset, say) is
listed as **unknown** with why it cannot be read.

A review opens before anything is written, also when nothing can be
imported: a folder without presets, or a file that cannot be read, says
why at the top of the review.

- **Presets**: how many were found, how many will be imported, and how
  many have nothing to import (they only set tools PWL does not have, or
  nothing at all) or were imported already.
- **Groups**: each pack becomes a group, named after its folder (an `.xmp`
  preset's own group, if it names one; a lone PWL preset goes into **My
  Looks**). Each preset's row shows its format. Click a group to see its presets
  and a preset to see every field it holds: its value, and whether it was
  **mapped** onto a PWL control, **approximated** (with why, such as a
  value outside PWL's range), **skipped** (with why: a tool PWL does not
  have yet, a per-photo value such as a crop or a lens profile), or
  **neutral** (a tool PWL lacks, left at the value that changes nothing).
- **Missing tools**: the tools PWL does not have yet that the presets use,
  and how many presets use each (creative profiles, dehaze, noise
  reduction, …).
- **Into group** puts every preset in one group of your choosing instead.

**Import N Presets** writes them as normal PWL presets. A preset sets
only what the Lightroom preset held, so a preset that only lifts the
blacks leaves the rest of the photo alone, and a Tone Curve preset that
holds only the RGB curve leaves the colour curves alone. The same preset
is never imported twice; a different preset with a name already in the
group gets a " 2". The import is one Library undo step (**Cmd-Z** in the
Library, or **Photo ▸ Undo Import Presets** anywhere), which
removes the presets it wrote unless you have changed them since; redo
writes them again.

What carries across: the Basic panel (white balance, Exposure, Contrast,
Highlights, Shadows, Whites, Blacks, Texture, Clarity, Vibrance,
Saturation), the Tone Curve (parametric and point curves, RGB and per
channel), HSL / Colour Mixer and Black & White mix, Colour Grading and split
toning (an older preset's split toning tint gets Blending 100, as Lightroom
gives it), Calibration,
sharpening, Defringe's amounts, lens vignetting and the post-crop
vignette, grain (Amount, Size and Roughness), and the Black & White
switch. The Lightroom fields' names (such as
`ToneCurvePV2012Red` or `HueAdjustmentOrange`) are shown as written, so
you can check them against the preset.

When a preset action fails (a file that is not a preset, a folder that
cannot be written), a red banner at the bottom of the window says why,
in the Library and in Develop alike, until you dismiss it (**×**) or the
next preset action works. The log has it too.

From the command line, `pwl presets import <file or folder> --dry-run`
prints the same review, and without `--dry-run` imports the presets
(`--group NAME`, `--to FOLDER`, `--verbose` for every field); see
[Command line](#command-line) and
[`apps/render-cli`](../apps/render-cli/README.md).

## Crop & Straighten

**R** (or **Photo ▸ Crop & Straighten**) in Develop opens the crop tool on
the whole frame. Its side panel replaces the develop panel and holds
**Crop**, **Transform** and **Lens**, with **Cancel** and **Done** below.

- **Crop.** Drag a handle, or drag inside the crop to move it.
- **Aspect.** Original, As Shot, 1:1, 4:5, 7:5, 3:2, 16:9, 2:1, 65:24 or
  Free; type any ratio up to 10:1 (such as 2.39:1) under **Ratio** and
  **Save** it as a preset. **X** swaps landscape and portrait, and the
  lock keeps the ratio while you drag a handle.
- **Straighten** with the **Angle** slider, by dragging outside the crop
  or past a corner (the pointer turns into a rotate glyph), or with the
  **Ruler** (**L**): drag a line along something that should be level or
  plumb, and on release the photo turns so it is. **Esc** leaves the
  ruler.
- **Guided** (**G**) corrects converging lines: drag guides along up to
  two things that should be plumb and two that should be level, and
  Vertical, Horizontal and the angle are set so they are. Drag a guide's
  end to adjust it; drag it off the photo or press **Backspace** to delete
  it; **Esc** leaves guided mode. The guides are kept with the edit and
  shown again next time; they turn and flip with the photo, and Reset
  drops them. Copy and paste carry the values they set, not the guides.
  The ruler's line and the guides are drawn thin and slightly see-through,
  with hollow ends, so the edge you follow shows under them; their ends
  are as easy to grab as before.
- **Rotate.** **,** and **.** (or **Cmd-[** and **Cmd-]**, Photo ▸ Rotate
  Left and Right) turn a quarter turn, in Develop too; **Flip** (Photo ▸
  Flip Horizontal) mirrors the photo.
- **Overlay.** **O** cycles the composition overlay: thirds, grid, golden
  ratio, diagonals, none.
- **Reset Crop** returns to the whole frame, level, keeping Transform and
  Lens. **Reset Geometry** also returns the angle, guides, Transform and
  Lens to as shot, keeping the quarter turns and flip.
- **Enter** or **R** commits everything as one undo step; **Esc** cancels.
  **Tab** hides the panel.

The tool fits the photo as turned, so it shows about as large as in
Develop; the view holds still while you drag and fits again when you let
go. Zoom and pan work as in Develop. A RAF shot at an in-camera aspect (1:1
on a GFX, say) opens cropped to it.

## Spot Removal

**Q** (or **Photo ▸ Spot Removal**) in Develop or the crop tool opens the
spot tool, for sensor dust and small blemishes.

- Click a speck to heal it at the brush size, or drag to place and size a
  spot. A source is chosen automatically; click a spot to select it and
  see its source, and drag either circle to move it.
- **H** heals (matches the source's texture to the tone and colour around
  the spot) and **C** clones (copies it as it is).
- **-** and **+** (or **[** and **]**) resize the selected spot. The
  toolbar's **Size**, **Feather** and **Opacity** edit the selected spot,
  or the brush when none is selected.
- **Backspace** or **Delete** removes the selected spot; **Reset** removes
  them all.
- **A** (**Visualise**) shows the photo's edges in greys to find dust;
  **Threshold** shows fainter detail.
- **Q** or **Enter** closes the tool keeping the spots; **Esc** undoes
  everything done in it. Each change is one undo step.

Spots are kept where they are on the sensor, so pasting them onto other
photos from the same shoot hits the same dust.

## Masks

Masks change part of the photo: darken a sky with a linear gradient, or
lift a face with a radial one. **M** (or **Photo ▸ Masks**, or the Masks
button beside Undo in the panel's title bar, which shows how many masks
the photo has) opens the Masks tool in place of the Develop panel. A photo
holds up to 16 masks.

- **L** (**+ Linear**) or **E** (**+ Radial**), then drag on the photo:
  a linear mask runs from full where you press to nothing where you let
  go; a radial mask is drawn from its centre outwards, and a click without
  a drag places a circle. **Shift** keeps the line at 45° steps or the
  ellipse a circle.
- **K** (**+ Brush**) paints a mask by hand: each drag on the photo adds a
  stroke to the selected brush mask, or starts a new one. The brush stays
  on until **K** or **Esc**, and its **Size**, **Feather** (how soft its
  edge is) and **Flow** (how much one stroke adds; paint over it again to
  build it up) are the BRUSH rows above the sliders. **-** and **+** make
  it smaller and larger; the ring around the pointer shows the full effect
  inside and where the feather ends outside. **X** (**Erase**) toggles
  erasing, which takes away from the mask instead (the ring turns red).
  A brush mask can be selected by its pin but not moved.
- The selected mask shows its lines and handles. Drag its pin to move it.
  For a linear mask, drag the centre line to turn it about the pin, and
  the outer lines (hatched on the full side, dashed where the effect ends)
  to widen or narrow the gradient. For a radial mask, drag the handles on
  the outer ellipse to resize
  (**Shift** keeps its proportions), the inner dashed one to soften the
  edge, and just outside the ellipse to turn it. Click a pin, or a row in
  the list, to select that mask; click off every mask to select none.
- The sliders edit the selected mask: **Amount**, then **Exposure**,
  **Contrast**, **Highlights**, **Shadows**, **Temp**, **Tint**,
  **Saturation**, **Texture** and **Clarity**, which add to the photo's
  own settings. A radial mask
  also has **Feather** and **Roundness**. Double-click a slider to reset
  it.
- **Temp** warms the mask's area (cools it below 0) and **Tint** turns it
  magenta (green below 0), keeping its brightness: warm a sunlit face or
  cool a shadow. At ±100 the shift is strong; 25–50 is a gentle one. It
  acts on the developed colours, after the photo's white balance, so
  highlights that were rebuilt from clipped channels keep the colour they
  were rebuilt with.
- **Texture** and **Clarity** (under Presence) work like the Develop
  panel's, in the mask's area only: lower Texture in a radial over a face
  to soften skin, or raise Clarity at the bottom of a landscape for a
  crisper foreground. On a photo whose own Texture is 0, a mask's Texture
  40 at full strength looks exactly like the panel's Texture 40 there. Like the panel's, they need process 6
  or later: on an older photo they are off and the heading says "Needs
  process 6" (**Photo ▸ Update to Current Process** moves it on).
  Dragging such a mask redraws the detail under it, so it updates a little
  less instantly than the other sliders.
- **Components** combine a mask with more shapes or with a range of
  brightness or colour, so a gradient can spare what crosses it: darken
  a sky with a linear gradient, then add a **Luminance Range** of the
  bright tones, and a tree reaching into the sky stays as it was. The
  **+** beside COMPONENTS adds a **Luminance Range**, a **Colour Range**,
  or another **Linear**, **Radial** or **Brush** (one brush per mask).
  Each row's mode button shows how it combines with the rows above it:
  **+** adds to the mask, **−** subtracts from it and **∩** keeps only
  what both cover. A range starts as ∩ and a shape as +; click the
  button to change it. Click a row to edit it (and to move or reshape it
  on the photo); its **×** deletes it.
- A **Luminance Range** selects by brightness: **Low** and **High** (0 is
  black, 100 white) and **Feather**, how gently it fades past them. A
  **Colour Range** selects a colour: **Hue**, **Saturation** (how strong a
  colour it centres on) and **Range** (how far from it still counts), and
  **Feather**. **Pick**, then click the photo, sets them to the colour
  there (an average of a small patch). Ranges read the photo's colours
  after its Exposure and white balance and before the masks' own edits,
  so a mask never changes what it selects. A mask can also be a range
  alone: delete its first shape and the range applies over the whole
  photo, for example to lift only the deepest shadows.
- **I** inverts the selected mask, **H** hides it, and **Backspace** or
  **Delete** removes it. Each row's eye button hides it and its **⋯**
  menu renames, duplicates, inverts, resets or deletes it; double-click a
  name to rename it.
- Hold **Option** to see the selected mask tinted on the photo (as
  dragging Amount or an edit for a moment does). **O** keeps the tint on.
  The tint is never exported, and the histogram holds while it shows.
  It shows the whole mask with its components combined, so it is the
  quickest way to see what a range keeps.
- **M** or **Enter** closes the tool keeping the masks; **Esc** stops
  drawing, then undoes everything done in the tool. Each change is one
  undo step. **Photo ▸ Reset Masks** removes them all.

Masks follow the photo as shot, so they stay on the sky through a crop,
a turn or a flip; so do brush strokes. Copy Settings leaves them out unless you tick
**Masks**.

## Copying, pasting and resetting settings

The **Photo** menu contains per-photo and selection edits:

- **Copy Settings…** (Shift-Cmd-C) copies the current photo's settings
  after asking which groups to take. Crop & Rotate and Masks are unticked
  by default, and the choice is remembered for the session. **Lens** takes
  the profile switch, Distortion, Vignetting Correction and Defringe.
- **Paste Settings** (Shift-Cmd-V) pastes them onto the photo in Develop
  (one step of its history) or, in the Library, onto every selected photo.
- **Sync Settings to Selection…** (Shift-Cmd-S) copies the current photo's
  settings to the rest of the Library selection, with the same checklist.
- **Reset All Settings** (Shift-Cmd-R) returns every develop setting of
  the photo in Develop, or of every selected photo, to a never-edited
  photo's under the current process, keeping the history.
- **Reset Geometry** returns the crop, aspect, angle, ruler line, guides,
  Transform and Lens to as shot, keeping the quarter turns, flip and every
  other setting.
- **Update to Current Process** — see
  [Process versions](#the-develop-panel).
- **Black & White** and **Lens Profile Corrections** toggle the photo's
  conversion and profile corrections. **View ▸ Before / After** (**Y**)
  changes the preview, not the photo's settings.

Each command is one undo step. A paste, sync, reset or update onto many
photos is saved atomically and undone with **Cmd-Z** in the Library (or
**Photo ▸ Undo Library Step** anywhere); each photo also keeps the step in
its own history. Pasting never changes a photo's process version.

## Export

**File ▸ Export…** (Shift-Cmd-E) writes the Library selection, or the
photo in Develop, as JPEGs with their develop settings:

- **Destination**: a folder (**Choose…**).
- **Size**: the original size or a long edge in pixels.
- **JPEG quality**; the output is sRGB, 8-bit, with an embedded sRGB
  profile.
- **Profile**: a saved set of all these choices (see
  [Export profiles](#export-profiles)).
- **File name**: a template for the name without `.jpg`, with tokens in
  braces; the line under it shows the first photo's name as an example.
  The default, `{original}`, is the original's name. A `/` makes a
  subfolder under the destination, created as needed. See
  [File-name templates](#file-name-templates).
- **If it exists**: skip the photo, add a number, or overwrite.
- **Metadata**: **Include metadata** (on by default) embeds the camera,
  lens, exposure, capture time and GPS position, and the title, caption,
  keywords, creator, copyright and location (your
  [edits](#editing-metadata) over the file's own) as XMP and IPTC.
  **Remove location** leaves the GPS position out. Turned off, the JPEG
  carries no metadata, only its sRGB profile.
- **Keywords** (with metadata on):
  - **With hierarchy** (the default) writes each keyword the photo has,
    the keywords above it if its **Export parents** is on, and its
    synonyms if its **Export synonyms** is on, once each, as the flat
    keyword list (`dc:subject` and IPTC keywords) that every app reads.
    It also writes each keyword's path, such as `Places|Denmark|Copenhagen`,
    as `lr:hierarchicalSubject`, which Lightroom and other catalog apps use
    to file the photo under the right place in their own tree.
  - **Leaves only** writes just the keywords the photo has, without
    parents, synonyms or paths.

  A keyword whose **Include on export** is off (🔒) is never written, not
  even inside a path: the path stops above it. With Denmark left out,
  Copenhagen's path is written as `Places`, and Copenhagen itself is still
  a keyword. A path always starts at the top, whatever **Export parents**
  says; that choice only adds the parents to the flat list.

  If the metadata is too long for the JPEG's metadata block (64 KB), it is
  shortened in this order: paths from the end, then the caption, then
  keywords from the end, so synonyms go before parents and parents before
  the photo's own keywords. Each IPTC keyword is cut to 64 bytes.
- **Sharpening**: **Off** (the default), or **Screen** with a level. See
  [Output sharpening](#output-sharpening).

The export runs in the background; the strip at the bottom shows progress
and cancels it. The choices, and the profile last exported with, are
remembered for the catalog. The same render is available from the command
line as `pwl export` (`--name` takes the same templates,
`--keywords hierarchy|leaves` and `--output-sharpen` the same sharpening;
see
[`apps/render-cli`](../apps/render-cli/README.md)).

### File-name templates

| Token | Is |
|---|---|
| `{original}` | The original's name without its extension (`DSCF1234`) |
| `{date}` | The capture date, `YYYYMMDD` (`20261203`) |
| `{YYYY}`, `{YY}`, `{MM}`, `{DD}` | The capture year, two-digit year, month and day |
| `{hh}`, `{mm}`, `{ss}` | The capture hour, minute and second |
| `{folder}` | The name of the original's folder |
| `{camera}` | The camera model (`X-Pro2`) |
| `{profile}` | The export profile's name (empty without one) |

The capture time is the camera's own clock as the catalog read it from
EXIF, with no time-zone conversion. A photo without one uses its file's
modification time on this Mac; with neither, the date tokens read
`unknown`. Tokens are case-sensitive; an unknown token, an unclosed `{`,
`..`, a name starting with `/`, an empty or hidden (`.name`) folder, or
more than 255 bytes in one part are refused, and the dialog says why.
Token values have `/`, `\`, `:` and control characters replaced with `_`,
so they never add folders; a part that comes out empty is named
`unknown`.

With the destination `~/Pictures/Web`, `{YYYY}/{MM}/{date}-{original}`
writes `~/Pictures/Web/2026/12/20261203-DSCF1234.jpg`. A catalog that
remembered a suffix such as `-web` from an earlier version reads it as
`{original}-web`.

### Output sharpening

A photo made smaller for the web or a message, such as 2000 pixels on the
long edge, looks softer than it did at full size. Develop's **Detail ▸
Sharpening** works on the full-size photo, so it cannot make up for that.
**Sharpening ▸ Screen** sharpens the exported pixels after the resize,
for viewing on a screen. It sharpens brightness only, so colours are
kept, except for a slight loss of saturation along an edge where a
bright, saturated colour already reaches the end of its range; it also
keeps the halo along an edge to a few levels.

| Level | Amount | Radius | Threshold |
|---|---|---|---|
| **Low** | 40 % | 0.6 px | 2 |
| **Standard** | 70 % | 0.7 px | 2 |
| **High** | 110 % | 0.8 px | 2 |
| **Custom** | 0–150 % | 0.3–2.0 px | 0–20 |

- **Amount** is how much contrast an edge gains.
- **Radius** is the width of the edges sharpened, in pixels of the
  exported photo.
- **Threshold** leaves detail fainter than this many levels (of 255) alone,
  such as noise and clear sky.

**Custom** shows the three sliders, starting from the level chosen before
it, so a level is a starting point. With **Off** the JPEG is exactly what
it was without sharpening. Sharpening changes only exports, never the
photo in Develop or its develop settings.

### Export profiles

A profile stores every choice in the dialog: the destination, size,
quality, file name, what to do if it exists, metadata, keywords and
sharpening. Under the **Profile** row, the chosen profile's size, quality
and sharpening are summed up, such as "2000 px, JPEG 90, Sharpen for
Screen (Standard)". In the dialog's **Profile** row:

- **Save As…** saves the dialog's choices as a new profile; type its name
  and click **Save Profile**. Names are unique (ignoring case), up to 64
  characters.
- Choosing a profile fills the dialog with it; **No profile** keeps the
  fields as they are. Changing a field shows "Changed from …"; **Update**
  stores the changes in the profile, or **Save As…** makes a new one.
- **Rename…** and **Delete** rename and delete the chosen profile (its
  choices stay in the dialog).

**File ▸ Export with ▸ *profile*** exports the Library selection, or the
photo in Develop, with that profile at once, without the dialog and
without changing the dialog's remembered choices. If the profile's folder
is missing or cannot be written to, the dialog opens with the profile
chosen and says so; a missing folder is created when you click **Export**.

Profiles are yours, shared by every catalog, in
`~/Library/Application Support/Photo Workflow Lab/Export Profiles.json`,
next to the [presets](#presets) folder. A profiles file written by a newer
version of the app is used but never changed (the dialog says it is
read-only), and an entry this version cannot read is kept as it is.

## Panels, layout and appearance

The layout fits a 13" laptop (the window's minimum is 900 × 560): a slim
header with the **Library**, **Loupe** and **Develop** buttons, the side
panel and the filmstrip.

- **Tab** hides or shows the side panel (the grid's Library sidebar,
  Develop's panel, the Loupe's Info panel, the crop tool's panel) and
  **Shift-Tab** every panel (header, side panel and filmstrip). **View ▸ Show Header**, **Show Side Panel**,
  **Show Info Panel** and **Show Filmstrip** pick them one by one.
- Drag the edge of the side panel or the filmstrip to resize it.
- The Library, Compare, the Loupe and Develop each remember their own
  panels and sizes, next to the catalog.
- **Photo Workflow Lab ▸ Settings…** (**Cmd-,**) opens a separate window
  for app-wide preferences. Its **Appearance** section chooses **Graphite** (neutral
  greys, the default) or **Warm** (warm charcoal with an amber accent).
- **Larger Text**, in the same section, sets the app's text one step
  larger (13 px for labels and values instead of 12), with a wider value
  column beside each slider. Every Develop, crop and mask control still
  fits a 13" MacBook's screen's width (the Develop panel scrolls for its
  lower sections). Like the theme, it applies at once and is
  remembered for every catalog.
- **At Launch**, in the Settings window, chooses what a launch without a photo or
  folder shows: **Reopen where I left off** (the default) or **Show the
  import screen**. See [Opening photos and the catalog](#opening-photos-and-the-catalog).
- **Info Overlay**, in the Settings window, sets the lines of the Loupe's
  and Develop's [info overlay](#info-overlay) and whether it shows briefly
  when changing photos or always.
- These preferences live in
  `~/Library/Application Support/Photo Workflow Lab/preferences`, a small
  versioned `key=value` file (`overlay.info1.line1` to
  `overlay.info2.line3` keep changed overlay lines, `overlay.show` is
  `briefly` or `always`). On the first launch without that file, the
  current catalog's old appearance, text-size and launch choices are adopted
  once. Later catalogs cannot override them. Layout files keep panel layout
  only; old preference lines are harmless and disappear when layout is saved.
  Changes apply and save immediately; close the window or press **Esc** when done.
  Unknown preferences are preserved when other choices change. A preferences
  file from a newer app version is read without being overwritten; update the
  app before changing its preferences.
- The app's icons are [Phosphor Icons](https://phosphoricons.com) (MIT
  License), drawn in the theme's colours. Each Develop heading has one.
  An icon-only button names what it does to VoiceOver, and Undo, Redo
  and the White Balance and colour pickers also say it, with their keys,
  when the pointer rests on them.
- Buttons, dropdowns, sliders and switches show a ring in the accent
  colour when you reach them with **Tab** or an arrow key, never when you
  click. **Space** or **Return** presses a focused button or opens a
  focused dropdown.
- A dropdown opens on its current choice. It shows up to sixteen rows and
  scrolls past that, with the wheel or the keys: **Up**/**Down** move one
  row from the current choice, **Page Up**/**Page
  Down** sixteen, **Home**/**End** go to the first or last, **Return** or
  **Space** chooses and **Esc** closes it.
- In the Export, Lightroom and Preset Import dialogs, **Tab** and
  **Shift-Tab** go round the dialog's own controls and never reach the
  window behind it.

## Help and the command line

### Help menu

- **Photo Workflow Lab User Guide** opens this guide in your browser. It
  comes with the app, so it works offline; links to other documents go to
  the project on GitHub.
- **Keyboard Shortcuts** opens the [Keyboard shortcuts](#keyboard-shortcuts)
  on their own page.
- **Command Line Tool…** shows where `pwl` is, how to use it and
  **Install in ~/.local/bin** (below).

### Command line

`pwl` renders and exports RAWs and imports presets from Terminal, through
the app's own develop and preset import. It comes inside the app, as
`Photo Workflow Lab.app/Contents/MacOS/pwl`. **Help ▸ Command Line Tool…**
shows its full path, which you can copy, and **Install in ~/.local/bin**
puts a link to it at `~/.local/bin/pwl`, making the folder if it is
missing, so Terminal finds it as `pwl`. Install never asks for an
administrator password; it replaces an older link there but never a file
that is not a link. The link follows the app, so after moving the app,
install again. Install is turned off while the app runs from a disk image
or another disk under `/Volumes`, or from the temporary copy macOS makes
of an app opened straight from Downloads, because that link would break
when the app quits or the disk is ejected. Move Photo Workflow Lab to
Applications, open it from there, and Install.

If Terminal says `command not found: pwl`, `~/.local/bin`
is not on its PATH; the dialog shows the line that adds it:

```sh
echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.zprofile
```

Then, in a new Terminal window:

```sh
pwl --help                                         # the commands
pwl presets import ~/Downloads/Presets --dry-run   # review, write nothing
pwl presets import ~/Downloads/Presets             # import
pwl export photo.RAF -d ~/Pictures/Export          # export a JPEG
```

`pwl <command> --help` shows a command's options (`render`, `export`,
`presets`).

## Keyboard shortcuts

Where a key works:

| Key | Library | Loupe | Develop | Compare | Survey |
|---|---|---|---|---|---|
| **P** / **X** / **U**, **0**–**9** | Cull the selection | Cull | Cull | Cull the active side | Cull the active photo |
| **E** | Loupe | — | Loupe | Loupe | Loupe |
| **Space** | Loupe | Fit / last zoom | — | — | — |
| **Enter** | Loupe | Grid | — | Pick the active side | — |
| **D** | Develop | Develop | — | Develop the active side | Develop the active photo |
| **G** | — | Grid | Grid | Grid | Grid |
| **Esc** | Keep one photo selected | Grid | Grid (or cancel the white balance picker or the Tone Curve's target adjustment) | Grid | Grid |
| **C** | Compare | Compare | Compare | Grid | — |
| **N** | Survey | Survey | — | — | Grid |
| **I** | Info panel | [Info overlay](#info-overlay): Off, Info 1, Info 2 | Info overlay | — | — |
| **Shift-I** | — | Info panel | — | — | — |
| Arrows | Select (Shift extends), Home/End, PageUp/PageDown | **Left**/**Right** step | **Left**/**Right** step | **Left**/**Right** candidate; **Shift** chooses the side | Move the active photo, Home/End |
| **B** / **Shift-B** | Target collection (Shift: and move on) | Target collection | Target collection | Target collection (active side) | Target collection (active photo) |
| **Tab** | Library sidebar | Side panel | Side panel | Active side | — |
| **Shift-Tab** | All panels | All panels | All panels | All panels | All panels |
| **Z**, **F** | — | Fit / last zoom, fit | Fit / last zoom, fit | Fit / last zoom, fit | — |
| **L** | — | — | [Presets](#presets) | Link zoom | — |
| **S** | — | — | — | Swap sides | — |
| **Backspace**, **Delete** | Remove from the collection shown, else [Remove Photo…](#deleting-rejected-photos) | Remove Photo… | — | — | Remove from survey |
| **Cmd-Backspace** | Delete Rejected Photos… | Delete Rejected Photos… | — | — | — |
| **/** | — | — | — | — | Remove from survey |

Develop only:

| Key | Action |
|---|---|
| **R** | Crop & Straighten |
| **Q** | Spot Removal |
| **M** | Masks |
| **L** | [Presets](#presets): filter, **Up**/**Down** preview, **Enter** apply, **Esc** back |
| **W** | White balance picker (**Esc** cancels) |
| **J** | Show clipping |
| **O** | Show the Lightroom reference beside the photo |
| **Y** or **\\** | Before / After |
| **,** and **.** | Rotate left and right |

In the crop tool: **X** swap aspect, **L** ruler, **G** guided, **O**
overlay, **,** and **.** rotate, **Backspace** delete a guide, **Z** and
**F** zoom, **Tab** panel, **Q** spot tool, **Enter** or **R** done,
**Esc** cancel (or leave the ruler or guided mode).

In the spot tool: **H** heal, **C** clone, **-**/**+** or **[**/**]**
resize, **A** visualise, **Backspace**/**Delete** remove, **Z** and **F**
zoom, **R** crop tool, **Enter** or **Q** done, **Esc** cancel.

In the Masks tool: **L** linear, **E** radial, **I** invert, **H** hide or
show, **O** overlay (hold **Option** to see it), **Backspace**/**Delete**
remove, **Z** and **F** zoom, **Tab** panel, **R** crop tool, **Q** spot
tool, **Enter** or **M** done, **Esc** stop drawing, then cancel.

Everywhere (menu shortcuts):

| Key | Action |
|---|---|
| **Shift-Cmd-I** | Import Photos… |
| **Shift-Cmd-E** | Export… |
| **Cmd-Z** / **Shift-Cmd-Z** | Undo / Redo (the Library's culling in the grid, Compare and the Loupe; the photo's history in Develop) |
| **Option-Cmd-Z** / **Option-Shift-Cmd-Z** | Undo / Redo Library Step |
| **Cmd-A** | Select All |
| **Cmd-N** | New Collection… |
| **Cmd-K** | Add Keywords… (grid, Loupe, Develop) |
| **Cmd-0** / **Cmd-1** / **Cmd-2** | Fit / 100 % / 1:2 |
| **Cmd-[** / **Cmd-]** | Rotate left / right |
| **Shift-Cmd-C** / **Shift-Cmd-V** / **Shift-Cmd-S** | Copy / Paste / Sync Settings |
| **Shift-Cmd-R** | Reset All Settings |
| **Shift-Cmd-N** | Save Current Settings as Preset… |

While you type in a text field (Search, Edit Metadata), letters, digits and
arrow keys stay in the field, and Cmd-Z, Shift-Cmd-Z and Cmd-A act on its
text.

**Help ▸ Keyboard Shortcuts** opens this section on its own, offline.

## Menus

| Menu | Items |
|---|---|
| **File** | Import Photos…, Import Lightroom Catalog…, Export…, Export with ▸ *profile* |
| **Edit** | Undo, Redo, Select All |
| **Library** | Show Library Sidebar, Include Subfolders, Synchronize Folder, Connect Volume, Find Missing Folder…, Locate…, Review Detected Moves…, Show Missing Photos, Remove from Catalog…, New Collection…, New Collection Set…, Add to Collection…, Add to Target Collection, Target, Clear Quick Collection, Add Keywords…, New Keyword…, Purge Unused Keywords, Apply Lightroom Collections and Keywords… |
| **Photo Workflow Lab** | Settings… (Cmd-,): Appearance, Larger Text, At Launch, Info Overlay |
| **Photo** | Pick, Reject, Unflag, Rating, Colour Label, Crop & Straighten, Spot Removal, Masks, Rotate Left, Rotate Right, Flip Horizontal, Edit Metadata, Auto Advance, Delete Rejected Photos…, Remove Photo…, Undo and Redo Library Step; Copy Settings…, Paste Settings, Sync Settings to Selection…, Save Current Settings as Preset…, Apply Preset, Import Presets…, Reset All Settings, Reset Masks, Reset Geometry, Update to Current Process, Black & White, Lens Profile Corrections |
| **View** | Before / After, Library Grid, Compare, Survey, Loupe, Develop, Filter, Fit, 100%, 1:2, Toggle Fit / 100%, Show Sharpening Mask, Show Clipping, Info Overlay ▸ Off / Info 1 / Info 2, Show Lightroom Reference, Show Header, Show Side Panel, Show Info Panel, Show Filmstrip, Hide All Panels |
| **Help** | Photo Workflow Lab User Guide, Keyboard Shortcuts, Command Line Tool… |
