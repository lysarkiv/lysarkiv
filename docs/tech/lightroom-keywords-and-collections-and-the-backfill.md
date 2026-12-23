### Lightroom keywords and collections, and the backfill (#228, step 4)

The Lightroom import brings Lightroom's keyword tree and its collections,
per [the design](../design/collections-and-keywords.md#lightroom-import). No
schema change: `lightroom_items` (created empty in v8) and the links'
existing JSON columns carry it.

- **Reading.** `Catalog::read` (and `Catalog::read_trees`, which skips
  images, for the backfill) reads every keyword with its parent, synonyms
  and the three export flags, and every set, collection, smart collection
  and the Quick Collection with its parent; a smart collection's first
  rule comes from its Lua table in `AgLibraryCollectionContent`
  (`smart_rules`). Applied keywords are those on any Lightroom image, plus
  their ancestors; the rest are "unused", imported only when asked.
- **Placing.** `lightroom-import` hands `catalog-sqlite` a `LightroomTree`
  (parents before children) and per photo the keywords to assign and the
  collections to join. `lightroom_tree::place_tree` finds each item first
  through `lightroom_items` (`catalog_path`, `kind`, Lightroom `id_local`,
  local id: wherever it was moved or however renamed since), then by name
  under the same parent (case-insensitive `name_key`, so collections merge
  by path), else creates it; a set or collection whose name a sibling of
  the other kind has becomes "Name (Lightroom)". Collections go at the
  top level; Lightroom's Quick Collection is the top-level collection
  "Quick Collection (Lightroom)". Keyword names with this app's separators
  (`, ; > › |`, line breaks) get `-` and are listed. Synonyms are merged;
  export flags are set on keywords created or found through
  `lightroom_items`, and a keyword of this archive's own found by name
  keeps its own.
- **Keywords per photo.** The policy decides as for the other fields
  (`plan::decide`); keywords compare as paths. `same_keywords` treats a
  photo whose keywords are Lightroom's paths, or their levels as flat
  top-level keywords, as equal, so those are tidied under every policy;
  flat top-level keywords the change leaves unused and childless, and
  named like a level of the tree, are deleted (`delete_flat_copies`).
  Memberships are added under every policy.
- **Links.** `keyword_paths_json` and `collections_json` hold
  `[{"path": [...], "id": n}]` (`LinkedPath`): the levels as Lightroom
  names them and its `id_local`. The first form (strings joined with `|`
  and `/`) is still read.
- **Undo.** Everything placed is recorded in a `TreeChange` (created rows,
  changed keywords, assignments, memberships, `lightroom_items` and link
  rows before and after, deleted flat copies). `undo_tree` takes it back
  and deletes what it created unless it has been used since (a photo
  added or assigned by hand, or a child), returning `TreeUndone` for the
  undo step's label; `redo_tree` recreates rows under their ids. The
  import's `restore_lightroom_import` does it in the same transaction as
  the culling and edits.
- **Backfill.** `Backfill::plan` reads links still in the first form,
  grouped by catalog. When the `.lrcat` is at its recorded path it is read
  (`immutable`, read-only, as for the import) to resolve each stored
  string to Lightroom's item, telling names containing `/` or `|` from
  nesting and bringing synonyms and flags; otherwise strings are split and
  the split collection paths listed. `Backfill::run` applies it in one
  transaction (`Library::backfill_lightroom`), or rolls it back for the
  dry run. Each stored keyword the photo still has, flat or at a path,
  moves to its path; flat levels are taken off; one taken off on purpose
  since is not added back. Links are rewritten to the new form, so a
  second run finds nothing. Links of undone imports are skipped. Empty and
  smart collections were never stored, so the backfill does not create
  them.
- **Desktop.** The dialog's COLLECTIONS AND KEYWORDS section, the
  "Also import unused keywords (N)" checkbox beside the policy and a
  details disclosure; the backfill reuses the dialog (Library ▸ Apply
  Lightroom Collections and Keywords…) and is one `LibraryStep::Backfill`.
  Control: `lightroom.unused {include}` and `lightroom.backfill {apply?}`;
  `ui.inspect`'s `lightroom` gains `backfill`, `tree`, `unused_label`,
  `include_unused` and `details`.
- **Cost.** On a copy of Thomas's 1.3 GB catalog (laptop, release):
  reading 2.6 s as before, the plan 0.1 s; the import with 482 keywords,
  226 sets and 439 collections 12 ms, undo 13 ms, a re-import 4 ms. The
  backfill reads the tree in 18 ms.
