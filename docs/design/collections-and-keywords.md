# Design proposal: collections and the keyword hierarchy, with Lightroom import (#228)

**Status:** approved after review on 2026-11-22 and 2026-11-23.
Steps 1 to 5 of the [Phasing](#phasing) are implemented; only "Later"
remains. Every recommended answer was taken,
including the follow-up raised by #227's offline previews (as a trial
default); they are recorded under [Decisions](#decisions).
The Library sidebar these sections live in is designed once, in
[Folders, volumes, offline originals and relinking](folders-and-volumes.md#the-library-sidebar)
(#227).

From #228: "I think we should consider implementing the
tags/collections part - and adding import support for that too."

Today keywords are a flat list per photo (#209), the Lightroom import
(#212) flattens Lightroom's keyword tree to each keyword's own name, and
it keeps the full keyword paths and the collections and collection sets
each photo was in, in `lightroom_links`, for later. This proposal adds
**collections** (manual collections in nested **collection sets**, a
**Quick Collection** with a one-key toggle, and **smart collections** as a
second phase), turns keywords into a **tree** with optional synonyms,
shows both in the Library sidebar, filters by them, writes the hierarchy
on export, and brings Lightroom's collections and keyword tree in, also
for photos imported before this exists, from the stored links and
without reading the Lightroom catalog again.

## Contents

- [What we build on](#what-we-build-on)
- [Goals](#goals)
- [User stories](#user-stories)
- [Collections](#collections)
- [The keyword hierarchy](#the-keyword-hierarchy)
- [Smart collections](#smart-collections)
- [Export](#export)
- [Lightroom import](#lightroom-import)
- [Interactions](#interactions)
- [Data model and archive schema](#data-model-and-archive-schema)
- [Performance](#performance)
- [Commands and `ui.inspect`](#commands-and-uiinspect)
- [Menus and keys](#menus-and-keys)
- [Undo](#undo)
- [Clean room](#clean-room)
- [Testing](#testing)
- [Phasing](#phasing)
- [Decisions](#decisions)

## What we build on

| Piece | Where | What this proposal uses it for |
|---|---|---|
| The Library sidebar | [folders-and-volumes.md](folders-and-volumes.md#the-library-sidebar) | The ARCHIVE, COLLECTIONS and KEYWORDS sections, sources, the virtualised tree, its keyboard and filter field, the header's source label |
| Photo ids | `photos.id`, a UUID | Memberships and keyword assignments are keyed by photo id, so they follow a relinked photo (#227) and work for offline photos |
| Descriptive metadata (#191, #209) | `photo-metadata` (`Descriptive`, `DescriptiveEdits`), `photo_metadata.descriptive_json`, `photo_descriptive_edits` | Keywords today: the file's own list, replaced as a whole by an archive edit. The file's `hierarchical_keywords` (read from `lr:hierarchicalSubject`, `\|`-separated) is already parsed and stored, but unused |
| Keyword matching | `normalize_keywords`, `same_keyword` (Unicode lower case) | Case-insensitive identity that handles æ, ø and å, unlike SQLite's ASCII-only `NOCASE` |
| Edit Metadata | Info panel, `info.set` | The comma-separated Keywords field with completion and the shared/some-have lists for a selection |
| Library filter | `PhotoFilter`, the search field's **+ keyword** chips | Filtering by keyword; today matched in Rust after the SQL query |
| Library undo | session stack, Cmd-Z in the grid, Option-Cmd-Z anywhere | One step per change |
| Export metadata (#191) | `render-core` `export/descriptive.rs` | Writes `dc:subject` as a flat list and IPTC-IIM keywords (2:25, cut to 64 bytes each); trims keywords from the end to fit one XMP segment |
| Lightroom import | `crates/lightroom-import` | Reads `AgLibraryKeyword` (name, parent) and the images' keywords, `AgLibraryCollection` (name, parent, kind, system flag) and memberships; the dry run counts sets, collections and smart collections; the "When a photo has values" policy; one undo step per import |
| `lightroom_links` | `crates/catalog-sqlite` `lightroom.rs` | Per imported photo: `keyword_paths_json` (each path joined with `\|`) and `collections_json` (each path joined with `/`, the Quick Collection named "Quick Collection") |

## Goals

1. **Collections across folders and volumes:** manual collections, nested
   in collection sets, holding photos from anywhere, online or offline.
2. **Adding to a collection is one key** from the grid, the Loupe and
   Develop, on a Danish keyboard without Alt.
3. **Keywords are a tree.** `Places › Denmark › Copenhagen` is one keyword
   with two ancestors; filtering by Denmark finds Copenhagen's photos.
4. **The Library sidebar lists collections and keywords**, with counts,
   and clicking one shows its photos.
5. **Export writes the hierarchy** for apps that read it, or only the
   leaves for those that do not.
6. **Lightroom's collections and keyword tree come along**, for new
   imports and for photos already imported, from what is stored.
7. **Everything is undoable** as a Library step, and nothing touches the
   original files.

Not goals: writing keywords or collections back to files or sidecars
(#171), a separate archive per collection, publishing services, keyword
sets (quick palettes) and face or people keywords. Some of these are
listed under [Later](#phasing).

## User stories

- *Picking for a book.* You cull Rome in the grid and press **B** on the
  twelve photos you want in the book; a small dot appears on each. In
  the sidebar, Quick Collection shows 12. Later you choose New Collection…
  (Cmd-N) inside the set "Books", tick "Add the Quick Collection's
  photos", name it "Rome 2024", and clear the Quick Collection.
- *A target collection.* You right-click "Rome 2024" and choose Set as
  Target Collection. Now **B** adds to and removes from it, in the grid,
  the Loupe and Develop, until you set another target.
- *Keywords as a tree.* In Edit Metadata (or Cmd-K, Add Keywords…), you
  type `Places > Denmark > Copenhagen`. The tree under KEYWORDS gains
  Places › Denmark › Copenhagen. Clicking Denmark shows all photos in
  Copenhagen and Aarhus. In the sidebar, the selection's keywords have
  ticks; ticking Aarhus adds it to the selection.
- *Export.* Exporting for the web writes `Copenhagen`, `Denmark` and
  `Places` as keywords and the full path for apps that read paths.
  Exporting for a stock site with "Leaves only" writes just `Copenhagen`.
- *Lightroom, already imported.* You imported your catalog last week. Now
  you choose Library ▸ Apply Lightroom Collections and Keywords…; a dry run
  says "38 collections in 6 sets, 9,812 memberships; 214 keywords will
  move under their parents". One click, one undo step.
- *Lightroom, a new import.* The dry run lists collections, sets, the
  keyword tree, and "Smart collections: 4 imported, 2 skipped (a rule on
  'has GPS' has no equivalent here)".
- *A smart collection.* (Phase 2.) "Five stars, last 12 months" updates
  by itself as you rate.

## Collections

### Kinds

| Kind | Holds | In the sidebar |
|---|---|---|
| **Collection set** | Collections, smart collections and other sets; no photos of its own | A folder-like row; its count is the number of distinct photos below it |
| **Collection** | A hand-picked list of photos | A row with its count |
| **Smart collection** (phase 2) | Rules; its photos are whatever matches now | A row with a ⚙ glyph and a live count |
| **Quick Collection** | One per archive, always present, a collection like any other except that it cannot be deleted or renamed | In ARCHIVE, at the top of the sidebar |

A photo can be in any number of collections. Collections hold photos from
any folder or volume; offline and missing photos stay members, shown as
in any other source (#227). Removing a photo from a collection never
touches the file or the archive row. Removing a photo from the archive
(#227's explicit Remove from Archive…) removes it from its collections,
and its undo puts it back.

### The sidebar's COLLECTIONS section

```text
│ ARCHIVE                    │
│   All Photos       52,386  │
│   Quick Collection ●    12 │   ● = the target collection (B)
│   Missing Photos       412 │
│ ▾ FOLDERS              ＋  │
│   …                        │
│ ▾ COLLECTIONS          ＋  │   ＋: New Collection…, New Smart Collection…,
│   ▾ 📚 Books               │       New Collection Set…
│        📒 Rome 2024     12 │
│        📒 Iceland      140 │
│   ▾ 📚 Clients             │
│      ▸ 📚 2025             │
│   ⚙ Five stars, 12 months 88│
│   📒 Wallpapers         31 │
```

- **Order.** Sets first, then collections, each alphabetically by
  Danish-aware natural order ("Rome 2" before "Rome 10", "Å" after "Z").
  A custom order is later.
- **Clicking a collection** makes it the source; the grid shows its
  members in the grid's usual order (capture time). A custom photo order
  inside a collection is later.
- **Context menu** on a collection: Set as Target Collection, Add
  Selected Photos, Rename…, Move to Set ▸ (a submenu of sets, and "Top
  Level"), Available Offline (#227's offline previews), Duplicate,
  Delete…, and for smart collections Edit Rules…. On a set: New Collection Inside…, New Set Inside…, Rename…, Move to
  Set ▸, Delete… (says how many collections it holds; photos are never
  deleted).
- **Drag and drop** (grid photos onto a collection row, rows onto sets)
  would be the natural gesture. The app has no drag and drop yet, and
  Slint's support for dragging between parts of one window needs a
  spike, so it is a later step; the context menus, the Info panel and
  **B** cover every operation without it.

### New Collection…

**Cmd-N** (Library ▸ New Collection…, or ＋ in the section header):

```text
┌ New Collection ────────────────────────────────────────┐
│ Name      [Rome 2024                              ]    │
│ Inside    [Books                                ▾]     │
│ ☑ Add the 12 selected photos                           │
│ ☐ Add the Quick Collection's 12 photos, then clear it  │
│ ☐ Set as target collection                             │
│                              [Cancel]  [Create]        │
└────────────────────────────────────────────────────────┘
```

**Inside** defaults to the set of the row selected in the sidebar, if
any. Names are unique among siblings (compared case-insensitively, as
keywords are).

### Adding and removing photos

| Where | How |
|---|---|
| Anywhere a photo is current (grid selection, Loupe, Develop, Compare's active side, Survey's active photo) | **B** toggles membership in the **target collection** (the Quick Collection unless another is set); **Shift-B** toggles and moves to the next photo, as Shift with the culling keys does. On a selection where some are members and some are not, B adds to all; pressed again, it removes from all |
| Grid, with a collection as the source | **Delete** or **Backspace** removes the selected photos from that collection (with no question; it is one undo step) |
| Any view | Library ▸ Add to Collection… opens a small picker (type to filter the collections, Return to add the selection) |
| Sidebar | A collection's context menu ▸ Add Selected Photos |
| Info panel (I) | A **Collections** row lists the photo's collections (with "+ 2 more" for long lists); each has ×, and **+** opens the picker |

**Feedback.** A grid tile, the Loupe and the filmstrip show a small ● on
photos in the target collection, so B's effect is visible (the badge is
in the tile's free corner; culling's flag and label keep theirs). The
status line says "Added 12 photos to Rome 2024" or "Removed 3 photos from
Quick Collection".

**The target collection** is shown with ● in the sidebar and named in
the Library menu ("Target: Rome 2024"). It is kept with the layout.
Deleting it makes the Quick Collection the target again.

### Collections and offline photos

Collection membership is archive data, so it can be changed for offline
and missing photos (#227's offline table). A collection whose members are
on an offline volume shows them greyed with their thumbnails, or their
offline previews where #227's preview policy made them; exporting it
skips them and says so.

**Available Offline** on a collection or a set pins offline previews for
its members (or, for a set, all its collections' members), whatever
their volume's policy, as the same mark on a folder does (see
[Previews for offline photos](folders-and-volumes.md#previews-for-offline-photos)).
A book's collection marked Available Offline can be gone through at full
size on the train. On a smart collection it pins whatever matches at the
time the background pass runs.

## The keyword hierarchy

### Keywords as a tree

A **keyword** is a node in one tree: a name and a parent (or none, for
the top level). `Copenhagen` under `Denmark` under `Places` is written
`Places › Denmark › Copenhagen` in the UI. Two different keywords can
have the same name under different parents (`Places › Georgia` and
`People › Georgia`); siblings cannot (compared case-insensitively with
Unicode lower case, so `ÆRØ` and `ærø` are the same keyword).

- **Assigning** a keyword to a photo assigns that node. Its ancestors are
  **implied**: filtering by Denmark finds the photo, export can write
  Denmark and Places, and the sidebar counts it under each. They are not
  stored per photo, so moving a keyword in the tree moves all its photos
  with it.
- **Assigning a parent** on its own is allowed (a photo tagged just
  `Denmark`).
- **Names** cannot contain `,` (the field's separator), `>` (the typed
  path separator) or `|` (the separator in exported paths). Leading and
  trailing spaces are trimmed.
- **Synonyms** (optional): a keyword can list other words for the same
  thing ("København" for Copenhagen). Search and the filter's chips match
  them, and export can write them. They are not keywords of their own.
- **Export flags** per keyword, all on by default: *Include on export*
  (off for private keywords such as "to print" or "client: X"),
  *Export parents* (writes its ancestors too), and *Export synonyms*.

### Who owns a photo's keywords

Today a photo's keywords are the file's, until an archive edit replaces
the whole list. With a tree, keywords become archive data:

- **When a photo is first indexed**, its keywords are adopted from the
  file. A file keyword that appears as the last level of one of the file's
  hierarchical keywords (`Places|Denmark|Copenhagen`) is placed at that
  path; any other keyword is placed at the top level, or on the single
  existing keyword of that name if there is exactly one.
- **While the photo's keywords have not been changed in this app**, they
  keep following the file: if the file's keywords change and it is
  re-indexed, they are adopted again. This is today's "the file's,
  unless edited" rule.
- **Once they are changed in this app** (by any of the means below, by a
  Lightroom import or by a backfill), they are the archive's, and changes
  to the file's keywords no longer apply, as today.

### Assigning keywords

| Where | How |
|---|---|
| **Edit Metadata ▸ Keywords** (Info panel) | As today, comma-separated with completion. Each keyword shows as its own name; hovering shows its path. Typing `Places > Denmark > Copenhagen` assigns that path, creating the missing levels. A bare name that exists once is that keyword; one that exists at several places offers them in the completion ("Georgia (Places)", "Georgia (People)") and asks if Return is pressed without choosing; a new bare name is created at the top level. Pasted `\|`-separated paths are accepted too |
| **Add Keywords…** (**Cmd-K**, in the grid, the Loupe and Develop) | A small popup with the same field and completion, empty, adding to the selection (or the current photo) without showing the rest of Edit Metadata. Return adds and closes |
| **Sidebar KEYWORDS rows** | A checkbox per row shows the selection's assignment: ✓ all, – some, empty none. Clicking it assigns to all, or removes from all |
| **Context menu** on a keyword row | Assign to Selected Photos, Remove from Selected Photos |

`>` is typed with Shift and the key left of Z on a Danish Mac keyboard,
with no Alt; `›` is only how the UI shows paths. Every change is one
Library step.

### The sidebar's KEYWORDS section

```text
│ ▾ KEYWORDS             ＋  │
│ 🔍 (the sidebar's filter)  │
│   ▾ Places          1,920  │
│      ▾ ☑ Denmark      840  │   ☑ all selected photos have it (or a descendant)
│         ☑ Copenhagen  610  │
│         ☐ Aarhus      230  │
│      ▸ ☐ Italy        980  │
│   ▸ People            312  │
│     ☐ to print   🔒     14  │   🔒 not included on export
```

- **Counts** include descendants and count each photo once.
- **Clicking a name** makes the keyword the source: photos with it or any
  keyword under it. The filter bar can still narrow it, and the
  search field's keyword chips intersect as today, also matching
  descendants.
- **Context menu:** New Keyword Inside…, Rename…, Edit Keyword…
  (synonyms and export flags), Move to ▸ (a searchable list of keywords,
  and "Top Level"), Merge Into… (moves this keyword's photos to another
  and deletes it; synonyms are carried over), Delete… (removes it and its
  descendants from their photos, after a confirmation that gives the
  counts; undoable), and Show Photos.
- **Unused keywords** (no photos, no descendants with photos) are shown
  dimmed, with Library ▸ Purge Unused Keywords to delete them.

### Search and filter

- The search field matches a keyword's name, its synonyms and its
  ancestors' names. Its **+ keyword** chips show the path when names
  clash ("+ Georgia (Places)").
- A keyword chip in the filter matches the keyword and its descendants.
- Matching moves from Rust into SQL (a join on `photo_keywords` against
  the keyword's subtree), which is faster and lets All Photos and smart
  collections use it.

## Smart collections

**Recommended: a second phase** (step 5), after manual collections and
keywords, because the rule editor and the rule language are a design of
their own, and the Lightroom import is useful without them (it lists the
smart collections it skips until then).

### Rules

A smart collection is a list of rules joined by **all** or **any**, each
a field, an operator and a value. Sets of rules can nest one level (an
"any" group inside an "all"), which covers the common "five stars and
(Italy or Denmark)".

| Field | Operators |
|---|---|
| Flag | is, is not (picked, unflagged, rejected) |
| Rating | ≥, ≤, = (0–5) |
| Colour label | is, is not, is any of |
| Reviewed | yes, no |
| Keyword | has (including descendants), has not, has none |
| Collection | in, not in |
| Folder | in (including subfolders), not in |
| Volume | on, not on |
| Availability | online, offline, missing |
| Capture date | before, after, between, in the last N days, months or years |
| Camera, lens | is, contains |
| Format | is (RAF, PEF) |
| ISO, focal length, aperture, shutter speed | ≥, ≤, between |
| File name, title, caption | contains, does not contain, starts with |
| Has develop settings | yes, no |
| Lightroom link | from a given catalog, none |

Rules are stored as versioned JSON in the archive (`rules_json`), our own
format, translated to one SQL query when the collection is shown or
counted. The editor is a sheet with one row per rule (field, operator,
value) and **+** and **−** buttons, and a live count ("88 photos match")
as it is edited. Membership is not stored: it is evaluated each time, so
it is never out of date.

### As built (step 5)

- **The rules JSON** is `{"version": 1, "match": "all"|"any", "rules":
  [...]}`, each rule `{"field", "op", "value", "value2", "unit"}` and each
  group `{"match", "rules"}` (one level). Keywords, collections and
  volumes are stored by id, folders as `{"volume", "path"}`, so renames
  and moves keep them; a deleted one matches nothing for that rule.
  `catalog_sqlite::CollectionRules` parses and writes it; unknown
  versions, fields and operators are refused, not dropped.
- **Fields beyond the table:** text fields (camera, lens, file name,
  title, caption, and since #191 creator, copyright, city and country)
  take contains, contains all of, does not contain,
  starts with, ends with, is, is not, is empty and is not empty, folded
  for case and accents (`lysarkiv_fold`, as the Library search); keywords also
  take *has any* and name matches (*name contains*, which also reads
  the keywords above and synonyms, as Lightroom's keyword text rule does); rating also takes
  *is not*; capture date also takes *is on* and *is not in the last*.
- **Counts** run on a worker thread at the utility QoS class, with its
  own archive connection (`apps/desktop/src/library/smart.rs`): every
  smart collection's count, and every set's with one below it, at most
  twice a second after a change (the UI's own writes say so at once,
  other connections' changes to what rules read show in
  `catalog_changes.rule_inputs`, polled every 250 ms; a scan marking
  unchanged files seen does not count). The worker also
  lists the photos of a smart source in the grid after each recount, so
  the grid follows its rules, and counts the editor's rules 150 ms after
  the last change. The UI thread never waits for a count.
- **SQL:** one `WHERE` condition over the photo, its metadata and its
  descriptive edits; the folder and volume are joined only when a rule
  reads them, because those joins make SQLite visit the photos in folder
  order with a lookup each (several times slower for metadata rules at
  100,000 photos). The grid's row query selects the matching ids first,
  for the same reason.
- **Lightroom:** smart collections are imported when every rule maps
  (`crates/lightroom-import/src/smart.rs` reads Lightroom's stored rule
  table as data, not as code). Rules with no counterpart here, such as
  *Has GPS data*, *File type is Video* and *Edit date*, keep the
  collection skipped, listed with that rule.

## Export

The export dialog's Metadata section gains a **Keywords** choice:

| Choice | `dc:subject` and IPTC keywords | `lr:hierarchicalSubject` |
|---|---|---|
| **With hierarchy** (default) | Each assigned keyword marked *Include on export*; its ancestors if *Export parents* (each ancestor only if it is itself included); its synonyms if *Export synonyms*; no duplicates (case-insensitive) | Each assigned, included keyword's path, `Places\|Denmark\|Copenhagen` |
| **Leaves only** | Only the assigned, included keywords themselves | Not written |

The choice is kept with the other export settings. The XMP packet gains
the `lr` namespace for the paths. When the packet must be shortened to fit
one segment, the paths are dropped before the flat keywords, from the end.
Excluded keywords (`🔒`) are never written, also not as ancestors in a
path: a path through an excluded keyword is cut at the excluded level
(`Clients|ACME|Brief` with ACME excluded is written as `Clients`, and
`Brief` stays a flat keyword if it is included).

Collections are not written to exported files.

## Lightroom import

### New imports

The import keeps its dry run and its single undo step, and gains:

- **Keyword tree.** Each Lightroom keyword applied to an imported photo
  is created at its full path, with its ancestors. The "When a photo has
  values" policy treats a photo's keywords as one field, as today:
  *Fill only empty fields* assigns Lightroom's keywords only to photos
  with none here; *Take Lightroom's values* replaces this app's keywords
  with Lightroom's paths; *Keep ours* leaves photos that differ alone.
  Keywords already in the tree (same path, case-insensitive) are reused.
  Synonyms and export flags are imported if the Lightroom catalog has them
  (to be verified by studying a copy of a real catalog, see
  [Clean room](#clean-room)). Unused Lightroom keywords are not imported
  unless "Also import unused keywords (N)" is ticked.
- **Collections and sets.** All of Lightroom's sets and collections are
  created with their structure, also empty ones, and the imported photos
  become members of theirs. Photos Lightroom has in a collection but that
  were not imported (other formats, missing) are counted in the dry run.
- **Lightroom's Quick Collection** becomes an ordinary collection named
  "Quick Collection (Lightroom)", so it does not mix with this app's.
- **Where they go.** At the top level, merged by path: a set or
  collection that already exists here with the same path is reused, so
  re-importing the same Lightroom catalog adds members instead of duplicating
  collections. Each created collection and keyword records which
  Lightroom catalog and item it came from, so a re-import after a rename
  here still finds it.
- **Smart collections.** Each is imported if every one of its rules maps
  to a rule here (step 5); otherwise it is listed as skipped, with the
  first rule that did not map. Before step 5, all are listed as skipped
  ("smart collections arrive in a later version").
- **Names.** A keyword name containing `,`, `>` or `|` has the character
  replaced by `-`, and the dry run lists these.
- **Links.** From this step on, the links store each keyword and
  collection path as a list of names with Lightroom's item id, instead of
  one joined string, so names containing `/` or `|` are kept exactly.
  Readers accept both forms.

The dry run gains a section:

```text
Collections   6 sets, 38 collections (3 empty), 9,812 memberships
              Quick Collection (Lightroom): 22 photos
              Smart collections: 4 imported, 2 skipped
                "Has GPS": the rule "GPS data" has no equivalent here
                "Edited":  the rule "has adjustments" has no equivalent here
              41 memberships of photos not imported (other formats)
Keywords      214 keywords applied, in a tree up to 4 levels deep
              180 will be placed under their parents
              2 names contain "|"; it will be replaced by "-"
```

### Photos already imported: backfill from the links

Photos imported before this step have flat keywords (each keyword's own
name) and links that hold their paths and collections.
**Library ▸ Apply Lightroom Collections and Keywords…** applies them
without reading the Lightroom catalog:

1. It reads `lightroom_links`, grouped by catalog and import.
2. **Keywords.** For each linked photo and each stored keyword path, if
   the photo still has a keyword with the path's last name at the top
   level (case-insensitive), that keyword is replaced by the keyword at
   the full path. A keyword the photo no longer has is not added back
   (it was removed on purpose). Top-level keywords that end up with no
   photos are deleted.
3. **Collections.** Each stored collection path becomes a set and
   collection structure, merged by path as above, and the photo becomes a
   member. "Quick Collection" becomes "Quick Collection (Lightroom)".
4. A **dry run** shows the counts first, and the limits of what was
   stored:
   - empty collections and sets were not stored, so they are not
     created (re-importing from the Lightroom catalog creates them);
   - collection names containing `/` cannot be told apart from nesting in
     the stored form, and keyword names containing `|` likewise; these
     paths are listed;
   - synonyms and export flags were not stored.
5. **Apply** is one Library step. It records what it did, so running it
   again changes nothing.

Re-importing the Lightroom catalog (with the same policy) does everything the
backfill does, plus empty collections, smart collections and synonyms,
so the backfill is a convenience for archives as imported today,
and for when the `.lrcat` is not at hand.

### Import undo

Undoing an import (Cmd-Z, one step, as today) also removes the
collections, sets and keywords it created, unless they have been used
since (a photo added by hand, a keyword assigned elsewhere), in which
case they are kept with their other members, and the step's description
says so.

## Interactions

| With | Behaviour |
|---|---|
| **Presets**, Library apply (`presets.md`) | Presets hold develop settings only; they do not touch collections or keywords. Applying a preset to a collection source applies it to the selected photos, as from a folder |
| **Copy and Sync Settings** (Shift-Cmd-C, -V, -S) | Develop settings only, unchanged. Keywords for many photos go through Edit Metadata on a selection, Cmd-K, or the sidebar's checkboxes |
| **Export dialog** | The Keywords choice above; exporting a collection source exports its selected or all photos, skipping offline and missing ones (#227) |
| **Culling and the filter** | Unchanged. Auto-advance after B is only with Shift-B |
| **Develop's history** | Collections and keywords are Library steps, not develop history; see [Undo](#undo) |
| **Folders and volumes** (#227) | Memberships and keywords are keyed by photo id: they survive relinking, offline volumes and remounts. Removing photos from the archive removes their memberships (undoable) |
| **Survey and Compare** | B acts on the active photo or side; the ● badge shows on their tiles |

## Data model and archive schema

### Library v8

The next `library` component version after #227's (v8 if #227's v7 lands
first; the order can swap) adds:

```sql
CREATE TABLE collections (
    id INTEGER PRIMARY KEY,
    uuid TEXT NOT NULL UNIQUE,
    parent_id INTEGER REFERENCES collections(id) ON DELETE CASCADE,  -- a set, or NULL
    kind TEXT NOT NULL CHECK (kind IN ('set', 'collection', 'smart', 'quick')),
    name TEXT NOT NULL,
    name_key TEXT NOT NULL,               -- Unicode lower case, NFC
    position INTEGER,                     -- reserved: custom order
    offline INTEGER NOT NULL DEFAULT 0,   -- Available Offline (#227)
    rules_json TEXT,                      -- smart collections
    created_unix_ms INTEGER NOT NULL,
    updated_unix_ms INTEGER NOT NULL
);
CREATE UNIQUE INDEX collections_sibling ON collections(COALESCE(parent_id, 0), name_key);
CREATE UNIQUE INDEX collections_quick ON collections(kind) WHERE kind = 'quick';

CREATE TABLE collection_photos (
    collection_id INTEGER NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
    photo_id TEXT NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
    added_unix_ms INTEGER NOT NULL,
    position INTEGER,                     -- reserved: custom order
    PRIMARY KEY (collection_id, photo_id)
) WITHOUT ROWID;
CREATE INDEX collection_photos_photo ON collection_photos(photo_id);

CREATE TABLE keywords (
    id INTEGER PRIMARY KEY,
    uuid TEXT NOT NULL UNIQUE,
    parent_id INTEGER REFERENCES keywords(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    name_key TEXT NOT NULL,
    synonyms_json TEXT NOT NULL DEFAULT '[]',
    export INTEGER NOT NULL DEFAULT 1,
    export_parents INTEGER NOT NULL DEFAULT 1,
    export_synonyms INTEGER NOT NULL DEFAULT 1,
    created_unix_ms INTEGER NOT NULL
);
CREATE UNIQUE INDEX keywords_sibling ON keywords(COALESCE(parent_id, 0), name_key);

CREATE TABLE photo_keywords (
    photo_id TEXT NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
    keyword_id INTEGER NOT NULL REFERENCES keywords(id) ON DELETE CASCADE,
    PRIMARY KEY (photo_id, keyword_id)
) WITHOUT ROWID;
CREATE INDEX photo_keywords_keyword ON photo_keywords(keyword_id, photo_id);

-- 'file': still following the file's keywords; 'catalog': changed here.
ALTER TABLE photos ADD COLUMN keywords_origin TEXT NOT NULL DEFAULT 'file'
    CHECK (keywords_origin IN ('file', 'catalog'));

-- Where a collection or keyword came from, so imports and the backfill
-- are idempotent.
CREATE TABLE lightroom_items (
    catalog_path TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('collection', 'keyword')),
    lightroom_key TEXT NOT NULL,          -- Lightroom's item id, or the stored path for the backfill
    local_id INTEGER NOT NULL,            -- collections.id or keywords.id
    PRIMARY KEY (catalog_path, kind, lightroom_key)
) WITHOUT ROWID;
```

The SQL is a sketch of the shape, not the final migration. The parent of
a collection must be a set; the archive API enforces it.
`name_key` is computed in Rust, because SQLite's `NOCASE` folds only
ASCII and would treat `Ærø` and `ærø` as different.

### Migration

Forward-only, in one immediate transaction after the usual backup,
reading only the archive:

1. Create the tables and the Quick Collection.
2. For each photo, take its effective keywords (the archive edit's list
   if it has one, otherwise the file's), and place each one by the rule
   in [Who owns a photo's keywords](#who-owns-a-photos-keywords), using
   the file's stored hierarchical keywords. Photos with an archive edit of
   their keywords get `keywords_origin = 'catalog'`.
3. Remove the keywords from `photo_descriptive_edits` (the other fields
   stay), so there is one place that holds them; delete edit rows left
   empty.
4. `lightroom_links` is not touched: the backfill is an explicit step
   with a dry run.

Every photo keeps exactly the keyword names it has today; they only gain
a place in the tree where the file said so. Rendering, exports and the
filter give the same results until the tree is changed (except that
export then also writes paths for keywords placed from the file's
hierarchy, which is the point).

### Code

- `catalog-sqlite` gains a `collections` and a `keywords` module beside
  `library.rs`: the tree, memberships, counts, and the undo records.
- `Library::descriptive` keeps returning a `Descriptive` whose `keywords`
  and `hierarchical_keywords` come from `photo_keywords` and the tree, so
  the Info panel and export keep their inputs.
- `PhotoFilter::keywords` becomes keyword ids (subtrees), matched in SQL;
  `PhotoFilter` gains `source` (#227).
- `lightroom-import` gains the tree and collection plan, and `catalog.rs`
  reads all keywords and collections, not only those applied.

## Performance

Measured on a synthetic archive of 100,000 photos with 2,000 keywords
(300,000 assignments) and 500 collections (200,000 memberships):

| Operation | Budget |
|---|---|
| Sidebar counts for COLLECTIONS and KEYWORDS | under 100 ms on first paint (one grouped query each; keyword counts per subtree with distinct photos via a recursive query), then updated in place |
| Showing a collection or keyword source of 5,000 photos | under 100 ms to the first thumbnails |
| B on 500 selected photos | one transaction, under 20 ms; the tile badges update in the same frame |
| Assigning a keyword to 5,000 photos | under 50 ms |
| The selection's checkboxes in KEYWORDS | under 10 ms per selection change for 1,000 selected photos (one grouped query over the selection) |
| A smart collection's count | under 100 ms; re-counted at most twice a second while rating |
| Backfill for 50,000 linked photos | a few seconds with progress, off the UI thread; one transaction |

## Commands and `ui.inspect`

| Command | Parameters | Does |
|---|---|---|
| `library.collection.new` | `name`, `parent`, `kind` (`collection`, `set`, `smart`), `rules` (smart), `add` (`selection`, `quick`), `target` | New Collection…; for `smart` without `name`, the rules editor |
| `library.collection.rename` | `collection`, `name` | Rename |
| `library.collection.move` | `collection`, `parent` | Move to Set |
| `library.collection.delete` | `collection` | Delete (photos untouched) |
| `library.collection.add` | `collection` (default: the target), `photos` (default: the selection) | Add |
| `library.collection.remove` | `collection`, `photos` | Remove |
| `library.collection.toggle` | `collection` (default: the target), `advance` | B and Shift-B |
| `library.collection.target` | `collection` | Set as Target Collection |
| `library.collection.rules` | `collection`, `rules` | Replaces a smart collection's rules (a folder rule's value may be the folder's absolute path); without `rules`, Edit Rules… |
| `library.keyword.assign` | `keywords` (paths or ids), `photos`, `remove` | Cmd-K, the checkboxes, `info.set` for keywords |
| `library.keyword.new` | `path` | New Keyword |
| `library.keyword.edit` | `keyword`, `name`, `parent`, `synonyms`, `export`, `export_parents`, `export_synonyms` | Rename, Move, Edit Keyword |
| `library.keyword.merge` | `keyword`, `into` | Merge Into |
| `library.keyword.delete` | `keyword` | Delete |
| `library.keyword.purge` | | Purge Unused Keywords |
| `lightroom.backfill` | `apply` (false: the dry run) | Apply Lightroom Collections and Keywords |

`info.set` with `field: keywords` keeps working and accepts paths.
`library.source` (#227) takes `collection` and `keyword` sources.

`ui.inspect` gains, under `library`:

```json
{
  "target_collection": { "id": 7, "name": "Rome 2024" },
  "collections": [
    { "id": 2, "kind": "set", "name": "Books", "children": [
      { "id": 7, "kind": "collection", "name": "Rome 2024", "photos": 12 } ] },
    { "id": 1, "kind": "quick", "name": "Quick Collection", "photos": 0 }
  ],
  "keywords": [
    { "id": 10, "path": ["Places", "Denmark"], "photos": 840, "selected": "all",
      "synonyms": [], "export": true, "children": 2 }
  ]
}
```

Smart collections are `"kind": "smart"` in `collections` and in the
sidebar rows, and `library.smart_editor` describes the open rules editor
(its rows, `count`, `error` and `count_ms`), `null` when closed.

The keyword list in `ui.inspect` is the visible part of the tree (open
levels only), so it stays small. Each tile entry gains `in_target`, and
the Info entry gains `collections` and `keywords` (as paths).

## Menus and keys

### The Library menu

#227 adds a **Library** menu. This proposal adds:

```text
Library
  …(#227's folder and volume items)
  ──────────────
  New Collection…                 ⌘N
  New Collection Set…
  New Smart Collection…           (step 5)
  Add to Collection…
  Add to Target Collection        B
  Target: Quick Collection
  Clear Quick Collection
  ──────────────
  Add Keywords…                   ⌘K
  Purge Unused Keywords
  ──────────────
  Apply Lightroom Collections and Keywords…
```

### Keys

Existing bindings that must not clash: in the grid Esc, C, N, D, I, E,
Space, Return, Shift-Tab, the arrows and the culling keys (**P**, X, U,
0–9, with Shift to advance); in the Loupe Left, Right, Z, Space, F, D, C,
N, Return, Esc, G, Tab, I; in Develop R, Q, M, **L (Presets)**, W, Left,
Right, Z, J, **O (Lightroom reference)**, F, Y, \\, comma, period, C, E,
Tab, Esc, G; in the Masks tool L, E, **K**, I, H, O, X; in Compare S and
L; in Survey `/`, Backspace and Delete; the menu keys Cmd-O, Shift-Cmd-E,
Cmd-Z and its variants, Cmd-A, Cmd-[ and Cmd-], Shift-Cmd-C, -V, -S, -N,
-R, Cmd-0, -1 and -2; and #227's Tab (sidebar) and Shift-Cmd-O.

| Key | Where | Does | Why it is free and Danish-safe |
|---|---|---|---|
| **B** | Grid, Loupe, Develop (no tool active), Compare, Survey | Toggle the selection or the current photo in the target collection | Unbound in every scope; a plain letter |
| **Shift-B** | Same | Toggle and go to the next photo | Matches Shift with the culling keys |
| **Cmd-K** | Grid, Loupe, Develop | Add Keywords… | Unused as a menu key; plain **K** stays the brush in the Masks tool, which is unaffected |
| **Cmd-N** | Anywhere (menu) | New Collection… | Unused; Shift-Cmd-N (Settings) is different |
| **Delete**, **Backspace** | Grid, with a collection source | Remove from the collection | Unbound in the grid; in Survey they keep removing a photo from the survey |
| `>` | Keyword fields | Path separator | Shift and the key left of Z on a Danish Mac keyboard; no Alt (`\|` needs Alt) |

In the crop, spot and mask tools B does nothing (the tools take the
keyboard); Esc out of the tool first.

## Undo

Every change is one step on the Library's session undo stack (Cmd-Z in
the grid, Option-Cmd-Z anywhere), with a description ("Add 12 photos to
Rome 2024", "Assign Copenhagen to 30 photos", "Delete collection
Iceland"):

| Step | Holds |
|---|---|
| Membership changes (B, add, remove) | The photos whose membership changed |
| Collection create, rename, move, delete | The collection row(s) and, for delete, its memberships and its children |
| Keyword assignments | The photo and keyword pairs added and removed, and each photo's previous `keywords_origin` |
| Keyword create, rename, move, edit, merge, delete | The keyword rows, and for merge and delete their assignments |
| Lightroom import, backfill | Everything they created and assigned |

In Develop, Cmd-Z undoes the photo's develop history as today; a B or
Cmd-K made in Develop is undone with Option-Cmd-Z, like culling made in
Develop. The step's description in the Photo menu says what it will undo.

## Clean room

Everything here is described in our own words from the issue and
general knowledge of how photo organisers behave; no code, text or
assets from other applications. The Lightroom catalog is read as data,
read-only, as #212 does: anything still unknown about it (where it keeps
keyword synonyms and export flags, how smart-collection rules are stored)
is learnt by inspecting the schema and rows of a **copy** of a real
Lightroom catalog with SQLite, never the original, and only the facts needed to map
data are written down. The rule names in the dry run's "skipped" list are
shown as the Lightroom catalog stores them, so you can recognise them.

## Testing

- **Archive:**
  - the migration: effective keywords preserved exactly, placement from
    the file's hierarchical keywords, `keywords_origin`, edits cleaned,
    links untouched; Danish names (`Ærø`/`ærø` the same sibling);
  - the tree: sibling uniqueness, move, merge (synonyms carried), delete
    with descendants, implied ancestors in filtering and counts (a photo
    counted once per subtree);
  - collections: sets, kinds, the Quick Collection's rules, cascade on
    photo removal and its undo, relinked photos keep memberships.
- **Indexing:** a file's keywords adopted at first index; re-adopted
  while `file`; not after a change here.
- **Export:** both choices; flags (excluded keyword cut out of paths,
  parents, synonyms, no duplicates); the `lr` namespace; shortening drops
  paths before flat keywords; IIM keywords; reading the export back with
  `raw-loader` gives the paths.
- **Lightroom:** synthetic `.lrcat` files with nested sets, empty
  collections, a Quick Collection, smart collections (skipped, and from
  step 5 mapped and skipped), keywords with `|` or `/` in names; the
  three policies with paths; re-import idempotent; import undo keeps
  collections used since; the backfill from stored links (keywords
  removed since are not added back, ambiguous names listed, idempotent);
  the `.lrcat` byte-identical afterwards.
- **UI (`ui_check`):** the COLLECTIONS and KEYWORDS sections with counts,
  ●, checkboxes (all, some, none), the New Collection sheet, Cmd-K's
  popup with path completion on a Danish layout (`>` typed with Shift),
  B and Shift-B in each view, Delete in a collection source, the
  Collections row in Info, the export dialog's Keywords choice, the smart
  collection editor (step 5).
- **Control demo:** a script that builds a set, two collections and a
  keyword tree with commands, toggles B, exports with both choices and
  reads the results.

## Phasing

Each step is one PR with its own tests, measurements and user-guide
update.

```mermaid
flowchart LR
  F2["#227 step 2:<br/>sidebar shell"] --> C1["Step 1: collections,<br/>Quick Collection, B"]
  C1 --> C2["Step 2: keyword tree,<br/>sidebar, filter"]
  C2 --> C3["Step 3: export<br/>with hierarchy"]
  C2 --> C4["Step 4: Lightroom import<br/>and backfill"]
  C1 --> C4
  C4 --> C5["Step 5: smart collections,<br/>and their import"]
  C5 --> L["Later: custom order,<br/>drag and drop, keyword sets"]
```

| Step | Scope | Visible result |
|---|---|---|
| 1. Collections | `collections` and `collection_photos` (library v8, with the keyword tables created empty so the version is not split), the COLLECTIONS section and ARCHIVE's Quick Collection, sets, New Collection… (Cmd-N), the target collection, B and Shift-B in every view, the ● badge, Delete in a collection source, Add to Collection…, the Info panel's Collections row, undo steps, `library.collection.*` | Picking a book's photos with one key |
| 2. Keyword tree | The keyword migration (effective keywords into the tree), the file-or-archive ownership, the KEYWORDS section with counts and checkboxes, Edit Metadata and Cmd-K with paths, rename, move, merge, delete, purge, synonyms and export flags (Edit Keyword…), filtering in SQL with subtrees, `library.keyword.*` | Places › Denmark › Copenhagen, and clicking Denmark |
| 3. Export | The Keywords choice, `lr:hierarchicalSubject`, the flags, shortening order. *Implemented:* see [technical direction](../tech/exporting-keywords-with-their-hierarchy.md#exporting-keywords-with-their-hierarchy-228-step-3); paths are dropped first, then the caption is cut, then flat keywords | Exports that other apps file under the right keywords |
| 4. Lightroom | The import's keyword tree and collections (including empty ones and the Quick Collection), merge by path, `lightroom_items`, structured paths in the links, the dry run's new section, import undo; the backfill command with its dry run; re-checking a copy of a real Lightroom catalog for synonyms, export flags and smart-collection rules | Your Lightroom collections and keywords, also for what you already imported |
| 5. Smart collections (**done**) | Rules JSON and its SQL translation, the editor sheet, live counts, Lightroom smart collections imported when every rule maps | "Five stars, last 12 months" keeps itself up to date; 11 of the test catalog's 15 Lightroom smart collections import |
| Later | Custom order of collections and of photos in a collection; drag and drop onto the sidebar; keyword sets (a palette of nine keywords on number keys in a mode); writing keywords to XMP sidecars (#171) | Each its own issue |

If collections are wanted before #227's step 2, step 1 can bring the
sidebar shell (ARCHIVE and COLLECTIONS) itself, and #227 adds FOLDERS to
it later. The library versions then swap: this proposal's tables would be
v7 and #227's rebuild v8. Neither migration depends on the other.

## Decisions

The first draft was reviewed on 2026-11-22 and the recommended answer
was taken for every question. On 2026-11-23 question 16, raised by the
offline previews of [#227's design](folders-and-volumes.md#decisions),
was answered as a trial default.

1. **Smart collections.** *Decided:* later, as step 5. Until then the
   Lightroom import lists smart collections as skipped.
2. **The quick-collection key.** *Decided:* **B** toggles the selection
   or the current photo in the target collection and **Shift-B** toggles
   and moves on, in the grid, the Loupe, Develop, Compare and Survey.
3. **A target collection.** *Decided:* any collection can be set as the
   target (Set as Target Collection), with ● in the sidebar showing which;
   the Quick Collection is the default.
4. **Typing paths.** *Decided:* `>` separates levels when typing (`Places
   > Denmark > Copenhagen`), paths are shown with `›`, and pasted `|`
   paths are accepted.
5. **Keyword ownership.** *Decided:* a photo's keywords are adopted from
   the file when it is first indexed and follow the file until changed
   here; then they are the archive's.
6. **Synonyms.** *Decided:* in step 2, searchable and optionally exported.
7. **Export default.** *Decided:* **With hierarchy** (keywords with their
   parents, plus `lr:hierarchicalSubject`), with **Leaves only** as the
   other choice.
8. **Excluded keywords.** *Decided:* a per-keyword *Include on export*
   flag (left out of paths too), with *Export parents* and *Export
   synonyms* beside it.
9. **Removing from a collection.** *Decided:* **Delete** or **Backspace**
   in the grid, with a collection as the source, removes the selected
   photos from it without asking; it is undoable and never touches files.
10. **Where Lightroom collections go.** *Decided:* at the top level,
    merged by path with existing ones.
11. **Lightroom's Quick Collection.** *Decided:* imported as the ordinary
    collection "Quick Collection (Lightroom)".
12. **Unused Lightroom keywords.** *Decided:* only keywords applied to
    imported photos and their parents, with "Also import unused keywords"
    for the rest.
13. **The backfill.** *Decided:* an explicit command (Library ▸ Apply
    Lightroom Collections and Keywords…) with a dry run and one undo
    step, not part of the migration.
14. **Smart collections that do not fully map.** *Decided:* skipped and
    listed with the first rule that did not map.
15. **Drag and drop.** *Decided:* later, after a spike on Slint's support.
16. **Collections and offline previews.** *Decided (trial):* collections
    and sets have **Available Offline**, pinning offline previews of their
    members as a folder's mark does (#227), and *In a collection* is one of
    the rules a volume's *Selected* policy can use, off by default. Like
    #227's other preview settings, both can be changed later at no cost
    beyond the previews made or evicted
    ([Changing the policy](folders-and-volumes.md#changing-the-policy)).

### Made while implementing step 5

Recorded on #228's step 5 PR; each can be changed.

- No schema change: `collections.rules_json` (library v8) holds the rules.
- Smart collections have no *Available Offline* (they would pin whatever
  matches today); later, if wanted.
- A smart collection is never the target and takes no photos (Add to
  Collection… says why; Delete in a smart source does nothing).
- Date rules use the local calendar; photos without a capture date match
  no date rule.
- The editor leaves out a rule that cannot be read yet from the live
  count (and marks it), rather than showing no count.
- A new rule starts as *Rating is at least ★*; a new group matches *any*.
- Lightroom's camera rule *is* maps to *ends with* (Lightroom's camera
  text is the model, ours is make and model).
- Importing again keeps an already imported smart collection as it is;
  undoing an import keeps a smart collection whose rules were edited
  since.
- The backfill (Apply Lightroom Collections and Keywords…) does not create
  smart collections: the links do not record them. Importing the Lightroom catalog
  again does.
