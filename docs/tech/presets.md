### Presets (#188)

A **preset** is a named, partial set of develop settings, applied in one
step and then edited like any other settings
(`develop_settings::presets`, design in
[docs/design/presets.md](../design/presets.md)). Step 1 is the model, the
per-user storage and the `develop.preset.*` commands; step 2 is the
Develop panel's Presets section, the Save dialog and **Photo ▸ Apply
Preset** (`apps/desktop/src/presets/panel.rs`, `ui/presets.slint`).

**What a preset holds.** Its values come in two kinds, and neither is a
list of fields in the presets module:

- **controls**, by registry id (`light.contrast`, `lut.strength`, ...),
  in `CONTROLS` order. A preset is partial at the control level: applying
  it sets exactly the ids it lists and keeps every other value.
- **parts**, by `Section` id: the structured values a section owns beside
  its controls (`Section::has_structured_values`, an exhaustive match):
  white balance's mode, temperature and tint, black & white's switch, the
  film look (#478, kept by its hashes and names, and applied even while
  its data is not installed), the LUT (id, name, input), the vignette's style, the crop, the profile
  corrections switch, spots and masks. They are stored in the settings
  document's own shape (`adjustments.white_balance`, `adjustments.masks`,
  ...) and applied with `Section::copy`, the code paste uses.

**New settings are picked up without touching presets.** A control added
to `CONTROLS` is captured and applied by id. A structured value added to a
section is carried once `Section::copy` copies it, which the transfer
tests already require; a new section must also say whether it has
structured values (an exhaustive match, so the build fails until it
does). Two tests guard this: `a_preset_of_every_group_reproduces_every_value`
captures a preset of every group from the transfer tests' fully edited
settings (every control off its default, every structured value set) and
checks that applying it to defaults reproduces them exactly, and
`structured_values_match_what_section_copy_copies` checks each part
against `Section::copy`.

**Groups.** Save offers the registry's sections, with Light split into
Exposure (`light.exposure`) and Tone (the rest of Light): Exposure is
per-photo, Tone is the look. Saved by default: Tone, Colour, Black &
White, Film, LUT, Detail and Effects; not: White Balance, Exposure, Lens,
Crop & Rotate (geometry), Spot Removal and Masks. A new section follows
`Section::copied_by_default`. A preset's groups are read back from what
it holds (`Preset::groups`).

**File format.** One pretty-printed JSON file per preset, written
atomically (a hidden `.<name>.partial` beside it, then a rename):

```json
{
  "format": "photo-workflow-lab-preset",
  "version": 1,
  "name": "Punch",
  "settings_schema": 17,
  "controls": { "light.contrast": 40.0, "color.vibrance": 20.0 },
  "parts": ["lut"],
  "adjustments": { "lut": { "id": "…64 hex…", "name": "Rotate" } },
  "recipe": { … }
}
```

