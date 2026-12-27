### Exporting keywords with their hierarchy (#228, step 3)

> Historical note: this page refers to the former `pwl` tool, removed in #503.

Export writes keywords per [the design](../design/collections-and-keywords.md#export).
No schema change.

- **Types.** `photo_metadata::KeywordExport` (`WithHierarchy`, the
  default, or `LeavesOnly`) is the dialog's choice;
  `photo_metadata::ExportKeywords` holds both answers for one photo (the
  flat list with hierarchy, the paths, the leaves), so the job is built
  before the choice is read. `KeywordTree::export_keywords(assigned)`
  computes it: only keywords with *Include on export*; with hierarchy the
  assigned keywords (sorted as the tree), then the included ancestors of
  those with *Export parents* (top first), then the synonyms of those with
  *Export synonyms*, de-duplicated by `name_key` (NFC, lower case), so
  trimming from the end drops synonyms, then parents, then leaves. A path
  runs from the top and stops before the first excluded level
  (`Clients|ACME|Brief` with ACME excluded is `Clients`; an excluded top
  level gives no path); *Export parents* does not shorten paths.
- **Writing.** `render_core::export::with_keywords(descriptive, keywords,
  choice)` puts them into the `Descriptive` the writer embeds:
  `dc:subject` and IPTC-IIM 2:25 get the flat list, and
  `lr:hierarchicalSubject` (an `rdf:Bag` in the `lr` namespace) the
  `|`-separated paths. Without archive keywords (the CLI, or a photo with
  no archive record) the file's own keywords are used, its paths kept with
  hierarchy and dropped with leaves only.
- **Shortening.** The XMP packet must fit one APP1 segment: paths are
  dropped from the end first, then the caption is cut (to ¾ each pass),
  then flat keywords from the end, each step counted to the byte. IIM
  keywords are trimmed and cut to 64 bytes, de-duplicated (ignoring case)
  after cutting, and dropped from the end until the APP13 segment fits;
  before, the whole IIM block was left out.
- **Desktop and control.** `ExportSettings.keywords` is stored as
  `keywords=hierarchy|leaves` (missing or unknown: hierarchy). The
  dialog's KEYWORDS row (`export.keywords`, a ComboBox, disabled with
  metadata off) sits under METADATA. `export.start` takes `keywords`
  (`hierarchy` or `leaves`), and `ui.inspect`'s `export` reports it.
  `pwl export` gains `--keywords hierarchy|leaves`.
- **Tests.** `export_keywords_follow_the_flags_and_cut_paths_at_excluded_levels`
  (archive), the writer's unit tests (namespace, shortening order, IIM
  fitting), `keyword_choices_are_embedded_and_read_back` (render-core;
  read back by raw-loader, by an IPTC-only reader and by exiftool when it
  is installed) and the desktop's
  `export_writes_keywords_with_their_hierarchy_or_leaves_only`, which
  exports Lightroom's `Places › Denmark › Copenhagen` with Denmark
  excluded and København a synonym from the dialog both ways.
