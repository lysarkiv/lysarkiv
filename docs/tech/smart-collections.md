### Smart collections (#228, step 5)

A smart collection's photos are whatever its rules match now, per
[the design](../design/collections-and-keywords.md#smart-collections). No
schema change: v8's `collections.rules_json` holds the rules and
`kind = 'smart'` marks the row; smart collections have no membership rows.

- **Rules.** `catalog_sqlite::CollectionRules` (`smart.rs`) parses and
  writes `{"version": 1, "match", "rules"}` with groups one level deep.
  Unknown versions, fields and operators are refused, not dropped, so a
  newer archive's rules are never silently narrowed. References are ids
  (keywords, collections, volumes; folders as `{"volume", "path"}`), so
  renames and moves keep them; a keyword given as a path is resolved to its
  id when saved.
- **SQL.** A `Compiler` turns the rules into one `Condition` (SQL text,
  bound values, and whether it reads the folder or volume) over the photo,
  its metadata and its descriptive edits. Text rules compare
  `lysarkiv_fold(...)`, a Rust function registered on every connection (NFC,
  case-folded, accents removed, as the Library search). Keyword rules use
  the keyword tree, so a keyword matches its subtree; collection rules read
  memberships, or expand a smart collection's own rules (a circle of smart
  collections is refused when saved). Capture dates compare local-calendar
  days; relative ranges ("in the last 12 months") are
  `date('now', 'localtime', ...)`, so they move with the clock. The folder and volume joins are added only when
  a rule reads them: with them SQLite visits photos in folder order with a
  lookup each, several times slower for metadata rules at 100,000 photos.
  For the same reason the grid's row query (`Condition::rows_sql`) selects
  the matching ids in a subquery and joins the rest by id.
- **Descriptive fields (#191 D).** Title, caption, copyright, city and
  country read the archive's edit when there is one, else the file's
  (`descriptive_at`: an edit's `$.edits.city` over the file's
  `$.descriptive.location.city`). Creator reads the edit as a one-entry
  list over the file's `creators`: *is*, *starts with* and *ends with*
  match one creator (`json_each`), *is not* means none does, and the
  other operators read the creators joined as one text. **Has location**
  is a GPS position (sidecar, embedded XMP or EXIF, as
  `PhotoDetails::gps`) or any location text, the same fields export's
  *All except location* leaves out. All are photo-level, so they never
  take the per-version path. They are new field names in rules format 1:
  older files load unchanged, and an older build refuses a rule with a
  field it does not know (as for #320's fields), rather than every rule a
  version bump would make unreadable.
- **Library API.** `create_smart_collection`, `smart_rules`,
  `set_smart_rules`, `check_rules`, `count_rules`, `smart_counts` (every
  smart collection, and every set with one below it, in one pass),
  `collection_photo_ids` and `rules_photos`. Adding photos to a smart
  collection is refused with a reason; the Add to Collection picker and the
  target never offer one.
- **Counts off the UI thread.** `apps/desktop/src/library/smart.rs` runs a
  `Counter` thread with its own read connection. It recounts after a change
  (the UI's writes say so at once; others' commits are polled every
  250 ms in `Library::rule_input_changes`, a counter that triggers on the
  tables rules read raise (library schema v20, #518), so writes rules
  cannot see, such as Lightroom thumbnails, cause no recount), at
  least 500 ms apart, and then lists the photos of the smart source on
  screen so the grid follows its rules. The editor's rules are counted
  150 ms after the last change; a newer request replaces an older one, and
  an incomplete rule is left out of the count. Answers come back on a
  channel the UI drains on its update tick (`drain_smart`); an editor count
  for rules changed since is dropped, and the grid reloads only when the
  smart source's members differ from the rows shown.
- **Editor.** `crates/desktop-ui/ui/smart.slint` (`SmartState`): one row per rule with field,
  operator and value controls shaped by the field (dropdown, text, number,
  date, range), groups one level deep, match any/all, and the live count.
  What is typed stays a `DraftRule` until counted or saved, when names and
  paths are looked up; errors name the rule and block Save.
- **Folder picker (#247).** Folder choices use FOLDERS' archive tree,
  independent of its expanded rows, as **volume › relative path**. Empty
  registered roots, intermediate folders and offline volumes are included;
  SQL accepts roots and intermediate folders even without their own photos.
  The draft choice ID is the serialized `{"volume": id, "path": "relative/path"}`
  value, not a derived absolute path, so reopening and saving offline or
  after a remount does not change it. An unavailable choice is shown as
  unavailable rather than replaced by the first folder. No migration or
  schema version is used: the library stays at v15, and existing stored
  Folder rules already have this representation. Old raw-path control
  input still resolves through `rules_from_value` before saving, and a
  raw path passed to the editor's value callback is resolved too.
  `cargo xtask control-demo --only smart-folders` captures the editor and
  its open folder picker; headless checks live in `ui_check/smart_folder_checks.rs`.
- **Undo.** Creating is a `CollectionOp::Created` step as for collections;
  editing rules is `CollectionOp::Rules { before, after }` ("Edit rules of
  Name"); delete and restore carry `rules_json` with the row.
- **Control.** `library.collection.new {kind: "smart", name, rules}`
  (without `name` it opens the editor) and
  `library.collection.rules {collection, rules?}` (without `rules` it opens
  the editor); both take a folder rule's value as the folder's absolute
  path too (`rules_from_value`). `ui.inspect`'s collections are `"kind": "smart"` with their
  current count in `photos`, and `library.smart_editor` shows the open
  editor's rows, count, `count_ms` and error.
- **Lightroom.** `lightroom-import/src/smart.rs` reads the stored Lua table
  as data (a small parser for tables, strings, numbers and booleans, never
  evaluated) into a `SmartGroup` and maps it with `map_smart`. Any rule
  with no counterpart here keeps the collection skipped, and the dry run
  lists it with that rule and why. Imported smart collections are placed
  like collections (`lightroom_items`, merge by name); a re-import keeps an
  existing one, and the import's undo keeps one whose rules were edited
  since. On a copy of Thomas's Lightroom catalog 11 of 15 smart collections import;
  the rest use *File type is Video*, *Has GPS data* and *Edit date*.
- **Cost.** `smart_collections_at_scale` (ignored test in
  `crates/catalog-sqlite/tests/smart.rs`) on 100,000 synthetic photos,
  laptop, release, load average 30–60: counts 5–150 ms (rating 42 ms,
  keyword subtree 69 ms, last 12 months 91 ms, camera contains 111 ms,
  title and ISO 153 ms, folder 5 ms); every one of 11 counts 0.5–0.75 s on
  the worker; a smart source's grid load 16–930 ms against All Photos'
  2.0 s. Before the join change, date and camera counts took 400–800 ms.
