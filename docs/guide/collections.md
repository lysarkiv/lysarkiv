## Collections

A **collection** is a named group of photos, kept in the archive: picking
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
  the selected photos out of it; they stay in the archive and on disk.
- **Library ▸ Clear Quick Collection** empties the Quick Collection.
- The [Info panel](info-panel.md#info-panel) lists the photo's collections; **×**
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
- **Folder** offers the folders already in the archive as **volume › path**,
  including offline folders. Choose one instead of typing a disk path.
  The rule includes its subfolders and keeps working when the volume is
  remounted or reconnected at a different path.
- As you change the rules, the editor counts what they match ("88 photos
  match"). Counting happens in the background, so typing never waits. A
  rule that cannot be read yet (an unknown keyword, a date that is not a
  date) is marked and explained, and is left out of the count until it
  can be read.
- **Return** (or **Create**/**Save**) keeps it, **Esc** cancels.
- Right-click a smart collection and choose **Edit Rules…** to change
  them; rename, move and delete work as for any collection. Deleting one
  deletes only its rules: the photos stay in the archive and on disk.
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
| Folder | is in, is not in (including its subfolders) | a folder in the archive, from the volume › path list |
| Volume | is on, is not on | a volume, from the list |
| Availability | is, is not | online, offline, missing |
| Capture date | is in the last, is not in the last | a number of days, weeks, months or years |
| Capture date | is before, is after, is on, is between | dates, `2024-05-17` |
| Camera, lens, file name, title, caption | contains, contains all of, does not contain, starts with, ends with, is, is not, is empty, is not empty | text, ignoring case and accents |
| Creator, copyright, city, country | contains, contains all of, does not contain, starts with, ends with, is, is not, is empty, is not empty | text, ignoring case and accents; your [metadata edits](info-panel.md#editing-metadata) count over the file's own; with several creators, *is*, *starts with* and *ends with* match when one of them does |
| Has location | is | yes or no: yes when the photo has a GPS position or any place (sublocation, city, state, country or country code) |
| Format | is, is not | raw, jpg, heic, tif, or an extension (`raf`) |
| ISO, focal length, aperture, shutter speed | is at least, is at most, is, is between | a number; a shutter speed as `1/250` |
| Develop settings (per version) | is | yes (edited here) or no; a photo matches when one version does |
| Version name (per version) | contains, contains all of, does not contain, starts with, ends with, is, is not, is empty, is not empty | text; a photo matches when one version's name does |
| Has versions | is | yes (more than one version) or no |
| Lightroom link | from the catalog, from any catalog, none | a `.lrcat` path |

A stack in a smart collection with a per-version rule shows only the
versions that match ([stacks](develop.md#stacks-in-the-grid)).

For example, **Copyright is empty** finds the photos to check before you
publish them, and **Has location is yes** finds the ones that
[All except location](export.md) would change.

"In the last 12 months" counts back from today in your own time zone.
Photos without a capture date match no date rule. A smart collection that
names a keyword, collection, folder or volume that has since been deleted
matches nothing for that rule; edit its rules to fix it.
