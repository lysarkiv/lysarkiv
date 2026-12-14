### Survey: N-up (#132)

N (`library.survey`, View ▸ Survey) shows the photos selected in the grid
side by side, tiled to fit the stage, for culling a burst (Lightroom's
Survey view). It is the N-up companion to Compare, but a different
machine: Compare keeps two live `DevelopView`s, and N of them (each with
its develop source, tile cache and GPU planes) would not fit the 1.5 GiB
budget, so Survey shows previews of the stored edits instead and nothing
of Develop runs. It is Fit only: no zoom or pan.

- **A Library view.** `LibraryState.active` stays true (so `layout::View`
  is Library; the header and Info retain their visibility settings) and
  `SurveyState.active` marks the view; the grid's whole layout hides without
  changing its geometry, so its rows do not reflow or clamp its scroll
  offset. `SurveyView` (`ui/survey.slint`) overlays the Library stage, whatever
  rectangle the panels leave. The key scope is `survey`; `ui.inspect`
  reports `mode: "survey"` and a `survey` object (the photos, the active
  photo, each tile's rect in logical pixels, its preview size and source,
  the arrangement, and the previews' bytes) and `memory` (resident and
  peak resident bytes).
- **Layout.** `library::survey::arrange` tries every column count and
  keeps the grid of equal cells that shows the most photo area at the
  photos' aspect ratios (ties go to fewer columns); an incomplete last row
  is centred. Twelve 3:2 photos at 1440×900 are 4×3, four are 2×2. Gaps
  are `Metrics.survey-gap`.
- **Tiles.** Each tile is the photo fitted to its cell with a caption
  chip (file name, stars and label, as Compare's caption) and a flag chip;
  the active photo has a `Palette.accent` outline. Hovering a tile shows a
  small × (`survey.remove.N`) that removes it. A click makes a photo
  active.
- **Pixels.** A tile shows the grid thumbnail at once, then a preview made
  off the UI thread by two loader threads, at the tile's physical long
  edge rounded up to a bucket (512, 768, 1024, 1536, 2048 or 3072 px, so
  a small resize reuses it). An unedited (or geometry-only) photo's
  preview is its embedded camera JPEG, framed as Develop's stand-in (#87),
  unless the camera's JPEG is missing or smaller than the tile (the
  demo has one of 640 px; a tile that grows within its bucket, as when
  the Library sidebar hides for the survey, makes it again); then, and for an edited photo, it is rendered from
  its stored (or the default) settings by #108's path
  (`library_index::render_developed_at`, one strip worker per thread) and
  written to the developed-thumbnail cache under a key with the size
  (`developed_key_at`), so that cache's trim bounds and evicts it with the
  rest. Decoded previews are kept in a 160 MiB LRU (twelve tiles at
  1440×900 on a Retina screen take about 40 MiB), cleared when the survey
  ends. The active photo loads first, then the others in order; loader
  threads run at the on-screen thumbnail priority.
- **Keys.** The arrows move the active photo (Up and Down by row), Home
  and End to the ends; the culling keys cull it without auto-advance
  (`cull.*` runs on the active photo while surveying). `/` (`survey.remove`)
  takes the active photo out of the survey while it stays selected in the
  grid; on a Danish keyboard `/` is Shift+7, no Alt needed (shifted digits
  type symbols on every layout, so it never clashed with the 7 label key).
  Backspace and Delete are aliases (they are bound only in the crop
  scope). D (`survey.develop`) opens the active photo in Develop with the
  surveyed photos still selected; G, Esc or N (`survey.end`, also
  `view.grid`) returns to the grid with the original selection and the
  active photo current. The header shows the survey's title and Remove,
  Develop and Done buttons that run the same commands.
  With the source, sort and filter unchanged, returning keeps the grid's
  scroll position; the existing selection reveal moves it only if the
  active photo is outside the viewport.
- **Edge cases.** One selected photo surveys 1-up (the fitted photo, as a
  Loupe would show it); with none selected `library.survey` is disabled
  and N does nothing. Removing the last photo returns to the grid. A
  selection of more than 24 surveys its first 24, with a notice. Opening
  another folder ends the survey.

Measured by `cargo xtask control-demo` step 7 (a debug build, first thing
in a fresh launch, 1440×900 on a Retina screen, M2, 16 GB, load about 60):
twelve fixture photos (one edited) survey 4×3 with tiles 700 physical px
long, all sharp 18 s after N (most of it the edited and small-preview
photos' renders); the previews hold 35 MiB and the process's peak resident
size is 451 MiB, within the 1.5 GiB budget. Four photos survey 2×2 with
tiles 1116–1256 px long.
