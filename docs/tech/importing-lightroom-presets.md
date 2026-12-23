### Importing Lightroom presets (#175, step 1)

Lightroom Classic and Camera Raw develop presets become normal PWL
presets (#175's path 2; the camera profiles of path 1 and the look
builder are later steps). The conversion is the library crate
`crates/preset-import`, with two front doors that share it: the desktop
app's **Import Lightroom Presets…** (`apps/desktop/src/presets/import.rs`,
`ui/preset-import.slint`) and the CLI's `pwl presets import <path>
[--dry-run] [--group NAME] [--to FOLDER] [--verbose]`
(`apps/render-cli`). The CLI is the batch converter Thomas asked about,
so no separate binary has to be kept in step with settings versions:
both are built from the same `develop-settings`.

**Reading, never running.** An `.lrtemplate` is a Lua table
(`s = { id = …, internalName = …, title = …, type = "Develop", value = {
settings = { … } } }`). `preset_import::lua` is a small bounded parser for
that data subset (tables, strings with Lua's escapes and long brackets,
numbers, booleans, nil, comments) with limits on size, depth and items;
nothing is evaluated, and any expression or call is an error. An `.xmp`
preset's `crs:` fields come from `raw_loader::read_xmp_properties`, the
bounded XMP reader the RAW sidecars use, extended to return every
property of a namespace with `rdf:Seq` lists (the point curves, `"x, y"`
items). A folder is walked to `MAX_FOLDER_DEPTH` 8, at most `MAX_FILES`
20 000 files of at most 4 MiB, symlinks not followed.

**One mapping.** `preset_import::mapping::convert` maps Lightroom's
field names, as written in presets and catalogs, to PWL controls and
parts, and reports an `Outcome` for every field: **Mapped** (same scale),
**Approximated** (clamped to PWL's range, or a style PWL draws
differently), **Skipped** (a missing tool, a per-photo value such as the
crop, lens profile or Upright, a panel the preset turns off, or a value
that cannot be carried), **Neutral** (a missing tool at the value that
changes nothing, so nothing is lost) or **Ignored** (information, such
as process 2010 fields superseded by their 2012 ones). The Lightroom
catalog import reads a photo's develop settings through the same
function (`lightroom_import::develop_settings`), so there is one
Lightroom-field → PWL table. Highlights of the mapping:

- The 2012 Basic fields (`Exposure2012`, `Contrast2012`, … `Clarity2012`),
  `Texture`, `Vibrance`, `Saturation`, white balance (`WhiteBalance`
  As Shot / Auto / Custom, `Temperature`, `Tint`), sharpening, Defringe's
  amounts, lens and post-crop vignetting (`PostCropVignetteStyle` 1 and 2
  are approximated by PWL's style), Black & White
  (`ConvertToGrayscale`, `GrayMixer*` only with it on).
- The Tone Curve 1:1 (#248): `ToneCurvePV2012`, `…Red`, `…Green`,
  `…Blue` point lists, the parametric sliders and their splits (a missing
  split takes Lightroom's default 25/50/75). The preset holds just the
  curves it lists (format version 2's `tone_curve_parts`).
- The Colour Mixer and Calibration by Lightroom's names (#249):
  `HueAdjustmentRed` … `LuminanceAdjustmentMagenta`, `RedHue`,
  `RedSaturation`, … `ShadowTint`.
- Colour Grading and split toning (#267): `ColorGradeMidtone*`,
  `ColorGradeGlobal*`, `ColorGradeShadowLum`, `ColorGradeHighlightLum`,
  `ColorGradeBlending`; the shadows' and highlights' Hue and Saturation
  come from `SplitToningShadowHue`, `…Saturation`, `SplitToningHighlight…`
  (Lightroom writes no `ColorGradeShadowSat`), and Balance from
  `SplitToningBalance` (or `ColorGradeBalance`). A preset with a split
  toning tint (a saturation above 0) but no `ColorGrade*` field (made
  before Lightroom 10) gets Blending 100: Lightroom writes 100 when it
  upgrades split toning in use, as 510 of the 856 graded photos in
  Thomas's catalog show, and keeps 50 for split toning left at 0 (all 627
  such photos).
- Noise reduction (#321): `LuminanceSmoothing`,
  `LuminanceNoiseReductionDetail`, `…Contrast`, `ColorNoiseReduction`,
  `…Detail` and `…Smoothness` onto Detail ▸ Noise Reduction's six
  sliders, same scale and defaults, **Approximated**: the values carry as
  they are, but PWL's filters are its own and render from process 17.
- Process 2010 fields without a 2012 one, local corrections, Defringe's
  hue ranges (another scale) and `Incremental*` (JPEG only) are skipped
  with why.

**Missing tools** are reported, not built: creative profiles other than
Adobe's (`Look`; an Adobe Look such as Adobe Color is kept by name as the
preset's profile since #368, and `CameraProfile` maps to the Profile section since #254, see [Camera
profiles](camera-profiles.md#camera-profiles-254)), dehaze, auto
tone and manual chromatic aberration. The review and the CLI's report
count the presets that use each, which is how the next tools for #175
are chosen.

**Partial presets.** A converted preset holds exactly the fields the
Lightroom preset held (`Preset::from_parts`): its controls by id, its
parts (white balance, black & white, vignette style, tone curve), and
nothing else, as PWL presets already are.

The desktop reviews settle Adobe and film profile choices before checking
for duplicates. They compare DCP camera models against the distinct
camera metadata in the open archive, not the current grid selection.
The review uses the same profile folders as Develop. A matching preset
already saved with its original profile reference counts as imported;
the review does not rewrite it.
The standalone CLI keeps the original profile references.

**Planning and writing** (`preset_import::plan`, `apply`). Each file's
group is the asked group, else an `.xmp` preset's `crs:Group`, else its
folder's name, else "Lightroom Presets"; its name is the preset's title
(the file's name when the title cleans to nothing, else "Preset").
Names are settled by the store's own rules, so the dry run never promises
a name `PresetStore::save` refuses: the name as stored (cleaned, at most
`MAX_NAME_CHARS`), compared case-blind with Unicode lowercasing
(`presets::same_name`), the base shortened so a " 2" survives the limit.
A preset whose converted values equal a preset already in that group with
that name is **already imported**; another with the same name gets the
next free name ("Look 2"); one that converts to nothing is **nothing to
import**. Names are compared through maps keyed by group folder and
folded name (`presets::fold`), so planning and regrouping stay linear;
`Existing` holds the store's presets read once, which the review reuses as
the group is typed. Applying writes through `PresetStore::batch`, which
reads each group folder once rather than once a preset (thousands of
presets took minutes), and returns what it wrote
(`Written`: path, name and bytes), which `remove_written`/`restore_written` use
for undo and redo: undo removes only files still byte-identical to what
was written, and redo never overwrites. A name taken between the dry run
and the import is numbered on rather than stopping the batch.

**In the app.** `preset_import.open {path?, group?}` (a picker without
`path`) lists the files at once (a path that cannot be read or holds no
presets fails the command and opens the review with why), then opens the
review while a worker thread reads and plans them (`preset_import::plan_found`;
about 60 ms for 3 000 small templates in release). The review is a dialog
like the Lightroom import's: counts, the groups (a lone pack of at most
200 presets opens with its presets, a preset with its fields: name, value,
outcome, PWL control or why), the missing tools and **Into group**.
`preset_import.import` writes on a worker thread too (about 17 s for
3 000 presets, nearly all of it each file's flush to the disk) and closes
the review when it is done. Meanwhile the review's problem line shows how
far it is ("Reading presets: 1,200 of 3,074…", "Importing: 800 of
3,065…"), `ui.inspect`'s `presets.import.busy` says the same, `ui.settle`
waits. While either import writes (or stops), `presets::import_writing`
holds: the other's Open and Import, `develop.preset.import`, and every
preset save, rename, delete, update and duplicate, and every LUT rename
or move (`develop.luts.rename`, which rewrites the presets using it), are
refused, and
Library undo or redo of an Import Presets step waits, as the writer
(`PresetBatch`) knows each group's names from when it started. Cancel (`preset_import.close`) stops before the next
file: the presets written stay, as one undo step, and the Library's
status line says how many (Develop keeps it for `ui.inspect`'s
`message`, not over the photo). Both workers share `crate::worker` with Import from
Lightroom / Camera Raw…; the store is listed on the worker after an
import, as listing thousands of presets takes about 0.2 s (and 5 000
mask presets about 0.1 s). `preset_import.group {group}`,
`preset_import.toggle {row}`, `preset_import.import` and
`preset_import.close` drive it; `ui.inspect`'s `presets.import` reports
it. Importing is one Library step (`LibraryStep::PresetImport`), so the
Library's undo (Photo ▸ Undo, Cmd-Z in the Library) removes the presets
again from any view.

**Import from Lightroom / Camera Raw… (#368).** File ▸ Import from
Lightroom / Camera Raw… (`migrate.open {path?, pick?}`) brings over
everything a person made or bought for Lightroom or Camera Raw in one
review (`preset_import::migrate`). Without `path` it looks in Adobe's user
folders (`~/Library/Application Support/Adobe/CameraRaw/CameraProfiles`,
`…/CameraRaw/Settings`, `…/CameraRaw/Curves`, `…/Lightroom/Develop Presets`
and `…/Lightroom/Local Adjustment Presets`); `pick` asks for a folder
instead, such as a backup. Every file is sorted by its content, not its
extension, and nothing is written until `migrate.import`:

| Kind | Recognised by | Done |
|---|---|---|
| Camera profiles | a `.dcp` that parses | copied into the profile store, by camera |
| Develop presets | a Develop `.lrtemplate`, an `.xmp` of develop settings | through the preset import above, into their packs |
| Curves | an `.xmp` that sets only tone curves | a curves-only preset in the group "Curves" |
| Adobe .xmp profiles and Looks | an `.xmp` marked `Profile` or `Look`, or with colour tables | skipped: "Adobe profile format: not supported" |
| Adobe's own profiles | copyright Adobe, or inside an app | skipped |
| Local adjustment presets | a `LocalizedAdjustmentPreset` template | a mask preset (#417), in a group named after its folder inside the scanned one ("Lightroom" straight in the scanned folder or in `Local Adjustment Presets`) |
| Other files | anything else | skipped, with why |

A local adjustment preset (`preset_import::local`) is read like a develop
template: its `value` (or `value.settings`) keys are the XMP `Local…`
fields, as Lightroom writes them (`local_Exposure2012`) or in lower camel
case, so `local_Exposure2012` and `exposure2012` map as
`LocalExposure2012` and `exposure` as process 2010's `LocalExposure`, on
the same mapping as masks read from XMP (`mapping::photo`). Lightroom
stores them from −1 to 1 (exposure in quarters of the ±4 EV slider); they
are scaled to the mask sliders and clamped. Values PWL's masks lack, such
as Dehaze, Blacks, Sharpness or a curve, are left out and named in the
review with how many presets use each ("as mask presets; not carried:
Dehaze (3), Sharpness (1)"). A localised title (`$$$/Key=Text`) is its
text. The synthetic `tests/local-fixtures/Synthetic Lift.lrtemplate` uses
Lightroom's own key names; it sits apart from `tests/fixtures`, which the
develop preset tests scan whole. A mask
preset with the same name and edits is already there; one with the same
name and other edits is saved as "Name 2". Mask presets are written last,
with the same stop check before each.

The review lists each kind with how many were found and how many are new;
the importable kinds have a checkbox (`migrate.toggle {kind, on}`), and
the button counts what will be copied. A profile already in the store
(same bytes, same camera) and a preset already imported are not new, so
a second run finds nothing to import. `ui.inspect`'s `migrate` reports
the kinds and every file with its kind, detail and whether it is already
here. The originals are never changed.

The scan and the import run on a thread of their own, so the window stays
responsive with a folder of hundreds of profiles. While they run the
review says how far they are ("Importing: 40 of 240…", `migrate`'s
`busy`), Import is disabled and Cancel stops them before the next file,
profile, preset or curve alike; what was already copied stays. After
Cancel during an import the dialog closes at once, but the import counts
as running until its thread has stopped: `ui.settle` waits, `migrate`
shows `stopping`, no new review opens, and the status line then says
what was copied ("…; stopped before the rest"). If the thread dies (a bug),
the review closes and the status line says the import stopped
unexpectedly; what was copied stays, and a new import can start. The store's
files are read and hashed once per scan, not once per profile, and the
import reuses that.

**Licensing.** Third-party presets (VSCO's and others') are never
committed, nor any value copied or derived from them; the tests and the
control demo use synthetic presets written for this project
(`crates/preset-import/tests/fixtures` and `tests/local-fixtures`). Field names are learnt from
presets on the maintainer's machine, read as copies, and Adobe's public
XMP namespace; see the technology register.
