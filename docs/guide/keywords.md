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
not changed them here. Once you change them, they are the archive's.

**Giving photos keywords**

- **Archive ▸ Add Keywords…** (**Cmd-K**, in the grid, the Loupe and
  Develop) asks for keywords for the selected photos (or the photo shown).
  Type names separated by commas, or a path with `>` (Shift and the key
  left of Z on a Danish keyboard): `Places > Denmark > Copenhagen` makes
  any level that is missing. Pasted `|` paths work too. Matching keywords
  are suggested below the field: click one, or press **Tab** for the
  first. **Return** adds them and closes.
- The **Keywords** field of [Edit Metadata](info-panel.md#editing-metadata) does the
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
  has are dimmed; **Archive ▸ Purge Unused Keywords** deletes them.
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
    a padlock (see [Export](export.md#export) for what each choice writes).
  - **Move to…**: type to filter the list of keywords (or **Top Level**),
    **Up**/**Down** and **Return** or a click to move it there.
  - **Merge Into…**: its photos and the keywords below it go to the keyword
    you pick, and its name becomes one of that keyword's synonyms.
  - **Delete…**: after saying how many keywords and photos it affects, it
    deletes the keyword and those below it, taking them off their photos.
- Every change is one archive undo step: **Cmd-Z** in the grid undoes it.

**Disks and shares: offline and missing**

The archive knows which disk or network share each folder is on (its
**volume**: *This Mac*, an external disk, or a share such as *photo on
nas*), so it can tell a photo that is away from one that is gone:

- **OFFLINE** (dimmed): the photo's disk is unplugged or its share is not
  connected, not responding, or not allowed (see below). Its thumbnail,
  culling, metadata and edits stay, and nothing about it changes in the
  archive. When the disk or share is back, the photos are available again
  by themselves and an open folder is checked again. The status line says
  which volume is away, e.g. *photo on nas is not connected*.

  A disk or share that stops answering (a sleeping NAS, a failing disk)
  says **not responding** in the sidebar. The app asks it once and then
  leaves it alone until it answers again or is ejected and connected
  again; the rest of the app keeps working, and **Quit** still
  closes the app. Disks the archive has no folders on are never asked at
  all, so a stuck drive you are not using cannot slow the app down.
- **MISSING** (dimmed, in red): the volume is here but the file was not
  found when its folder was last scanned, e.g. it was moved to the Bin.
  The status line counts them (*2 missing*).

Missing photos cannot be opened or exported; the Loupe and Develop step
past them. Offline photos open read-only from what is kept of them (see
below) and cannot be exported.

An **unsupported** file (see
[Supported cameras and files](../../README.md#supported-cameras-and-files))
shows the picture it carries, if any, marked **UNSUPPORTED** in the grid.
It opens read-only in the Loupe and Develop like an offline photo, with
the chip **Not supported, embedded preview** (or **Not supported, no
preview**); Develop's notice says why it cannot be developed. Culling,
ratings, labels, keywords and metadata still work; Export leaves it out.

**Offline previews**

Photos on an external disk or a share stay visible while it is away:

- **Thumbnails** of every such photo are kept with the archive (in
  *archive*`.previews`, beside it), not in a cache macOS may empty.
- **Previews**, as large as your screen (at most 3840 pixels) and about
  1 to 2 MB each, are kept for some photos, by the volume's **policy**:
  *None* (thumbnails only), *As viewed* (photos you open in the Loupe,
  Compare, Survey or Develop), *Selected* (as viewed, plus the photos
  its rules pick: picked ones by default; also, if turned on, rated at
  least N stars, captured in the last N months, or in a collection) or
  *All*. *As viewed* is the default for every drive. A drive still on
  the old default (*Selected* with its rules never changed) moves to
  *As viewed* when you update; one you changed keeps your choice.
- A photo you open in the Loupe or Develop gets a preview rendered with
  its edits, Film included, from the RAW Develop has just read, so it
  shows at once next time, connected or not, and Develop takes over
  without a change in colour. Older previews (2048 pixels, or the
  camera's own picture) keep being used until then.
- When you change a photo's edits, its preview is marked out of date at
  once and made again in the background a couple of seconds after you
  stop.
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

**Archive ▸ Previews…** shows how much disk all saved previews use, and
lists each external disk and share:

- its policy, one click to change, each choice with what it would cost:
  the disk it takes and, while the volume is connected, about how long
  making the previews takes (*All: 49 GB, about 3 h*);
- how many of its photos have an offline preview and the disk they take,
  how many are still to make or to update, and how many have only a
  thumbnail;
- **Selected keeps**, a disclosure with the rules for *Selected*: picked,
  a minimum rating (click to step ★1+ … ★5+), captured in the last 3–60
  months, in a collection;
- **Discard Previews**, which deletes the volume's previews (those the
  policy keeps are made again while it is connected).

Below them: the space for previews (**−**/**+** in 5 GB steps; **−**
from *Unlimited* goes back to 20 GB) and what they use now, **Keep
thumbnails for offline use**, **Free Space Now** (trims viewed previews to
the budget at once, away volumes' included) and **Done** (or **Esc**).

**Settings ▸ Previews** does the same for photos on this Mac's own disks,
so the Loupe and Compare show them at once, also large raws:

- **Store previews for photos on this Mac**: *Off*, *Photos I've viewed*
  (the default: a photo you look at large keeps its preview) or *All
  photos* (made in the background while the space has room). When a
  photo's edits change, its preview is redrawn in the background.
- **Space for previews**: one size for this Mac and every drive, in GB, or
  **Unlimited**; below it, what previews use now. Previews kept for offline
  use don't count.
- **Clear Previews…** asks, then deletes every stored preview that isn't
  kept for offline use.

Previews are kept inside the archive, in its `previews/` folder (for
example `Photos.lysarkiv/previews/`); it moves and backs up with the archive.

**Marks.** Right-click a folder or volume in FOLDERS for **Available
Offline** or **Not Offline**, or a collection or set in COLLECTIONS for
**Available Offline**. A marked row shows a small badge (an arrow into a
tray, or a barred circle); choose the mark again to remove it, and the
folder follows its parent again.

**Viewing offline.** While a disk or share is away its photos still open
in the Loupe, Compare, Survey and Develop, read-only and at Fit, from the
best that is kept, with a chip saying what shows:

- **Original offline**: the offline preview, with its edits;
  **Original offline, earlier settings** when the settings changed
  while away (the grid shows ↻ until it is made again);
- **Lightroom preview, original offline**: the photo's preview from a
  referenced Lightroom catalog's *Previews.lrdata*;
- **Thumbnail only, original offline**: only the thumbnail (the grid
  shows ◌);
- **No preview, original offline**: nothing is kept.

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
Lysarkiv in **System Settings ▸ Privacy & Security ▸ Files and
Folders** (or Full Disk Access). A folder the app cannot read is never
taken for an empty one.
