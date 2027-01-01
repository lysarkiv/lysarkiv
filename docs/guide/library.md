<a name="library"></a>

## Grid

![The grid](../img/grid.jpg)

Lysarkiv indexes the folder in the background and shows a thumbnail
grid as thumbnails arrive: first the RAW files' embedded previews, for
every photo being indexed or imported, then thumbnails developed with each
photo's settings, cropped and rotated like the developed photo. (A photo
you are editing does not wait, and no thumbnail waits more than ten
seconds.) A file with no embedded preview that the app can
develop, such as an iPhone ProRAW DNG or a film scanner's DNG, shows
**Developing…** and then a thumbnail developed with the default settings.
Thumbnails are kept in a cache that macOS may empty at any time. A
thumbnail that has gone is read again from the photo's file, without a
folder scan: the ones on screen first, then the rest of what the grid
shows. This needs the photo's drive or share to be connected; if it is
away, the thumbnail is read once it is back. A thumbnail taken from
Lightroom's previews is replaced by the file's own embedded preview. It is
not made again for a file with no embedded preview, or for a photo never
yet read from its own file (imported from Lightroom while its drive was
away): a folder scan reads that one once the drive is back.
While its drive or share is away it keeps the last thumbnail it showed,
even if its settings change meanwhile.
A RAF shot at an in-camera aspect such as 1:1 shows that crop until it is
changed. The header shows the source and the photo
count.

When photos extend below the grid, the scrollbar on the right shows
where you are and how much of the grid is visible. Drag its thumb to move
through the photos.

**The sidebar**

