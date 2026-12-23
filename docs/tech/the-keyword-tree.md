### The keyword tree (#228, step 2)

Keywords follow [Collections and keywords](../design/collections-and-keywords.md):
one tree, a photo given a keyword implicitly has every keyword above it.

- **Archive.** `library` v9 moves every photo's effective keywords (the
  descriptive edit's list if there is one, else the file's) into
  `keywords` (a tree through `parent_id`; sibling names unique by the NFC,
  lower-cased `name_key`, so `ÆRØ` and `ærø` clash and `Æ` never folds to
  `AE`; synonyms and the three export flags) and `photo_keywords` (the
  assigned keywords only; ancestors are implied). A name is placed at the
  path of the file's `|`-separated hierarchical keyword ending in it, else
  on the one keyword of that name, else at the top level. The keyword list
  leaves `photo_descriptive_edits`, so the tree is the only copy.
  `keywords_name` indexes names anywhere in the tree.
- **Ownership.** `photos.keywords_origin` is `file` until the keywords are
  changed here (assign, remove, merge, delete), then `catalog`. Indexing
  a file-owned photo replaces its assignments with what the file says,
  placed as above; an archive-owned photo's are never touched by a scan.
  Renaming, moving and editing keywords keep the origin: the photo's
  keywords are the same keywords. Lightroom's import (step 4) places whole
  paths; see below.
- **Reading.** `LibraryPhoto.keywords` (`PhotoKeywords`) holds the
  assigned ids (read with the row by one `group_concat`), their scope
  (with every ancestor, for the filter, the chips and the checkboxes) and
  the lower-cased search text (names, ancestors, synonyms).
  `effective_descriptive` lists the assigned names, sorted. A keyword
  filter or source is SQL: `photo_id IN (… keyword_id IN <recursive
  subtree>)`. Counts (photos per keyword with its subtree, each photo once)
  walk `photo_keywords` once in Rust, stamping each ancestor per photo.
- **Changes.** `Library::{create,assign,edit,merge,delete}_keyword(s)` and
  `purge_unused_keywords` each run in one transaction and return a
  `KeywordChange` (the subtree's rows before and after, assignments added
  and removed, origins changed), which `undo_keywords`/`redo_keywords`
  replay exactly; ids are `AUTOINCREMENT`, so undo puts a deleted keyword
  back under its id. In the desktop each change is one
  `LibraryStep::Keywords`.
- **Desktop.** `library::keywords` keeps the tree, counts and which levels
  are open (`library.sidebar_opened`, shared with FOLDERS; keyword levels
  start closed), and adds KEYWORDS rows to the sidebar's one list, after
  FOLDERS and COLLECTIONS and independent of them. Checkboxes come from the edit targets'
  scopes in memory. Typed keywords go through `KeywordTree::resolve`: a
  name, a `>` path or a pasted `|` path; a bare name in several places is
  an error naming a path. The Info field's names resolve against the
  photo's own keywords first.
- **Control.** `library.keyword.{assign,new,edit,merge,delete,purge,filter}`,
  `library.source {kind: keyword}`, `library.sidebar {section: keywords}`
  and `library.filter`'s `keyword` (a name, a path or `#id`, filtering the
  subtree); `ui.inspect`'s `library` gains `keywords` (`count`,
  `targets`, the `tree` with each keyword's `path`, `photos`, `selected`,
  synonyms and export flags, the sidebar `filter` and the `dialog`),
  sidebar rows gain `check`, `dimmed` and `locked`, and `info` gains
  `keywords` (paths).
- **Cost.** Measured on an M-series laptop (release) with
  `the_keyword_tree_at_scale` (ignored; `cargo test --release -p
  catalog-sqlite --test keywords -- --ignored --nocapture at_scale`):
  100,000 photos with three of 2,000 leaves each (2,220 keywords, 300,000
  assignments). Counts 28 ms, the tree 2 ms, checkboxes for 1,000 selected
  0.2 ms; a keyword as the source 6 ms for 150 photos, 33 ms for 1,400 and
  256 ms for 14,150, of which the subtree query is 18 ms and the rest
  reading the rows (All Photos takes 2.1 s with or without keywords, about
  half of it decoding the descriptive JSON). Assigning a new path to 5,000
  photos takes 230 ms (undo 204 ms), deleting a keyword with 110 below it
  and 14,150 photos 324 ms (undo 311 ms), a rename 0.1 ms. The writes are
  I/O-bound: photo ids are random UUIDs, so 5,000 photos touch most pages
  of `photo_keywords` and `photos`, and the commit runs a WAL checkpoint
  (without it, assigning takes 119 ms). Indexing adopts a file's keywords
  for 0.23 ms per photo. Migrating to v9: a copy of a real 102-photo v6
  archive 28 ms (v7, v8 and v9 with the backup), 100,000 synthetic photos
  from v8 4.0 s.