`adjustments` is sparse: only the parts' structured values, in the
settings schema named by `settings_schema`. White balance's temperature
and tint are never controls in the file; the White Balance part carries
the mode with them, so As Shot and Auto resolve per photo. `recipe` (a
camera recipe's settings, step 3) is kept as written.

| Format version | Change |
|---|---|
| 1 | The first format (#188): `name`, `settings_schema`, `controls` by registry id, `parts` by section id with their values in `adjustments`, optional `recipe` |
| 2 | `tone_curve_parts` (#175): the curve channel ids (`rgb`, `red`, `green`, `blue`, and `parametric` for the four region sliders' splits) of a preset holding only some of the Tone Curve's values; applying sets those and keeps the photo's other curves. Written only when present, so other presets stay at version 1 and an older build still reads them; an older build refuses a version 2 file rather than reset curves it does not hold |

**Reading.** A wrong or missing `format` is "not a preset"; a newer format
version or a newer `settings_schema` is refused (listed with why, never
rewritten). Unknown control ids and parts are skipped with a warning,
values are clamped. Values saved at an older settings schema migrate with
the photo migrations: the controls and parts are built into a document of
that schema and run through `DevelopSettings::decode`. A control the
migration moves back to its default is dropped as stray, and a part the
migration resets is dropped, each with a warning; a section the migration
gives a structured value (14 → 15's `vignette_style: paint`) becomes a
part, so an old vignette keeps its look.

**Applying.** `Preset::apply_to` copies each part with `Section::copy`
(keeping the target's own controls of that section) and then sets each
control, clamped. A White Balance temperature or tint without its part
sets the mode to Custom, and a black & white mix slider without its part
turns Black & White on. The photo keeps its process version and guides
(`EditDocument::apply_adjustments`), as with paste. In Develop it is one
history step, "Apply Preset ‘Name’".

**Amount** (0–100 %, `presets::blend`) interpolates between the photo
before and the preset applied: 0 is the before settings exactly, 100 the
preset exactly. Controls interpolate linearly; White Balance interpolates
in mireds, with As Shot and Auto resolved through the photo's white
balance (if they cannot be resolved, the preset's white balance applies).
A different LUT applies at the Amount times its strength; a preset
without a LUT fades the photo's LUT by (1 − Amount). Switches, the camera
profile (#254), the crop, spots and masks are the preset's at any Amount
above 0. A Colour Grading hue (#267) takes the shorter way round the
wheel while both ends tint, and otherwise the hue of the end that tints. While the application is the photo's latest step, changing the
Amount amends that step (`EditDocument::amend_latest`: the step is replaced under a new
sequence number, since the archive treats saved steps as immutable;
Amount 0 removes it), and the label gains the Amount ("Apply Preset
‘Punch’ 50 %"). After undo, another edit, or another photo, the Amount
is fixed.

**Storage.** Presets are per user, not per archive:
`~/Library/Application Support/Lysarkiv/Presets/<group>/<name>.json`
(separate from any archive, also when `--catalog` names another), one
level of group folders; files directly in `Presets` are the group "". New
presets go to "My Looks". Names compare case-insensitively within a group;
saving over a name needs `replace`, and names that map to the same file
name get " 2". Import picks the next free name ("Look 2"). Unreadable
files are listed with their error and can be deleted but not renamed or
exported. `--presets-root DIR` uses `DIR/Presets`, `DIR/LUTs` and `DIR/Profiles`
instead; the tests and `--commands` have no presets folder until one is
set, so they never touch the user's.

**LUTs and profiles (#368).** A preset refers to its LUT by fingerprint,
like a photo. A shared copy lives in `LUTs` beside `Presets`, so a preset
made in one archive works in every other. Applying it keeps a copy in
that archive (see [LUTs](luts.md)). The older `Preset LUTs` shelf is moved into the store when
the presets folder is opened. A LUT the store lacks is reported ("LUT “X”
missing, so the rest was applied") and the rest of the preset applies.
Renaming a LUT in the store renames it in the presets that use it. A
preset names its camera profile by name only, so each photo's camera
finds its own file (`Profiles/<camera>/…`, see
[camera profiles](camera-profiles.md)).

**Commands.** `develop.preset.list`, `apply` (`name`, `group`, `amount`),
`amount`, `save` (`name`, `group`, `groups` as comma-separated ids,
`replace`), `rename` (`to`, `to_group`), `delete`, `import` (`path`,
`group`) and `export` (`path`, a file or a folder). In the Library,
`apply` applies to the selection at 100 % as one grouped Library step,
like a paste ("Apply Preset ‘X’ (N Photos)"), and `save` captures the
current photo. `ui.inspect` lists the presets under `presets` (folders,
each preset's groups, LUT and warnings or error) and the last application
in Develop with whether its Amount can still change. `import` and `export`
open a picker without `path`.

**The Presets section (step 2).** It is a panel heading like the
sections' (`presets`, second in `edits::panel_headings`, after the
histogram), so `develop.section` collapses it and the layout file keeps
it; the section is placed in one spot in `adjustments.slint`, and its key
(**L**, `develop.preset.focus`) is one `DEVELOP_KEYS` entry, both
provisional until Thomas settles them. The rows are groups then their
presets; which groups are closed is kept in the archive's layout file as
`presets.collapsed=A/B` (`develop.preset.group`). Rust owns the state
(`PresetState`): it publishes the rows when the presets, the filter, the
highlight or a group change, updating the model in place so a row's hover
and rename survive, and the Amount row and the collapsed heading's note
with every other edit. Every gesture runs a command: `develop.preset.focus`,
`filter` (`text`), `highlight` (`delta` or `name`), `preview` (`name`, or
none to end), `new` (the Save dialog), `update`, `duplicate` and `reveal`;
the dialog's Move, Update and Delete confirm before running `rename`,
`update` and `delete`.

Drag the bottom edge of the Presets section to set its list height. The list
scrolls independently while the filter stays above it. The default fits
12 rows (including group headings); shorter lists only use the space they
need. The height is app-wide, and **Reset Panel Layout** restores it.

**Favourites (#439).** A preset's right-click and ⋯ menu (the same menu)
has **Add to Favourites** or **Remove from Favourites**; there is no star
on each row, so the list stays calm. A **Favourites** group at the top
lists them by name, and the preset is still in its own group too. The
group is hidden when there are none. It collapses like any group, under
the key `.favourites` (no group folder can be named that: the store skips
names that start with a dot). The favourite is kept in the preset's own
file as `"favourite": true`, written only when set. A rename, a move and
**Update from Current Settings** keep it. A duplicate, an export and an
import start as non-favourites, and an older build ignores the field, so
the format version stays the same. `develop.preset.favourite` (`name`,
`group`, `favourite`, which toggles when left out) rewrites that file, so,
like a rename, it is refused while an import writes the presets.

A **preview** (resting on a row for `Metrics.preset-hover-delay`, 150 ms,
or the arrow keys' highlight) is only the open photo's live state:
`EditController::preview_preset` sets the live adjustments to the preset
applied to the committed ones and marks the preview as a preset's. Any
other edit (a slider, a tool, a command) drops a preset preview before it
starts, so a stale preview is never committed. The panel records which
showed it (`PanelState::hover_preview`): Esc and the filter losing its
focus end the keys' preview, and leaving the list ends the pointer's.
The list sits in one TouchArea that keeps its hover while the pointer
passes over its rows, so leaving it ends the preview as the pointer
moves, with no timer, and passing from row to row never flashes the
photo without one. A hover never imports a LUT: the
presets' LUT shelf is registered with the LUT resolver, so a shelved LUT
previews from there, and applying imports it into the archive as before.
Dragging the Amount previews `PresetApplication::preview_amount` and the
release commits `develop.preset.amount`, amending the same step.
`ui.inspect`'s `presets.panel` reports the section: expanded, filter,
rows (with each preset's summary, such as "Tone, Colour +4", and any status or warning), highlight, preview, Amount, heading note,
closed groups, the Apply Preset menu and the dialog.