The Archive sidebar, left of the grid, lists the **sources** the grid can
show; click one (or use **Up**/**Down** and **Enter** in the sidebar) to
show it. **Tab** in the grid (or **Archive ▸ Show Archive Sidebar**) hides
and shows it; drag its edge to widen it. Click a section's heading to
fold it. Lysarkiv remembers all of this with the layout.

- **ARCHIVE**: **All Photos** (every photo in the archive), the
  **Quick Collection** and, while any photo is missing, **Missing
  Photos**.
- **FOLDERS**: every folder in the archive, grouped by the disk or share it is
  on; see [Folders](#folders).
- **COLLECTIONS**: your [collections](collections.md#collections) and the sets that
  group them. **+** on the heading makes a new one.
- **KEYWORDS**: your [keyword tree](keywords.md#keywords), with how many photos have
  each keyword (or one below it) and checkboxes for the selection. The
  magnifier on the heading filters the tree; **+** makes a keyword.

<a name="folders"></a>

**Folders**

FOLDERS lists each volume (*This Mac*, a disk, a share) with the folders
you have added from it, and their subfolders below them (**▸** opens
one). The counts include subfolders' photos. A folder you open or add
inside one already in the archive is shown inside it; a folder added
around existing folders becomes their parent. **+** on the heading opens
[Import Photos…](opening-photos.md#importing-photos), which adds folders to the archive.

- Click a folder to show the photos the archive has in it and below it.
  Clicking never adds photos. In a folder you added (with Import, or by
  opening it by path) photos already in the archive are checked, so moved or
  deleted files show as missing, and the status line says how many new
  photos are not in the archive yet. A photo moved to another place in
  the folder is offered as a move (see *Missing photos and relinking*
  below). A folder above the ones you added,
  such as *Pictures* or *This Mac*, is not read at all; the added folders
  inside it are checked in the background. An empty folder says *No
  photos from this folder in the archive*, with **Import Photos…** and
  **Sync Folder…**. Click a volume to see all its photos in the archive.
  A folder with many photos shows its first ones at once and reads the
  rest in the background; the status line says *Reading photos…* until
  they are all there.
- **Archive ▸ Include Subfolders** (also **Subfolders** in the header)
  decides whether a folder shows its subfolders' photos too. It is on
  until you turn it off, for as long as the app runs.
- **Sync Folder…** on a folder's right-click menu (or **Archive ▸ Sync
  Folder…**) looks for new photos in the folder and below it, and shows
  them in the [Import Photos…](opening-photos.md#importing-photos) review,
  ready to add in place. Nothing is added until you click **Import**. It
  works on any folder, also one with no photos in the archive yet.
- **Check Photos** on a volume's right-click menu reads its folders in
  the archive again in the background: removed photos are marked missing,
  and nothing is added.
- When a disk or share connects, its folders in the archive are checked the
  same way in the background. Background reading is slow on purpose and
  waits while you open a folder; three dots turn on the volume's row
  while it runs (they stand still with **Reduce Motion**).
- **Settings ▸ Folders ▸ Add new photos automatically when opening added
  folders** (off at first) makes clicking a folder you added bring its new
  photos in straight away, as earlier versions did. A folder above the
  added ones still adds nothing.
- An unplugged disk or share stays in the list, dimmed and marked
  *offline*; a folder no longer found is marked *missing folder*. Its
  right-click menu has **Connect** for a share, **Show in Finder**,
  **Sync Folder…** (on a volume, **Check Photos**), **Include
  Subfolders** and, on a volume, **Rename…**
  (the name this app shows; the disk keeps its own).
- Click the source's name in the header to find its row in the sidebar.
- **Back** and **Forward** in the grid's top bar (also in the
  **Archive** menu) return to places you visited, with their filters,
  selected photos and scroll position. They return you to the grid from
  Loupe or Develop. History lasts only until you quit or open another
  archive.

**Missing photos and relinking**

A photo whose file is no longer where the archive says shows *MISSING*,
with its thumbnail, culling and edits. (A photo on a disk or share that is
just not connected is *OFFLINE* instead, and comes back by itself.)
Relinking points the archive at where the files are now. Each photo keeps
its place in the archive, so its flags, ratings, edits, keywords,
collections and cached previews follow it. Nothing on disk is changed.

The usual case is moving a folder to a NAS. Copy it to the share (in the
Finder or with `rsync`), put the local copy in the Trash, bring the
share's copies in with **Sync Folder…** on the share's folder, and let the
local folder be checked (it is when you click it, or when you choose
**Check Photos** on its volume). Lysarkiv then notices that the
missing photos and the share's new copies are the same files, and a
banner above the grid asks *"Rome moved to NAS ▸ 2024 ▸ Rome? 214 missing
photos match."* (The status line says *1 move to review*, also from
**Archive ▸ Review Detected Moves…**.)

- **Review…** shows the plan: how many photos were found, how many differ,
  and what happens to the share's copies. **Relink** applies it.
- When some of the photos also have copies in another folder in the archive,
  the banner says so (*"Copies also in NAS ▸ Selects."*). The folder that
  holds the most of them is proposed, and Review…'s **To** list offers
  the others.
- **Dismiss** stops asking about that move.
- Nothing is relinked without asking.

To point the archive at a folder yourself:

- **Archive ▸ Find Missing Folder…** (or the right-click menu of a folder
  with missing photos) asks where the folder is now.
- **Archive ▸ Locate…** asks where the selected photos are now.

A dry run comes first, on a background thread, and the sheet shows the
result before anything changes:

- **Found**: the same relative path or name, the same size and content,
  and the same capture time when both are known.
- **Found by name**: the same file name elsewhere below the folder you
  picked.
- **Differs**: a file with the right name that is not the same photo.
  These are left alone.
- **Not found**.
- **Duplicate entries**: when the copy is already in the archive, the two
  become one. The missing photo's work is kept, and the copy's own row
  goes, unless the copy has culling or edits of its own. Then the sheet
  offers **Keep the older photos' work** or, by default, leaves both.

If you relink to a folder that is not yet in the archive, it is added.

**Archive ▸ Show Missing Photos** (or **Missing Photos** in ARCHIVE) shows
every missing photo.

**Archive ▸ Remove from Archive…** takes the selected photos out of the
archive, and with them their culling, edits, keywords and collection
memberships. The files stay on disk. The confirmation says what would be
lost. A folder's or volume's right-click menu removes it with everything
below it; Missing Photos' menu has **Remove All from Archive…**. A removed
photo whose file is still there stays out of the archive when its folder is
checked or opened again, and starts unchecked in Sync Folder…; to bring it back as a new photo, check it in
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
  [Loupe](loupe.md#loupe).
- **D** or a double-click opens it in [Develop](develop.md#develop) with its saved
  settings.
- **C** [compares](compare.md#compare) two photos and **N** [surveys](survey.md#survey) the
  selection.
- **G** or **Esc** in any other view returns to the grid. Returning from
  Develop or the Loupe keeps the scroll position and selection when the
  source, sort order and filter have not changed. If you choose another
  photo there (with the arrows or filmstrip), the grid scrolls just enough
  to show that photo on return.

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
case, in the file name, title, headline, caption, creator, copyright, the
place (sublocation, city, state, country, country code) or keywords (with
the levels above them, and their synonyms). So "Copenhagen" finds the
photos with that city, not only those with that keyword. Keywords whose name or synonym matches what you type appear beside
it as **+ keyword** chips (with the levels above in brackets when two
keywords share a name, e.g. *Georgia (Places)*); click one, or press
**Tab** for the first, to filter on that keyword instead. A keyword chip
also finds the photos with a keyword below it. Keywords you filter on show
as chips with **×**; click to remove. **Return** leaves
the field with the filter in place, and **Esc** clears it (or, when it is
empty, leaves it).

Click **Metadata** above the grid to open the metadata browser. It starts
with **Camera**, **Lens**, and **Focal length**. Right-click a column
heading to choose which columns appear. You can also show **Aperture**,
**Shutter speed**, **ISO**, **Date taken**, **File type**, and **Size**
(pixel dimensions). Drag the bottom edge to resize it. The app remembers
the columns, height, and whether the browser is open across archives.

Click a value to pick it, or **Cmd-click** (Ctrl-click on other platforms)
to add or remove a value. **All** clears that column. Each column counts
photos that match Search, the other filters, and the other columns. A
field with just one value in the source fits in its heading. **Focal
length** shows the lens's own focal length rounded to whole mm, not a
35 mm equivalent. **Aperture** shows f-numbers rounded to one decimal
place. Focal lengths go from shortest to longest, apertures from widest
to narrowest, shutter speeds from fastest to slowest, and ISO from
lowest to highest. **Date taken** expands from years to months. Missing
details are grouped under **Unknown** at the end. Hiding the browser
keeps its filters active; **Clear Filter** clears them with the rest.

The filtered grid is the photo sequence: arrow keys in the grid, Left and
Right in the Loupe and Develop, auto-advance and the filmstrip all follow
it. Each source keeps its own filter during the session. The last source
and its filter are also restored when the app reopens that session.
