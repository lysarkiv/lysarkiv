## Control channel (#30)

Scripts and agents drive the real desktop app, and see what it shows,
through an opt-in loopback channel (`apps/desktop/src/control/`). OS-level
screen capture and synthetic input are not used, and agent sessions on
macOS are not allowed them anyway.

- **Opt-in, loopback, token.** `--control DIR` or
  `LYSARKIV_CONTROL=DIR` starts it; nothing else does, and an app
  launched from its bundle refuses the flag and ignores the variable. It
  listens on an OS-chosen port on `127.0.0.1` only and writes
  `{port, token, pid, dir}` to `DIR/control.json` (mode 0600). Every
  request carries the 128-bit token. Screenshots are only written inside
  `DIR`, under plain file names. Each worktree or agent uses its own `DIR`
  (and `--catalog`), so parallel runs never share a port, a token or a
  archive. `control.json` is removed when the app quits.
- **Protocol.** One JSON object per line each way:
  `{"id", "token", "method", "params"}` in, `{"id", "ok", "result"}` or
  `{"id", "ok": false, "error"}` out, in order per connection (at most
  four connections, 1 MiB per line). Requests run on the UI thread through
  `slint::invoke_from_event_loop`; methods that wait (settling, gestures)
  are advanced by a 16 ms timer, so the UI thread is never held for longer
  than one offscreen frame. Each request has a `timeout_ms` (default 30 s,
  at most 300 s), and its connection answers within that plus 5 s even if
  the UI thread is stuck.
- **Widget ids** come from the accessibility tree (the same properties a
  screen reader sees, read through `i-slint-core`), so they need no Slint
  debug information and work in release builds. An element's id is its
  `accessible-id` when it has one, otherwise `role:label` (`button:Fit`,
  `button:1:2`), with `#2`, `#3`, ... for repeats in tree order.
