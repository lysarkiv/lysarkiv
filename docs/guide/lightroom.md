## Importing a Lightroom catalog

**File ▸ Import Lightroom Catalog…** brings the culling and metadata of a
Lightroom Classic catalog (a `.lrcat` file) into the Library. Lightroom
does not need to be installed: the catalog is read from disk, **read
only**. It is opened as an immutable SQLite file, so neither it nor its
lock file is ever changed, and nothing is written to this app's catalog
until you click **Import**.

While reading, the dialog shows the current step, its count when known,
a progress bar and elapsed time. Matching also names the folder being
checked. **Cancel** or **Escape** closes the dialog and stops the read
without importing anything. A filesystem call already waiting on a slow
drive must return before the worker can stop. The same progress display
is used when reading develop settings or older Lightroom links.

After **Import**, the dialog keeps showing progress: first preparing the
import, then orientation and develop settings (counted by photo and
version), and finally writing photos to the Library. Original orientation
is read from small metadata headers, not by reading whole RAWs. Already
indexed photos reuse their known orientation; copies share their master's
header read. Offline originals are not opened.

**Cancel Import** stops an import. The dialog stays open while the
current operation returns and the write transaction rolls back, then says
**Import cancelled; nothing was changed.** This includes versions,
keywords, collections and waiting sidecar saves. Until the commit finishes,
no partially imported photos appear. A system folder-permission prompt
can pause the work; progress continues after you answer it.

**Continue in background** or **Escape** leaves the import running while you work in the
Library, Loupe or Develop. A bar at the bottom of the window shows its
step, count and progress, with **Show progress** (back to the same dialog, also
**File ▸ Show Lightroom Import**) and **Cancel Import**. The imported
photos appear all at once when it finishes, as one step you can undo.
If it is cancelled or fails meanwhile, the bar says why until you click
**Dismiss**. Only one Lightroom import runs at a time: **Import Lightroom
Catalog…** is unavailable, and says so, until it ends.

While it runs you can browse and edit as usual. Ratings, flags, keywords,
metadata or develop edits made before it starts writing are kept: with
**Fill only empty fields**, the import reads each photo as it is when it
writes. During the final write step, edit commands are disabled. The
status bar says **Saving edits is paused while the Lightroom import saves**
and shows the count. Browsing and **Show progress** remain available.
Controls or typed fields that still try to save report the same reason
straight away, rather than hanging. Retry those changes after the import.

Develop controls also refuse changes during the pause and say
**this change was not applied**. A drag crossing into the saving phase
returns to the last saved value. Changes already saved before the pause
remain in the catalog; there is no queue of unsaved edits.

The app's **Quit** menu item, **Open Catalog…**, **New Catalog…** or **Open Recent** while an
import runs first asks **Cancel import?** **Keep Importing** leaves
everything as it was; **Cancel Import and Quit** (or **and Switch**) rolls
the import back, then goes on.
On macOS, app-menu Quit, Cmd-Q, closing the window, Dock Quit and
logout ask first. **Keep Importing** during a logout cancels the logout.
Force Quit and a forced shutdown do not ask: an unfinished transaction
rolls back, and the import does not resume automatically.

1. Choose the `.lrcat`. The dialog reads it in the background and shows a
   **dry run**: how many photos Lightroom has, how many are RAW files
   this app opens, how many are other formats (skipped), how many virtual
   copies will become versions, how many it found **on disk** by their full path,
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

### Lightroom virtual copies

Each virtual copy becomes a named version of its master photo, not
another file. Copies whose master can't be matched are skipped. The
import doesn't change the current version. The copy keeps its own collection
places, and gets its own Lightroom adjustments when **Import develop
settings** is on.

The master's flag, stars and colour label are the only ones considered
by **When a photo has values**. The master and copies share their
combined Lightroom keywords, also subject to that policy. Choose
**Show Copy Differences** in the dry run to see what differed.

Importing the same catalog again updates the same versions by their
Lightroom identity. Existing version names are kept, including names
you changed here. If Lightroom's copy name differs, **Show Copy Differences**
lists it beside the name kept here. A master already represented by a
local version in a collection isn't added again; imported copies keep
their own places. Use **Also photos edited here** to replace develop
settings that were already imported.
