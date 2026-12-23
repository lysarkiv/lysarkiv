### The Lightroom reference (#185, phase 2)

Develop settings from Lightroom are not converted, so the old look is
shown instead: O in Develop (`view.reference`, View ▸ Show Lightroom
Reference) puts Lightroom's own preview of the open photo on the left half
of the stage and our develop on the right. It is off by default and lasts
for the session. O, not L: L is the Presets panel's in Develop (#188).

- **Where it comes from.** A photo imported from a Lightroom catalog has a
  `lightroom_links` row (phase 1); the latest import's link names the
  catalog and the image's `id_local`. Beside `<name>.lrcat` lies
  `<name> Previews.lrdata`: `previews.db` (SQLite, opened through the
  immutable URI and `query_only`, as the catalog is) maps the image to a
  preview uuid, digest and two-letter orientation code. The preview is
  either one `.lrprev` (a text header and a pyramid of baseline JPEGs,
  the header naming the colour space) or, as recent Lightroom versions
  write it, one plain JPEG per level named `<uuid>-<digest>_<long edge>`
  (colour space from `previews.db`); both are in the stored (sensor)
  orientation. On Thomas's catalog a sample of 3,000 previews was 41 %
  `.lrprev` and 58 % per-level files, and all 91 photos on disk had
  per-level files. The layout was learnt clean-room from the files
  (`crates/lightroom-import/src/previews.rs`; see the technology register).
- **Extracted once.** `lightroom_import::ensure_reference` takes the
  smallest level with a long edge of at least 2560 px (else the largest),
  scales it down to 2560 px if larger, converts it to sRGB (`moxcms` matrix-shaper transforms for AdobeRGB,
  Display P3 and ProPhoto; anything else is taken as sRGB), applies the
  orientation, and writes it into our preview cache as a JPEG (quality
  92, `references/xx/yy/<key>.jpg`, never trimmed) with a
  `preview_cache` row of kind `reference`, origin `lightroom` (library
  v6). The key hashes the photo, catalog path, preview uuid and digest
  and `REFERENCE_PIPELINE_VERSION`; the row's source fingerprint records
  the preview, level, quality, profile and orientation code. A cached
  reference is used without opening Lightroom's files at all, so it
  survives the Lightroom folder moving or going away; bumping the
  pipeline version extracts again.
- **On the stage.** `library::reference::ReferenceView` (owned by the
  `LibraryController`, told of every photo Develop opens) runs one worker
  thread with its own archive connection; the latest request wins, and a
  result for a photo already stepped past is only remembered. The pane
  (`ui/reference.slint`) is a fitted image with a chip, or why there is
  none (not imported from Lightroom, no previews folder, never rendered,
  file missing, unreadable). It shows only in Develop: Compare and the
  Loupe keep their own layouts. The two panes are static: zoom is not
  linked, as a preview is far smaller than the original.
- **Reported.** The dry run counts the matched photos with a preview
  ("Lightroom previews") and names the first 20 without one; the Info
  panel's Lightroom section (catalog, recorded path, reference status)
  looks up a linked photo's preview in `previews.db` once per session
  without decoding it. `ui.inspect`'s `reference` has the state.
- **Caveats.** A preview is what Lightroom last rendered, which can be
  older than the final develop. Orientation codes AB, BC, CD and DA
  (as stored, 90° clockwise, 180°, 90° counter-clockwise) were checked on
  real previews; the mirrored codes are derived and not yet seen in a
  checked sample.