- **Every interactive element has an accessible role and label** (#104):
  a control role (`button`, `checkbox`, `combobox`, `listitem`, `slider`,
  `spinbox`, `textinput`, ...) and a label that names it without its key
  hint ("Done", not "Done  Enter"; keys go in `accessible-description`),
  plus `accessible-action-default` (and increment/decrement for sliders)
  doing what a click does. Toggles set `accessible-checkable` and
  `accessible-checked`; decorative images inside a labelled element set
  `accessible-role: none`. Give an element an `accessible-id` where agents
  need a stable handle, in this scheme (`<n>` counts from 0 in display
  order, `<setting id>` is the develop-settings registry's id):

  | Where | Ids |
  | --- | --- |
  | Header | `mode.library`, `mode.develop`; while comparing `compare.swap`, `compare.link` (checkable), `compare.pick`, `compare.develop`, `compare.done` |
  | Library | `grid` (the list), `grid.<n>` (a photo: label the file name, description its culling, e.g. "Picked, 3 stars, Red label"), `library.import` (the empty state's Import…), `library.clear_filter` |
  | Import sheet | `import`, `import.title`, `import.source.<n>` (FROM's places), `import.choose`, `import.subfolders`, `import.summary`, `import.check_all`, `import.uncheck_all`, `import.grid`, `import.tile.<n>` (a candidate: checkbox role), `import.error`, `import.mode.add`, `import.mode.copy`, `import.mode.note`, `import.cancel`, `import.start`; the bar: `import.status`, `import.status.label`, `import.status.cancel`, `import.status.dismiss` |
  | Filter bar | `filter.pick`, `filter.unflagged`, `filter.reject`, `filter.rating.<1-5>` (minimum stars), `filter.label.<red\|yellow\|green\|blue>`, `filter.unreviewed`, `filter.clear` |
  | Compare | `compare.select` (the left pane), `compare.candidate` (the right), the zoom bars as in Develop |
  | Develop | `develop.viewport`, `slider.<setting id>` (e.g. `slider.light.exposure`), `reset.<setting id>` (the label: double-click resets), `develop.section.<heading>` (e.g. `develop.section.light`: a button whose `expanded` says whether its controls show), `develop.white_balance.mode`, `develop.white_balance.pick`, `develop.undo`, `develop.redo`, `diagnostics.toggle`; the zoom bar is `develop.zoom_bar` (`compare.zoom_bar` on Compare's candidate side) with `button:Fit`, `button:1:2`, `button:100%` |
  | Filmstrip | `filmstrip` (the list), `filmstrip.<n>` (as `grid.<n>`) |
  | Splitters | `splitter.side` (Develop panel width), `splitter.filmstrip` (filmstrip height; also in Compare) |
  | Crop tool | `crop.aspect.<label>` (lower case: `crop.aspect.original`, `crop.aspect.1:1`, `crop.aspect.free`, saved `crop.aspect.12:5`), `crop.aspect.<label>.remove`, `crop.orientation`, `crop.ratio`, `crop.save`, `slider.crop.straighten`, `crop.reset`, `crop.ruler` (the Ruler button), `crop.ruler.canvas` (the ruler's drawing surface, while on), `crop.guided` (the Guided button), `crop.guided.canvas` (the guides' drawing surface, while on; its value counts the guides), `crop.guided.status` (the solved values or what is wrong), `crop.rotate.left`, `crop.rotate.right`, `crop.flip`, `crop.cancel`, `crop.done` |
  | Spot tool | `spot.canvas` (the drawing surface: an image whose value counts the spots), `spot.mode.heal`, `spot.mode.clone` (checkable), `slider.spot.size`, `slider.spot.feather`, `slider.spot.opacity`, `spot.visualise` (checkable), `slider.spot.threshold`, `spot.delete`, `spot.reset`, `spot.cancel`, `spot.done` |
  | Export | `export.choose_folder`, `export.size`, `export.long_edge`, `export.quality`, `export.template`, `export.profile`, `export.profile_name`, `export.profile.save`, `export.profile.update`, `export.profile.rename`, `export.profile.delete`, `export.profile.confirm`, `export.profile.cancel`, `export.profile.summary`, `export.policy`, `export.sharpen`, `export.sharpen_level` (choices `export.sharpen.<n>`, `export.sharpen_level.<n>`), for Custom `slider.export.sharpen_amount`, `slider.export.sharpen_radius`, `slider.export.sharpen_threshold`, `export.close`, `export.start`; the status strip's `export.cancel` or `export.dismiss` |
  | Lightroom / Camera Raw import (#368) | `migrate.dialog`, `migrate.rows`, `migrate.kind.<id>` (a kind's checkbox: `profiles`, `presets`, `curves`, …; disabled for kinds that are skipped), `migrate.problem`, `migrate.choose` (Choose Folder…), `migrate.cancel`, `migrate.import` |
  | LUTs panel (#368) | `develop.section.luts`, `lut.filter`, `lut.actions` (the panel's ⋯), `lut.group.<n>`, `lut.row.<n>` (`n` its index in `ui.inspect`'s `luts_panel.rows`), `lut.menu.<n>`, `lut.rename`, `lut.empty`, `lut.dialog.*` |
  | Film panel (#481, #510) | `develop.section.film`, `develop.switch.film`, `develop.film.summary`, `develop.film.filter`, `develop.film.list`, `develop.film.resize`, `develop.film.group.<index>`, `develop.film.row.<index>`, `develop.film.menu.<index>`, `develop.film.favourite.<index>`, `develop.film.paper`, `develop.film.table`, `develop.film.status`, `settings.film.install`, `settings.film.install-folder`, `settings.film.add`, `settings.develop.film-sort.pack`, `settings.develop.film-sort.name`, `settings.develop.film-sort.type`, `settings.develop.film-distinct`, `settings.develop.film-exposure.meter`, `settings.develop.film-exposure.match`, `settings.develop.film-exposure.off` |
  | Lightroom presets import | `preset_import.dialog`, `preset_import.report` (the review's scroll view), `preset_import.row.<n>` (a group, preset or field row, `n` its index in `ui.inspect`'s `presets.import.rows`), `preset_import.group`, `preset_import.problem`, `preset_import.close`, `preset_import.import` |
  | Lightroom import | `lightroom.dialog`, `lightroom.busy` (while reading), `lightroom.report` (the dry run's scroll view), `lightroom.root.<n>.choose`, `lightroom.root.<n>.reset` (per root folder, `n` its index in `ui.inspect`'s `lightroom.roots`), `lightroom.policy`, `lightroom.close`, `lightroom.import` |
  | Lightroom reference | `reference.pane` (the left half of Develop's stage while O shows it: an image labelled with its chip, or with why there is none) |
  | Settings dialog | `settings.group.<section id>`, `settings.all`, `settings.none`, `settings.cancel`, `settings.confirm` |

  `ui.widgets` reports what breaks this rule under `unlabelled`: an
  element with a control role or an `accessible-id` but no label, and an
  enabled `TouchArea` with a handler whose nearest element with a role is
  not a control or an image (or that has none). A `TouchArea` without
  handlers (a dialog's backdrop) only blocks the pointer and is left out,
  as are Slint's own scroll bars and the fallback menu bar it draws when
  there is no native one (its items run registered commands). The
  headless check `every_interactive_element_has_a_role_and_a_label`
  (`apps/desktop/tests/ui_check/mod.rs`) fails on any of these in the Library
  (empty state, grid, filter bar), Develop with the filmstrip, the crop
  tool, compare and the export and settings dialogs, and
  `cargo xtask control-demo` checks the Library, Develop, crop, export and
  Compare screens of the real app.
- **Settle** means: the Library scan and thumbnail queue are idle; no
  export is running; in
  Develop, the newest frame identity of the open photo is presented, is
  not a draft, and nothing is pending or due to compose; and this held for
  100 ms, through one more rendered frame. A render failure ends the wait
  with an error, and a timeout reports what it is still waiting for. The
  compare candidate's settle is not tracked yet.
- **Screenshots are rendered in-process** with `slint::Window::take_snapshot`:
  femtovg-wgpu draws the whole window into an offscreen texture (the develop
  viewport included, whose texture is the renderer's own output) and reads
  it back. They are PNGs at the window's physical size.

**Agent sessions and hidden windows.** Launched from an agent session the
window exists and `isVisible` is true, but macOS reports it occluded, not on
the active Space, and the app inactive. AppKit then never asks it to draw,
so Slint's rendering notifier never fires, and the develop renderer (created
in `RenderingSetup`) never starts: the photo shows only its stand-in and is
never developed. The channel handles this. If no frame has been drawn 500 ms
after start, or whenever a settle finds the renderer not started, it renders
one offscreen frame. That runs `RenderingSetup` and `BeforeRendering` against
the real wgpu device. After that the develop pipeline runs on its own timer,
and settles and screenshots render further frames offscreen. While the
channel is open the app also opts out of App Nap
(`NSProcessInfo.beginActivity`, user-initiated and latency-critical, with
idle system sleep allowed). Without this, a hidden app's timers and UI thread
were throttled until requests timed out. `ui.inspect` reports `window.visible`,
`on_active_space`, `app_active`, and how many frames were drawn by the window
or offscreen. A debug build with the window hidden opens a GFX 50R fixture and
settles in about 5 s, and an exposure change settles in about 0.3 s. Each
offscreen frame at 2240x1520 takes about 150 ms.

**Film commands (#481).** Use `film.pack.install {path}` for a ZIP or
folder, `film.file.add {path}` for a profile or paired table, and
`film.pack.remove {id}` to remove installed data without changing edits.
`ui.inspect.film` lists `packs`, `stocks`, `papers` and `tables`. Pass the
listed `sha256` to `develop.film.stock`, `develop.film.paper` or
`develop.film.table`; `develop.film.paper {sha256:"scan"}` scans without
paper. `develop.film.set` takes named controls (for example
`{exposure_ev:0.5, grain_amount:85}`) as one undo step; with `live:true` it
shows them on the photo without a step, as a slider drag does, until the
next call without it. `develop.film.enable {enabled:false}`
turns off the look without removing it. `film.look`, `film.status` and
`film.message` show the result.

`film.browser` reports the visible rows in order, the filter, sort order,
saved list height, highlighted row and whether a preview is active.
Use `develop.film.sort {order:"pack"}` (or `"name"`, or `"type"`) to
change the app-wide sort order. `"type"` groups the films as Colour
negative, Colour slide, Black and white negative, Black and white slide
and Cine, by name. `develop.film.distinct {enabled}` (on by default)
lists a film that more than one pack has (the same data) from one pack
only, in every sort order; `film.browser` reports it as `distinct`.
`develop.film.exposure {choice}` sets how choosing a film sets its
exposure: `"meter"` (the default: slides as a light meter at the film's
speed, everything else matched), `"match"` or `"off"`; `ui.inspect`
reports it as `settings.film_exposure`.
`develop.film.group {group, expanded}` collapses or expands a group (a
row's `group`, for example `type:cine`); collapsed groups are kept with
the panels. Hover a row to preview on the main photo without
recording an edit. Move off the list or use `develop.film.preview_cancel`
to restore the current look. There is no separate stock preview render.

With `LYSARKIV_FILM_PACK` set to the starter pack ZIP, the demo's
`film-panel` step installs a copy in the demo store, chooses Portra 400,
changes exposure, removes the pack and captures the missing-data summary.
The `film-browser` step checks hover and restoration, adds a favourite,
and captures the Film and Presets lists in both themes.
Set `FILM_MODEL_REQUIRE_DATA=1` to fail instead of skipping if no ZIP is set.

`cargo xtask control-demo [--folder PATH] [--keep-open] [--debug]` walks
through v0.1 as a person would. It launches the app built with the `demo`
profile (optimised, with debug assertions and overflow checks, #312; the
debug build with `--debug`) on links to the five
validated fixtures of `fixtures/raw` (or `PATH`, which is only read) with a fresh archive and channel directory under
`target/control-demo`, sizes the window to 1440x900 (a 13" MacBook), then:
1. waits for the Library and saves `01-library.png`; shows the Info panel
   (`01-info.png`), then opens Edit Metadata (`info.edit`), gives the first
   photo a title, keywords and a city with `info.set` and saves
   `01-info-edit.png`, and finds it with `library.filter`'s `text` (title
   and file name) and `keyword` (#191); generates a synthetic `.lrcat`
   (`lightroom_import::synthetic`), opens it with `lightroom.open {path}`
   (no picker), checks the dry run in `ui.inspect`'s `lightroom` and that
   every `lightroom.*` widget fits the window (`01-lightroom.png`), points
   the missing root at its new folder with `lightroom.remap {index, path}`
   (`01-lightroom-remapped.png`), and cancels: no photo is added and the
   `.lrcat`'s bytes are unchanged (#185);
2. rejects the second photo, picks and rates the first, and saves
   `02-culled.png`; then filters to picks with `library.filter`, adds
   rejects by clicking the `filter.reject` chip, checks that selecting
   past the filtered grid is an error, and clears the filter; then the
   Library sidebar's collections (#228) and keywords (#228 step 2):
   assigns a `>` path and a pasted `|` path with
   `library.keyword.assign`, checks the tree's counts and checkboxes in
   `ui.inspect`, shows Denmark as the source (Copenhagen's and Aarhus's
   photos), renames a keyword, leaves Denmark out of exports, gives
   Copenhagen the synonym København and exports Copenhagen's photo with
   `export.start {keywords: leaves}` and `{keywords: hierarchy}`, reading
   the keywords and paths back from the JPEGs (#228 step 3), and undoes
   every step (`02-keywords-add.png`, `02-keywords-denmark.png`);
3. opens the first photo in Develop, sets exposure and contrast, clicks the
   zoom bar's "1:2" and "Fit" buttons by widget id, glides Fit ↔ 100 % with
   `view.toggle_zoom` and checks that a round trip runs only the final pass
   and every composition fits in a frame (#71), and saves
   `03-develop.png`; hides the side panel (`view.side_panel`) and every
   panel (`view.toggle_panels`, `03-panels-hidden.png`) and shows them
   again (#106); collapses the Sharpening heading by clicking
   `develop.section.sharpening` and Transform with `develop.section`
   (`03-sections-collapsed.png`), then expands them all; drags the
   splitters to widen the Develop panel by 160 px and heighten the
   filmstrip by 120 px (`03-panes-default.png`, `03-panes-resized.png`,
   #160), checking that only the sliders' tracks grow, the thumbnails grow
   with the strip, no develop stage re-runs and `ui.layout` stops at the
   thumbnails' 512 px, then double-clicks both splitters to reset them
   (`03-panes-reset.png`); in the crop
   tool, checks that the view fits the photo about as large as Develop's
   Fit (`03-crop-0deg.png`) and, straightened 20°, the turned photo
   (`03-crop-20deg.png`, #142); draws a line 4° off with the straighten
   ruler and saves `03-ruler.png` (#120); at 100 % holds a ruler line
   mid-drag (`03-crop-zoomed-ruler.png`) and checks it levels the photo on
   release (#142); draws two guides along the Ferry Building
   tower's edges in guided mode, checks the solved Vertical and that the
   guides are plumb, and saves `03-guided.png` (#129), then cancels; resets
   the photo, sets Vertical −60 and Distortion +40, and checks the fitted
   crop and exports (at a 1024 px long edge, so a debug build keeps up on
   a busy machine; render-core's export tests check the warped original
   size, #148), then returns both to 0 and checks the framing and
   export are restored (`03-perspective-before.png`, `03-perspective.png`, `03-perspective-restored.png`, #121);
   clicks the Black & White button, chooses the Red filter and sets a
   Blue mix, checking that only the final pass re-runs and the exports are
   grey, then turns it off and checks the export equals the colour one
   (`03-bw-neutral.png`, `03-bw-red.png`, `03-bw-custom.png`,
   `03-bw-off.png`, #130);
   imports a generated 17-point channel-swap `.cube` with
   `develop.lut.import` (into the app's LUTs store), checks `ui.inspect`
   (`lut`, `luts`), the undo
   label and that only the final pass re-runs, and compares the export
   with the analytic swap of the plain export; then sets strength 0 (the
   export equals the plain one byte for byte), strength 50 and the F-Log2
   input, and undoes back to no LUT, whose export equals the plain one
   (`03-lut-before.png`, `03-lut-swap.png`, `03-lut-half.png`,
   `03-lut-flog2.png`, #81);
4. opens File > Export…, sets the destination with `export.choose_folder
   {path}` (no picker), and saves `04-export-dialog.png`;
5. starts the export, waits for it (a settle waits for a running export),
   saves `05-exported.png`, and checks the JPEG it wrote, including the
   title, keyword and city from step 1 in its XMP and IPTC (#191); then,
   with the first two grid photos selected, saves a "Web & sharing" export
   profile from the dialog (`export.profile.save` with `size` 2000, the
   template `{YYYY}/{MM}/{date}-{original}` and `sharpen` `screen` at
   `sharpen_level` `standard`; `04-export-profile.png`), checks the
   example name, the profile summary and `Export Profiles.json` in the
   presets root, chooses Custom sharpening from its menu
   (`04-export-sharpening-custom.png`: the three sliders, at Standard's
   values) and back to Standard (#300), closes the dialog and runs `export.with_profile`, which writes
   `Web/YYYY/MM/YYYYMMDD-<original>.jpg` at a 2000 px long edge with no
   dialog; with `Web` removed, Export with opens the dialog with the
   profile chosen and the missing-folder note
   (`04-export-with-missing-folder.png`), and its Export creates it (#298).
   The dialog then remembers the profile, its template and its
   sharpening, so every later export through the dialog passes
   `template: "{original}"` and `sharpen: "off"` unless it names them, and
   none inherits the profile's subfolders or output sharpening (#300).
   `--only export-profiles` runs this part and the NEF step after it;
6. with two or more photos, checks that View ▸ Zoom Controls hides the
   bar in Develop and both Compare panes (`zoom-controls-*.png`,
   `--only zoom-controls` to run just this step, #452). It then returns
   to the grid and compares the first
   photo with the next (`library.compare`, the Library's Compare view,
   #106): picks the candidate (`compare.switch {"side": "right"}`,
   `compare.pick`) and swaps (`compare.swap`) with linked panes, then picks
   after an unlinked swap and relinking, each time waiting for both sides
   to show, and saves `06-compare.png` (#103); then opens the active side
   in Develop (`compare.develop`), compares again from there, and clicks
   the header's Done (`compare.done`), which ends in the grid with the pair
   selected;
7. leaves Develop's panes at 400 px and 160 px with `ui.layout`, quits,
   launches the app again on the same archive and checks that Develop
   shows them (`09-panes-relaunched.png`) and Compare its own filmstrip
   height (#160).
8. in a fourth launch, on a folder of its own (the X-Pro2's RAF as
   `ferry.raf`, the K10D's PEF as `forest.pef`) beside a synthetic
   Lightroom catalog (`lightroom_import::synthetic::links_only`) whose
   `Previews.lrdata` (`synthetic::write_previews`) has ferry's camera JPEG
   as its preview (one file per level) and nothing for forest: checks the dry run's
   `Lightroom previews` count and note (`12-lightroom-previews.png`),
   imports with ferry's develop settings (#319, `12-lightroom-develop.png`,
   `12-lightroom-develop-info.png`: the AI mask not carried, the ΔE
   measured, which reads ferry's preview into the cache once), checks
   Info's Lightroom section, shows the reference with `view.reference`
   (`12-reference.png`: from the cache, not read again, both panes inside
   the window, Lightroom's on the left), steps to forest
   (`12-reference-missing.png`, `not_rendered`) and back (from the cache),
   turns it off, and checks the `.lrcat` and every file of its previews
   are byte-identical (#185).
9. after the Nikon NEF step, opens a folder of links to the Canon EOS 10D
   CRW and an iPhone ProRAW DNG (Opens tier), the Canon EOS 5D Mark II CR2 and the K10D PEF
   (Validated): the CRW is indexed, Info's Capture gives the capture time
   read from its CIFF heap (`2008-12-06 14:33:42`), Camera & Lens says
   **Support: Camera not validated** (`03-tiers-opens-info.png`) and the
   CR2 (`03-tiers-validated-cr2-info.png`) and K10D have no such row, and
   the CRW and CR2 develop with their controls enabled and no banner
   (`03-tiers-opens-develop.png`, `03-tiers-validated-cr2-develop.png`);
   an iPhone 16 Pro Max ProRAW DNG (LinearRaw, #279) is at the Opens tier
   too and develops with its own BaselineExposure, −1.26 EV
   (`03-tiers-proraw-info.png`, `03-tiers-proraw-develop.png`), and,
   having no embedded preview, its grid tile shows its developed look
   rather than *No preview* (`03-tiers-proraw-grid.png`, #291); a
   synthetic floating-point DNG, as an HDR merge saves one, opens at
   the Opens tier too and develops (`03-tiers-hdr-develop.png`), its values past white unclipped at −2 EV
   (`03-tiers-hdr-develop-minus-2ev.png`, #285);
   then it reopens the demo folder (#275). `--only tiers` runs this step
   alone.

Each step checks `ui.inspect`: the Library's status, culling of the
active photo, the filter and shown count, mode, the
compared photos, render status, the GPU renderer, control values, timings,
frame counts, export state, and the image itself. With `--keep-open` the app stays up, and `cargo
xtask control target/control-demo METHOD [PARAMS-JSON]` sends it single
requests. A debug run takes about four minutes, most of it the exports
(the original-size GFX export in the perspective step alone takes about
80 s).

### Methods

See [Inspecting app state](control-inspect.md) for field details.

<!-- BEGIN GENERATED TABLE -->
| Method | Description |
|---|---|
| `control.methods` | This list. |
| `commands.list` | Every command (#32): id, label, menu, keys, params, enabled. |
| `commands.execute` | {id, params?}: runs a command as its menu item or key would. |
| `library.versions.list` | {photo?}: lists a photo's versions and the open and compared IDs. |
| `library.versions.new` | {id?, name?}: copies a version and opens the new current version. |
| `library.versions.open` | {id?}: opens a version, or shows the picker. |
| `library.versions.rename` | {id?, name?}: renames a version, or shows the name field. |
| `library.versions.current` | {id?}: makes a version current. |
| `library.versions.delete` | {id?}: deletes a version, not its photo. |
| `library.versions.compare` | {id?, right?}: compares two versions, or shows the picker. |
| `ui.widgets` | {role?, contains?}: widgets with a semantic id, role, label, value and rect (logical px); `unlabelled` lists main-window interactive elements without a role or label. |
| `ui.click` | {id, button?, x?, y?, count?}: presses and releases at a widget, count times (2 double-clicks); x, y are fractions of its rect (default 0.5). |
| `ui.hover` | {id, x?, y?}: moves the pointer over a widget. |
| `ui.drag` | {id, dx, dy, button?, x?, y?, release?, hold_ms?}: drags from a widget by dx, dy logical px, after holding still for hold_ms; with release false the button stays down, for a screenshot mid-drag, until ui.release. |
| `ui.release` | {id, dx?, dy?, button?, x?, y?}: lets go of the button at a widget point, offset by dx, dy logical px, ending a held ui.drag. |
| `ui.modifier` | {key: "shift", pressed}: presses or releases Shift for subsequent gestures. |
| `ui.scroll` | {id, dx, dy, x?, y?}: scrolls over a widget by dx, dy logical px in a few steps, as a two-finger trackpad drag does. |
| `ui.inspect` | Mode, photo, controls, Film look and installed data, archive and culling, the survey (photos, active photo, tile rects), export, render status and timings, queues, caches, frames, GPU, process memory, open files and window state. |
| `ui.settle` | {timeout_ms?}: waits until scanning and thumbnails are idle, no export runs, the Develop panel's sections have finished opening or closing and the open photo's newest frame is settled, then renders a frame; returns settle_ms and ui.inspect. |
| `ui.screenshot` | {name?, settle?, timeout_ms?}: settles (unless settle is false), renders the window in-process and saves DIR/name.png. |
| `ui.settings_shortcut` | Sends Cmd-, through the macOS native menu; returns whether its key equivalent was handled. |
| `ui.about_menu` | Selects About Lysarkiv from the macOS native application menu. |
| `ui.about_screenshot` | {name}: captures the open About window in-process and saves DIR/name.png. |
| `ui.theme` | {name?, accent?}: shows the app in a colour theme, graphite or warm, and an accent (theme, a swatch or #rrggbb), as Settings › Appearance does (the commands `appearance.theme` and `appearance.accent`); returns the active theme, accent and surround. |
| `ui.layout` | {pane?, size?}: sets the view's side panel width or filmstrip height in logical px, as dragging its splitter does (the command `view.pane_size`; without size, its default); returns ui.inspect's layout, whose panes have each size and its bounds (#160). |
| `window.resize` | {width, height}: asks for this window size in logical px; the window system applies it (and may shrink it) shortly after, as `ui.inspect`'s `window` shows. |
| `app.quit` | Quits the app. |
<!-- END GENERATED TABLE -->
