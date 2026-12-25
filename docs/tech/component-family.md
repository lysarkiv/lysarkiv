## The component family (#264)

#264 rolls the style lab's picks out into the desktop app. PR 1 is the
foundations: the font, the type scale, motion, the focus ring, the button
family and the std widgets. PR 2 is sliders B and sections B in the
Develop panel. PR 3 is icons B, Phosphor Regular.

**Tokens.** Everything is a role in `theme.slint`; no other file holds a
colour.

**Accent (#94).** The accent is chosen apart from the theme.
`Appearance.accent` (the `Accent` enum: `theme`, six swatches, `custom`)
and `Appearance.custom-accent` are `in-out`, set from Rust
(`appearance::Accent::show`); `Palette.accent` and `on-accent` select
from the swatches (`accent-*` and `on-accent-*`, a dark tint of each hue
for text and icons on an accent fill), and everything else that reads
the accent (`accent-fill`, `accent-text`, Warm's `selected`, the focus
ring, `value-changed`, switches, splitters, the curve's grabbed point)
follows it. `accent-hover` and `accent-pressed` keep their tuned values
for blue and amber and are mixed from the accent (`mix` with white or
black) for the others. Surfaces, `surround`, `pick`, `reject`, the label
colours, the histogram and the clipping colours do not read the accent;
`star` reads `theme-accent`, the theme's own, so Warm's stars stay amber.
A custom `#rrggbb` must have a relative luminance of at least
`appearance::MIN_CUSTOM_LUMINANCE` (0.31): 4.5:1 or better on the
lightest surface of either theme (`Palette.hover`), and
`on-accent-custom` reads on it at 6:1 or better. Settings refuses a
darker one with a note (`PreferencesState.accent-problem`). Its picker
(#386, `ui/accent-picker.slint`, `preferences/accent_picker.rs`) shows
the colour under it live in every window without saving it, lightening
one below the floor in its own hue (brighter first, then paler) and
saying so (`PreferencesState.pick-note`); Use saves it through
`appearance.accent`, and Cancel, Escape, closing Settings or choosing a
swatch shows the saved accent again. The checks in
`tests/ui_check/accent_checks.rs` hold every swatch to 4.5:1 on all four
surfaces of both themes (7:1 for its on-accent text), check that the
neutral and semantic roles never change, and that a swatch click
restyles the app, Settings included, live, is saved as
`appearance.accent` and comes back at the next launch. The command is
`appearance.accent` (`{"name": …}`); `ui.theme` takes `accent` too, and
`ui.inspect.appearance` reports `accent` and `accent_color`. The
`settings_accent` control-demo step (`--only settings` or
`--only appearance`) makes the screenshots.

- *Type.* `Metrics.font-family` is Inter 4.1 and `font-numeric` its "Inter
  Num" copy with tabular figures, for values that change under a drag
  (slider values, the zoom label, the straighten angle). `app-window.slint`
  imports the six TTFs and sets `default-font-family`, so every `Text`
  is Inter. The scale is `type-sm`, `type-body` and `type-title` (11, 12
  and 14 px, the lab's B) and `type-*-larger` (12, 13 and 15 px, C). Text
  reads `font-sm`, `font-body` and `font-title`, which follow
  `Appearance.larger-text`, and so does `control-value-width` (60 or
  66 px, the wider figures' value column). Row heights do not change, so
  the 13" fit holds in both; the fit tests run each 13" check with Larger
  Text on too. `weight-medium` (500) is the buttons' label weight.
- *Motion.* `Metrics.motion-hover` (100 ms) and `motion-press` (80 ms)
  with `Motion.ease-hover` and `ease-press`, the lab's B. Only overlays
  animate: a button's base fill changes at once, and its hover and press
  washes fade over it. A knob's position is never animated; it follows
  the pointer 1:1, and only its size and colour ease.
  `motion-expand` (175 ms, `Motion.ease-expand`) opens and shuts a
  section, and `motion-caret` (120 ms, `ease-caret`) turns its fold
  marker.
  `Appearance.reduce-motion` follows the system's Reduce Motion
  (`motion::sync_appearance`, read at start, before each section toggle
  and whenever the window becomes active) and makes sections jump. The
  control channel's `ui.settle` waits out a section's motion
  (`motion::sections_moving`), since a closing section's rows are still
  listed until it is shut.
- *Focus.* `FocusRing` (in `button.slint`) is ring B: `focus-width` 2 px
  of `Palette.focus-ring` (the accent), `focus-gap` 1 px clear of the
  control, following its corner radius. Buttons, dropdowns, switches and
  checkboxes show it only after keyboard focus arrives by Tab
  (`FocusScope.focus-on-click: false`, `FocusReason.tab-navigation`); the
  slider knob after Tab or an arrow key, never on a pointer press; text
  fields while they have focus.
- *Sliders.* `slider-knob` (10 px) grows to `slider-knob-hover` (12 px)
  under the pointer and while dragged, and turns `Palette.slider-knob-hover`;
  the plain track (`slider-track-height`, 2 px) lightens to
  `slider-track-hover`. A coloured track is `slider-track-coloured-height`
  (3 px): `slider-temp-cool` to `-warm`, `slider-tint-green` to
  `-magenta`, and the mixer's `mixer-*` hues. `slider-fill` is the neutral
  fill from the default, `slider-tick` the default's mark.
- *Sections.* `section-heading-height` (28 px), `heading-tracking`
  (0.6 px of letter spacing on the capitals), `section-gap` (6 px, whose
  last pixel is the hairline) and `fold-marker-size` (10 px). An open
  heading is `Palette.heading-open` (the text's ink), a collapsed one the
  darker `heading-closed`; the fold marker is `fold-marker`, lighter
  (`fold-marker-hover`) under the pointer, and `heading-hover` is the
  soft band across the heading's row, `heading-band-inset` (4 px) wider
  either side (#378). The Library sidebar's section headings use the same
  colours, marker and band. A group's sub-heading (Vignetting
  Correction, Grain) is `group-heading-height` (19 px), as are the crop
  and mask panels' headings, which never fold. A heading's pill button
  (Mixer, Detail) is `pill-height` (18 px), `pill-padding` either side of
  its label, outlined in `pill-border` and filled `pill-open` while what
  it shows is open.
- *Icons.* `icon-size` (16 px) in panels, toolbars and compact buttons,
  `icon-size-large` (20 px) in regular buttons, `icon-size-small` (12 px)
  for a check, a small remove button and a badge; `chevron-size`,
  `star-size` and `dropdown-check-width` are 12 px. An
  icon has no colour of its own: it is drawn in the ink of what holds it,
  a Palette role.
- *Controls.* `button-compact` (22 px) and `button-regular` (26 px),
  `button-radius` (6 px), `button-press-scale` (0.96), the `switch-*`
  sizes, and the Palette roles `pressed`, `accent-hover`,
  `accent-pressed`, `ghost-hover`, `ghost-pressed`, `border-strong`,
  `switch-off`, `switch-on` and `switch-knob`.

**Components.**

- `Button` (`button.slint`), the lab's family C, replaces `ToolButton`,
  `IconButton`, `CropButton`, `DialogButton`, `FooterButton`, the zoom
  bar's and Smart Collections' own buttons and the std `Button`. `kind`
  is `primary` (accent fill), `secondary` (raised), `ghost` (transparent
  until hovered) or `icon` (a square ghost holding only its `icon`, with
  `text` as its accessible label; Undo and Redo show their keys in a
  hint). Another kind with an `icon` shows it before its label (the mode
  buttons). The icon takes the button's ink, so it is muted at rest,
  `text` under the pointer, `faint` disabled and `on-selected`
  highlighted, in each theme.
  `compact` (the default) is 22 px for toolbars and panels, regular 26 px
  for dialogs and footers. `checked` drives `accessible-checked` and,
  unless `highlighted` says otherwise, the selected fill; it never toggles
  itself, so the owner decides. `key` shows a shortcut after the label
  ("Heal" + "H") and is the accessible description. `focusable` opts in to
  keyboard focus: the former std buttons have it, and the former custom
  ones keep their behaviour without it (dialogs answer Return and Esc).
  `hint` keeps `IconButton`'s hover hint. `segment` is for a bar of
  buttons sharing its width (Colour Grading's ranges): narrower padding,
  and a label that elides instead of pushing the bar past the panel.
- `Switch` and `Checkbox` (`toggles.slint`) replace the std `CheckBox` and
  Black & White's checkable button. Both report the requested state in
  `toggled(bool)` and leave `checked` to the owner. A switch is the accent
  when on; its role is `switch`.
- `Dropdown` (`dropdown.slint`) replaces the std `ComboBox`. Besides its
  item list (the crop panel's) it takes `labels` with a `current-index`,
  and its rows are `<id-prefix>.<index>`. `focusable` adds keyboard focus:
  Space, Return or Down opens it, and focus comes back when it closes.
  The open list is at most `Metrics.dropdown-max-rows` (16) rows tall; a
  longer one scrolls in a non-interactive `Flickable` (wheel only, like
  `PanelScrollView`) with an overlay thumb. It opens on the current choice,
  highlighted and in view (in `items` mode the row whose label is
  `current`), and the highlighted row is kept in view as Up, Down, Page Up,
  Page Down, Home and End move it.
- `DialogKeys` (`button.slint`) is the key scope of a modal dialog
  (Export, Lightroom, Preset Import). Slint's Tab walks every focusable
  item in the window, so the dialog rejects Tab and Backtab and
  `DialogKeys` traps the walk: an `end` sentinel after the dialog's
  children sends focus back to the scope, and Shift-Tab from the scope
  goes to the sentinel. Tab therefore cycles the dialog's controls with
  the dialog itself as the one stop between last and first. Every other
  key is accepted, so window shortcuts never fire under a dialog.
- `NumberField` (`field.slint`) replaces the std `SpinBox` (Export's
  quality): a `Field` with minus and plus icon buttons, `<field-id>.down`
  and `.up`.
- `Icon` (`icon.slint`) is icons B: a `Path` of a Phosphor icon on its
  256-unit box, `size` square (`icon-size` by default), filled in `ink`
  (`Palette.text` by default), with no accessible role of its own; what
  holds it carries the label. `Icons.<name>` is the icon's path, generated
  at build time by `crates/desktop-ui/build/icons.rs` from
  `assets/icons/phosphor` into the `@icons` library. The app's build embeds
  only the names its `.slint` files use: `<name>` is from `regular/`,
  `<name>-fill` from `fill/` (Phosphor Fill, kept for state marks: a
  rating's stars, the pick flag and the reject mark). The crop's
  orientation is drawn by the generator: `frame-landscape` is a 3:2 frame
  in Phosphor Regular's manner (a 16-unit stroke, outer corners rounded by
  16; Phosphor's `rectangle` is nearly square, 1.18:1, so its quarter turn
  hardly differs at 16 px), and `frame-portrait` is it mirrored across its
  diagonal, since the software renderer cannot rotate a `Path`. A test
  holds landscape at 1.4:1 or wider. Nothing generated is
  committed. `HeadingIcons.of(id)` is each Develop heading's icon, the
  lab's map. The icons replaced every drawn glyph and text symbol: the
  carets and chevrons, checks, plus, minus and remove crosses, the crop,
  mask, curve and White Balance tools, the sidebar's places, the offline
  and lock badges, ratings, flags and menu checks (`MenuRow.checkable`).
  Kept: the histogram's clipping triangles and the curve's split handles
  (data marks), the crop's rotate cursor, overlays and guides, text
  labels (Fit, 1:2, 100%, Ruler, Guided) and the native menu bar's checks.
- `DevelopSlider` (`develop-slider.slint`) is slider B, for every
  Develop, crop and mask slider. `ControlRow.track` (from
  `edits::slider_track`) picks the track: `""` plain with the neutral
  fill from the default (centre-out on a bipolar slider), `temp`, `tint`,
  `hue` (every hue, Colour Grading's and a mask's) or `hue-<band>` (a
  mixer band's or a Calibration primary's hue, its neighbours either
  side), drawn as two-stop segments. `SliderValue` shows default photo
  adjustments in quieter, regular-weight text and changed values in
  brighter, semibold text. Both use the theme's text colours, not the
  accent. The focus ring sits on the knob.
- `section.slint` holds sections B: `SectionHeading` (tracked capitals and
  a `FoldMarker` that turns: a small filled triangle, or a thin chevron
  in the style lab), `SectionHeadingRow` (a heading and what sits beside
  it under one hover band; the heading stays the click target),
  `HeadingPill` (a heading's Mixer or Detail), `SectionRule` (the gap and
  its hairline) and
  `SectionBody`, whose height is its content's preferred height times an
  animated openness, clipped only while it moves; its children mount
  while it is open or still closing (`mounted`). The Develop panel lays
  each heading's rows out in one `SectionBody` from `AppWindow.sections`,
  a `SectionSpan` per heading: its heading's fields, copied from its first
  row, and its own model of rows (`main::sync_sections`). A section's rows
  are updated in place, row by row, and a span is set only when its
  heading changes. Slint marks every reader of a model's rows dirty when
  any one row changes, so a heading or a line that indexed the panel's
  shared `controls` would restart every open section's expand, and every
  knob's ease, with each value a drag sets. A repeater over a count read
  from a row would rebuild the slider under the pointer mid-drag. A
  `DevelopSlider`'s eases read `enabled` through a change handler, so a
  row's new value restarts none of them either.
- The style lab's chosen cards draw these components: its slider B is
  `DevelopSlider`, its rhythm B uses `SectionHeading`, `SectionRule`
  and `SectionBody`, and its icons B draw `Icon` through the app's
  `Button` and `SectionHeading` (the lab's build generates `@icons` with
  every icon), so the lab and the app cannot drift.

Phosphor Icons 2.1.1 are by Helena Zhang and Tobias Fried, under the MIT
License (`assets/icons/phosphor/LICENSE`); the Mac bundle carries it as
`Licenses/Phosphor-MIT.txt`, as it carries Inter's OFL.

The std widgets that remain draw no accent: `ScrollView` and `ListView`
scroll with grey bars, and `VerticalBox` is layout only. `StdPalette`'s
dark colour scheme stays for their bars.

Settings › Appearance has Larger Text, `appearance.larger_text`
(`{"enabled": bool}`, toggling without it), saved as
`appearance.text=larger` in the app-wide preferences file, and reported as
`appearance.larger_text` in `ui.inspect`.

**App preferences (#171).** `preferences.rs` owns Settings, a sectioned
`SettingsView` (`ui/preferences.slint`) shown in the main window over the
current view (#423), opened by `app.settings` / Cmd-,. It is not in the
view switcher. `app.settings` takes `{"shown": bool}` and toggles without
it, so Cmd-, again, Esc or Done goes back to the view as it was; changing
view also leaves it. A list down the left side scrolls to each section.
Its controls are `Checkbox`, `Segmented` and `Radio` (`ui/choices.slint`),
each with its explanation under it (`OptionNote`); the Info Overlay's
tokens are in a pop-up from Tokens….
Appearance, Larger Text and At Launch keep their existing command IDs.
They save immediately using `develop_settings::files::write_atomically`
with `Flush::Durable`, to `preferences` in `presets::user_data_dir()`
(macOS: `~/Library/Application Support/Photo Workflow Lab`). The file has
a `preferences=1` header and `appearance=graphite|warm`,
`appearance.accent=theme|blue|amber|lime|aqua|lavender|pink|#rrggbb`,
`appearance.text=normal|larger`, `launch=reopen|import` lines. Only a missing
file triggers migration from the current archive's `.layout`; a malformed
file is left intact and reports a visible warning while using defaults.
Unknown `key=value` lines survive writes. Unknown values of known keys
use that key's default and retain their original line until the user
explicitly changes that field. Versions newer than 1 are read as far as
possible, but all preference writes are refused with a visible warning.
Layout parsing ignores legacy preference lines and no longer writes them.
Tests isolate preferences per temporary workspace; the control demo uses
`PHOTO_WORKFLOW_PREFERENCES` to avoid the user's preferences.

Slint 1.17 had no native application-menu role (1.19 adds `MenuItem`'s
`role`; the app doesn't use it yet). A macOS menu-change observer
adds an app-owned Settings item to its generated app menu after each rebuild,
dispatching `app.settings` with Cmd-,. It hides Slint's fallback submenu,
but never moves or removes muda-owned items (muda still tears them down
when rebuilding). Other backends keep the
Slint application menu. Former Settings photo-edit items are consolidated
into the existing Photo menu; Before / After belongs to View.
`ui.inspect.settings` reports whether Settings shows (`visible`); its
widgets are the main window's, so `ui.widgets`, `ui.click` and
`ui.screenshot` reach it as they do any view. Only the part scrolled into
view is listed: click a `settings.nav.*` item first to go to a section.
The `settings` control-demo step sends the native Cmd-, key equivalent,
including after Crop's menu changes force rebuilds, and checks one open
request per key equivalent.
