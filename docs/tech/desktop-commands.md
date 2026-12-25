## Desktop commands (#32)

Every user action in the desktop app is a command in one registry
(`apps/desktop/src/commands/`): a stable dotted id (`develop.set`,
`cull.flag`, `view.zoom`, `nav.step`, `crop.rotate`, `settings.paste`,
`export.start`, ...), typed JSON parameters, a label and documentation, the
menu it sits in, its keys, and an enabled predicate. `photo-workflow-desktop
--commands` prints the whole list as JSON.

- **One dispatch path.** Native menu items call `Commands.run(id, params)`
  and take `enabled` from `Commands.is-enabled(id)`
  (`ui/commands.slint`). Keyboard shortcuts call `Commands.key(scope, text,
  shift)`, which resolves the key in the static `KEYMAP`: per scope
  (`library`, `compare`, `survey`, `develop`, and `crop` while the crop
  tool is open), in priority order, the first binding whose command is enabled
  runs. Shift is ignored, passed as a boolean parameter (`advance` for
  culling, `extend` for grid navigation), or required (`Shift::Held`:
  Shift+Tab, Shift+Left/Right in Compare; listed before the same key
  without Shift, and shown as `"shift": true` in `--commands`). Menu key equivalents stay in the menu's
  `@keys(...)` (the native menu handles them) and are listed in `KEYMAP`
  under `menu`; a test checks that the two agree and that every menu item
  runs a command. The loopback control channel (#30) runs the same
  commands.
- **Parameters are validated** against the spec before the enabled check:
  unknown names, missing required ones, wrong types, out-of-range numbers
  and unknown choices are errors (`CommandError`). `develop.set`'s
  parameters are generated from the develop-settings control registry, so
  a new control is settable by id (`{"light.exposure": 0.5}`) without
  touching the command; several controls in one call are one undo step.
- **Enabled predicates read Slint properties** (`LibraryState.active`,
  `controls-enabled`, `CullState.can-undo`, ...), so menu bindings stay
  reactive. Registering a command bumps `Commands.revision`, which every
  `is-enabled` reads, so items bound before their command existed update.
- **The photo menu runs the same commands** (#385). A right-click on a
  photo calls `PhotoMenuState.open` (`ui/photo-menu.slint`); Rust
  (`src/photo_menu.rs`) makes that photo the one the commands apply to, as
  a click would (comparing the exact version, so another version of the
  same photo in an open stack is another target), bumps `Commands.revision` so the items' `enabled` is
  fresh, and shows one `ContextMenuArea` at the window's origin (native on
  macOS, Slint's own in the headless checks). When the photo cannot
  become the target (a missing photo, say) no menu opens. The native
  menu's modal loop takes the right button's release, so after it closes
  Rust sends the window a right release (on the next event loop turn) to
  end the photo TouchArea's grab. `photo.copy_path` and
  `photo.copy_name` write the clipboard through Slint's platform
  (`src/clipboard.rs`); the checks' headless platform keeps the text
  itself, so a check never touches the real clipboard.
- **Undo stays where it was.** Commands call the edit controller and the
  Library controller; the photo's develop history and the Library's step
  history are unchanged. `edit.undo`/`edit.redo` pick the Library's stack
  in the grid and the photo's in Develop, as the Edit menu always did.
- **Widgets keep their callbacks.** Sliders, buttons, tiles and dialogs
  still call their own Slint callbacks (the crop panel's buttons and lists
  run their registered `crop.*` commands, #177); where a widget and
  a command do the same thing they share one Rust function, or the command
  invokes the widget's callback.
- **Indices and names are checked.** A command that takes a grid index
  (`library.select`, `nav.open`) fails with "no photo at index N: the grid
  shows M (0..=M-1)" when it is past the grid, and `crop.remove_aspect`
  fails for a ratio that is not saved, instead of doing nothing. Choices
  that change at run time are re-published with `Registry::set_param_kind`:
  `crop.preset` lists the built-in ratios and then the saved ones (#100),
  so `{"preset": "12:5"}` applies a saved ratio by name (#109).
- **The filter bar is a command.** `library.filter` (View ▸ Filter) takes
  `flag` (`pick`/`unflagged`/`reject`), `rating` (0–5, the minimum stars),
  `label` (`red`/`yellow`/`green`/`blue`), `unreviewed` (bool), `keyword`
  and `text` (#191; the search field's text, empty to stop) and `clear`
  (bool, applied first). A flag, rating, label or keyword toggles like its
  chip unless `on` sets it; `{"clear": true, "label": "red"}` is one
  change. The chips, star buttons, Clear chip and the empty grid's Clear
  Filter button all run it, so clicks, menus and the control channel share
  one path (#109). Its menu items are not checkable: Slint toggles a
  checkable item's `checked` itself on activation, which would break a
  binding to the filter state.
- **Checkable menu items and buttons bind `checked` both ways.** Slint
  sets a checkable menu item's or std `Button`'s `checked` itself before
  running `activated` or `clicked`, which ends a one-way binding, so the
  check mark or pressed state would stop following changes made elsewhere
  (#111, #113). Bind it with `<=>` to an `in-out` property that Rust sets
  along with the state (View ▸ Show Filmstrip, `FilmstripState.shown`;
  Photo ▸ Auto Advance, `CullState.auto-advance`; Photo ▸ Before /
  After, `SettingsSync.before-checked`; the White Balance Pick button,
  `WhiteBalanceState.picking`). The headless checks open Slint's fallback
  menu bar and read the check mark after toggling through the menu and
  with the Y and `\` keys, and read the Pick button's accessible checked state
  after clicking it, W, Esc, a pick on the photo and opening the crop
  tool.
- **Default keys work on non-US layouts.** Every default key binding must
  be reachable without Alt (Option) on non-US layouts such as Danish,
  where `\`, `[`, `]`, `{`, `}`, `|`, `@`, `~` and `` ` `` need Alt (or
  are dead keys). None of them may be a command's only key in a scope;
  give it a letter or a key such as `,` or `.` and keep the other as an
  alias. A test (`every_binding_has_a_key_on_non_us_layouts`) checks
  `KEYMAP`. The #106 audit found two: Before / After (`\`, now Y; Shift+Y
  is kept for a later before/after split) and the quarter-turn rotations
  (Cmd-[ and Cmd-], now also `,` and `.` in Develop and the crop tool).
- **Panels are commands too (#106).** `view.side_panel` (Tab, Develop's
  adjustments), `view.header` (the header with the Library's filter bar or
  Compare's buttons), `view.filmstrip` and `view.toggle_panels`
  (Shift+Tab: every panel of the view, then back those it hid) each take
  an optional `{shown}`; each is enabled only where its view has the
  panel (the Library has the header, Compare the header and filmstrip,
  Develop all three). `src/layout.rs` keeps each view's panels and
  applies them on every view change (`LayoutState.sync`), and remembers
  them in `CATALOG_PATH.layout`. Tab and Shift+Tab only toggle panels when
  the grid or the stage itself has focus; from a slider or a field they
  still move keyboard focus. The window's minimum size is 900x560.
- **The Info panel (#191).** `view.info` (I in the grid, Shift-I in the
  Loupe; View ▸ Show Info Panel) shows the
  Library's read-only Info panel to the right of the grid: the current
  photo's Camera & Lens, Exposure, Capture, Fujifilm recipe, IPTC and File
  sections, from `Library::photo_details`. It starts hidden (unlike the
  other panels), is remembered like them, and Shift+Tab hides it and brings
  it back only if it was shown. `ui/info.slint`'s `InfoPanel` is
  self-contained: it reads the global `InfoState` (`photo`, `rows` of
  `InfoRow {heading, label, value}`, `placeholder`), which
  `src/library/info.rs` fills, so another view (the Loupe's right slot,
  #190) can place it without new wiring. `ui.inspect`'s `info` reports the
  same sections plus the details as recorded, also while the panel is
  hidden, and `info.edit {open, photos, fields}` the Edit Metadata fields.
- <a name="zoom-controls"></a>**Zoom controls (#452).** `view.zoom_controls {shown?}`
  is a View menu toggle with no shortcut. Develop and both Compare panes
  share one setting in `CATALOG_PATH.layout` (shown unless `zoom_controls=false`).
  `DevelopViewport` hides the bar and its hover hints without changing
  input routing. Cropping still hides the bar regardless of the setting.
- **The info overlay (#317).** `view.info_overlay {show?}` (I in the Loupe
  and Develop; View ▸ Info Overlay) cycles Off, Info 1 and Info 2: up to
  three lines over the top left of the photo, under the status chip, in
  `ui/info-overlay.slint`'s `InfoOverlay` inside `DevelopViewport`
  (`info-overlay`, off in Compare and Survey and under the crop, spot and
  mask tools). `src/info_overlay.rs` renders each line's template from
  `Facts`, the Info panel's values (`library::info::value`) and the
  culling, which `publish_info` passes on with the Info panel's photo; a
  missing token drops out with the separator before it (and text before a
  line's first token goes with that token), and a line with no value left
  is dropped. It has its own small `{token}` parser rather than export
  naming's (#298), whose tokens, sanitising and "unknown" fallbacks are
  for file names. The mode is the session's; the templates and
  `overlay.show` (`briefly`, a `slint::Timer` of
  `Metrics.info-overlay-duration`, or `always`) are app preferences
  (`info_overlay.template {info, line, template}`,
  `info_overlay.briefly {enabled?}`), edited in Settings ▸ Info Overlay with
  a live preview (`PreferencesState.preview`, and `preview-lines` to draw
  them at the overlay's size). Only changed template lines
  are written, so better defaults reach everyone else. `overlay.size`
  (#344, `info_overlay.size {size}`: `small`, `medium` by default, or
  `large`) sets `InfoOverlayState.size`; `OverlayStyle` in
  `ui/info-overlay.slint` gives each size's type (`font-sm` 11 px, `font-title` 14 px,
  `LibraryMetrics.info-overlay-large-font` 18 px with a larger first line), padding in proportion and widest
  (`LibraryMetrics.info-overlay-*max-width`), and the viewport caps the
  width at the room beside the zoom bar. `ui.inspect`'s
  `info_overlay` reports the mode, lines, both sets, the size and the
  values.
- **The status chip (#314, #344).** The chip over the photo
  (`status-label`, `CompareState.candidate-status`) says only "Decoding
  RAW", "Developing" (`develop::DEVELOPING`), "Read-only" or why the photo
  is unavailable, and is empty, so hidden, once a frame is shown. The edit
  summary is `ui.inspect`'s `edit_summary`, the trace's first-frame line
  and the diagnostics overlay's `edits` line.
- **Editing metadata (#191, phase 2).** The Info panel's Edit Metadata
  disclosure (`info.edit {on?}`, Photo ▸ Edit Metadata) shows ten
  single-line fields bound to `InfoState.fields` (`InfoField {id, label,
  value, placeholder, hint, mixed}`), which `src/library/describe.rs`
  computes for the edit targets: the grid's selection, or the Loupe's photo.
  Typing calls `field-edited` (staged, nothing stored); Return or focus loss
  calls `field-commit`, which stores the staged text for the photos it was
  typed for as one `LibraryStep::Metadata` undo step (complete per-photo
  `DescriptiveEdits` before and after) through
  `Library::set_descriptive_edits`. If the selection changes while a field
  has unsaved text, it is committed to the photos it was typed for first.
  Esc calls `field-cancelled`; Return and Esc call `done`, which focuses the
  grid or stage again. `info.set {field, value}` does the same in one call.
  Text fields wrap their `TextInput` in a `FocusScope` that accepts every
  key without Cmd or Ctrl (Tab and Shift-Tab still move focus), so typing
  never reaches the culling keys; the Edit menu's Undo, Redo and Select All
  are disabled while `TextInputInterface.text-input-focused`, so their key
  equivalents reach the field instead of the Library. The filter bar's
  search field works the same way and calls `LibraryState.search` as you
  type. Sidecar writing waits for #171: `LibraryController` calls an
  optional `SidecarWriter` after every write, which nothing installs yet.
- **Resizable panes (#160).** A splitter lies across the boundary between
  the photo and Develop's side panel (`splitter.side`) and above the
  filmstrip in Develop and Compare (`splitter.filmstrip`): a 6 px hit area
  (`Metrics.splitter-hit-size`) with a resize cursor and a line in
  `Palette.splitter-hover` (hovered) or `splitter-active` (dragged or
  focused). Dragging resizes the pane live; the size is kept on release
  through `view.pane_size {pane: side|filmstrip, size?}` (no `size`: the
  default), which a double-click on the splitter also runs. Focused by
  Tab (never by a click, so the stage keeps its keys), Left/Right or
  Up/Down move a splitter by 10 px; its accessible role is `slider`
  (Slint has no splitter role) with label, value and bounds, and
  increment/decrement/default actions. No global key is bound. Today's
  sizes, 280 px and 80 px, are the defaults and the minimums, so the 13"
  fit and the 900x560 minimum window hold. The side panel grows to 40 % of
  the window's width or 560 px, whichever is less; the filmstrip to 35 %
  of its height, and no taller than shows its thumbnails at their stored
  512 px (`library_index::THUMBNAIL_LONG_EDGE`): 280 px at 2x, 536 px at
  1x. So no thumbnail is ever drawn larger than it was stored, and no
  larger decode is needed. The window clamps what shows
  (`AppWindow.side-panel-max`, `filmstrip-max`) and keeps the size asked
  for, so a larger window brings it back. Sizes are kept per view in
  `CATALOG_PATH.layout` (`develop.side_width=`, `develop.filmstrip_height=`,
  `compare.filmstrip_height=`; only non-default sizes), and kept while a
  pane is hidden, so Tab and Shift+Tab show it at its size again. In the
  Develop panel the label and value columns keep their widths and only
  the slider tracks grow, so each pixel of a drag moves a slider less
  (at 448 px every track is 168 px longer). The filmstrip's thumbnails
  are its height less 24 px of label and margin; their spacing follows
  (`library::filmstrip::StripLayout::thumb`), keeping the thumbnail at the
  left edge in place. The photo refits every frame of a drag through the
  same path as a window resize (`requested-texture-*` in
  `before_rendering`): at Fit the pyramid's fit plane serves any smaller
  viewport, so only the final pass re-runs (checked by
  `dragging_a_splitter_refits_the_photo_without_developing_it_again` and
  the control demo); nothing is throttled.
- **The Develop panel (#106)** is 280 px wide by default (#160 resizes it), one line per control (label,
  slider, value) under collapsible headings, the registry's panel groups:
  `white_balance`, `light`, `color`, `black_white`, `lut`, `sharpening`,
  `transform` and `lens`
  (`edits::panel_headings`: a section's id, or its group's name). A click
  on a heading runs `develop.section {section, expanded?}` (`section` may
  be `all`; without `expanded` it toggles, and `all` expands only when
  every heading is collapsed). The switch (`develop.switch.<section>`) instead runs
  `develop.toggle_section {section}`: one undoable edit for the photo.
  It does not collapse, hide or reorder the section.
  Collapsed headings are remembered with the
  panels (`develop.collapsed=` in `CATALOG_PATH.layout`) and listed by
  `ui.inspect` under `layout.collapsed`; the Presets section (#188) is a
  heading too (`presets`, under the histogram), and its closed preset
  groups are kept as `presets.collapsed=`. Undo and Redo sit in the panel's
  title bar, so they never scroll away, beside a small "Process N" label
  (`develop.process`; "Process 2 of 6" on an older process). A section
  whose controls the photo's process does not run shows "Needs process N"
  below its heading. The first offers Update (`develop.update_process`, #140).
  The Light heading
  notes a Fujifilm photo's as-shot dynamic range on its right
  (`develop.light.dynamic_range`, #174). At 1440x891 every control fits
  above the filmstrip with all headings expanded (checked by
  `tab_and_shift_tab_hide_panels_per_view_and_are_remembered`); shorter
  windows scroll the panel.
- **Adding an action:** register a command in the group it belongs to
  (`commands/develop.rs`, `library.rs` or `output.rs`), add any keys to
  `KEYMAP`, and give its menu item `Commands.run`/`Commands.is-enabled`. Do
  not wire menu items or keys to other callbacks.
