### Collections and the Library sidebar (#228, step 1)

Collections, collection sets and the Quick Collection follow
[Collections and keywords](../design/collections-and-keywords.md); the
Library sidebar is the shell of
[Folders and volumes](../design/folders-and-volumes.md) with ARCHIVE and
COLLECTIONS only.

- **Archive.** `library` v8 adds `collections` (a tree through
  `parent_id`, `ON DELETE CASCADE`; sibling names unique by an NFC,
  lower-cased `name_key`; `AUTOINCREMENT` ids, so undo puts a deleted
  collection back under its id and nothing else can have taken it) and
  `collection_photos`, plus the keyword tables, created empty so the
  version is not split across #228's steps. `catalog_sqlite::Library` reads
  the tree with counts in one query (a set counts the distinct photos
  below it), lists a collection's photos (a set's: every photo below it,
  once) and All Photos in path order with the grid's filter, and changes
  memberships in one transaction that reports what changed, for undo.
  v8 applies on top of #227's v7; until v7 lands there is no v7 entry.
- **Sources.** `library::collections::Source` is what the grid shows: a
  folder (scanned by the indexer as before), All Photos, or a collection.
  Archive sources are read synchronously when shown and again when their
  members change (a current photo that left steps to the one in its
  place); the filter is kept per source. A folder's scan keeps running
  when another source is shown; #227's FOLDERS lists the folder (this step
  kept an ARCHIVE row for the folder last opened until then).
- **Sidebar.** `Sidebar` keeps the collection list, the target collection
  and its members (for ●), and flattens the open levels of the tree into
  `CollectionState.rows`, one Slint list item per visible row, so
  #227's FOLDERS and the KEYWORDS section are more sections of the same
  list. It is the grid's side panel in `layout` (Tab, the splitter, Shift+Tab);
  its own width (`LayoutState.library-side-width`) and shown state
  (`LibraryState.sidebar-shown`) are the grid's, not the current view's,
  so the grid behind the Loupe and Develop never reflows. The layout file
  gains a `layout=2` line; older files show the sidebar. Closed levels and
  the target are kept there too (`library.sidebar_closed`,
  `library.target`).
- **B.** `library.collection.toggle` applies to what culling applies to:
  the grid selection, the Loupe's and Develop's photo, Compare's active
  side, Survey's active photo. It adds unless every photo is in the target
  already, then removes; `advance` (Shift-B) moves on as the culling keys
  do. Outside the grid it reports with a toast. The tools take every key,
  so B does nothing in the crop, spot and mask tools.
- **Undo.** Every change is one `LibraryStep::Collection` on the Library's
  undo stack, holding what changed (`CollectionOp`: the photos added, the
  memberships removed with their times, a created, renamed, moved or
  deleted subtree), so undo and redo replay exactly that. Choosing the
  target is a preference, not a step.
- **Control.** `library.source`, `library.sidebar` and
  `library.collection.{new,rename,move,delete,add,remove,toggle,target,pick,clear}`;
  `ui.inspect`'s `library` gains `source`, `sidebar` (shown, width,
  sections, rows), `target_collection`, `collections` (the tree with
  counts), `collection_dialog` and `in_target`; `info` gains
  `collections`; Survey's tiles `in_target`.
- **Cost.** Measured on an M-series laptop under heavy load (release):
  migrating a copy of a real 102-photo v6 archive to v8 took 11 ms
  (with the backup). With 50,000 synthetic photos in 20 collections of
  2,000 under one set: All Photos read 102 ms, a 2,000-photo collection
  5 ms, the set (11,500 distinct photos) 34 ms, the collection tree with
  counts 15 ms, B on one photo 0.08 ms and a photo's collections 0.02 ms.
  All Photos is read synchronously for now; past ~100k photos it should
  move to the indexing thread.
