### LUTs (#81)

> Historical note: this page refers to the former `pwl` tool, removed in #503.

A photo can carry one 3D LUT (a "look"), read from an Adobe/Resolve
`.cube` file and applied last, in the final pass. `image_domain::lut` is
the model: the parser (`Lut3d::parse_cube`), tetrahedral interpolation
(`Lut3d::apply`), Fujifilm's log curves and the application
(`LookLut`); `display.wgsl`'s `look()` is its GPU twin.

**Format.** `TITLE`, `LUT_3D_SIZE` (2…65), `DOMAIN_MIN`/`DOMAIN_MAX`
(or Resolve's `LUT_3D_INPUT_RANGE`), `#` comments, blank lines and CRLF;
unknown keywords are skipped, and red varies fastest. The parser is
bounded and never panics: a file is at most 48 MiB and a line 4096 bytes,
the table is allocated only after the size is known (65³ is 275k
entries), and it reports, by line, a missing or out-of-range size, a 1D
LUT (`LUT_1D_SIZE`), the wrong number of entries, a non-numeric or
non-finite value, an empty domain, or a file that is not text. Unit tests
cover each, plus every truncation of a small file and 4000 seeded
random corruptions of it. Inputs outside the domain are clamped to it,
and the output to `[0, 1]`.

**Import, not reference: one store for the app (#368).** LUTs live in
one folder for the whole app, `LUTs` beside `Presets` and `Profiles` in
the per-user data folder (`develop_settings::luts::LutStore`), as ordinary
`<name>.cube` files, or `<folder>/<name>.cube` for one level of folders.
Every archive uses the same store. Photos and presets reference a LUT by
its fingerprint (the SHA-256 of its file) and keep its name for display,
so moving or deleting the original breaks nothing, importing the same
file twice is one LUT, and renaming or moving a LUT in the store keeps
every look that uses it (stored names follow; an archive closed during a
rename catches up when it opens). A hidden `.index.json` caches each
file's fingerprint by size and time, with the input encoding it was
imported with. Tables are parsed once and interned for the process
(`&'static Lut3d`, at most 256 MiB, as `EditParameters` is `Copy`); a
missing file is remembered for 2 s before it is looked for again. If the
LUT is missing, the photo renders **without** it, keeps the reference,
its collapsed heading reads "Missing" and the section says the file is
missing and to import the same file again; it re-applies when the file is
back. The render key carries the missing flag, so thumbnails redraw when
the file is back. No LUT is bundled or committed: tests and the control
demo generate theirs.

Before #368 each archive had its own library, `<archive>.luts/` of
`<sha256>.cube` files with a `luts.json` of names, and presets kept their
LUTs in a `Preset LUTs` shelf. Opening an archive (and the presets folder)
moves such a folder into the store (`LutStore::migrate_library`): a file
leaves the old folder only once its copy is on the disk and hashes to the
same fingerprint. A file that fails stays where it was and is reported
(`ui.inspect`'s `luts_store.migration`); a later run tries again, and a
store file of the same name but different content gets the next free name
("Name 2") rather than being overwritten. A copy is written under a
hidden name of its own, checked, and then linked into its free name; the
link fails if a file already has that name, say one another copy of the
app put there a moment earlier, and the copy tries the next name. Nothing
but that hidden file is ever deleted. While a file is still in the old
folder because its copy failed, photos and presets that use it keep
finding it there. The old folder is removed once it is empty.

**Where it applies.** The final pass is

```
linear → exposure → black & white → tone & colour → base curve → sRGB → LUT → blend → Tone Curve (#248) → Colour Grading (#267)
```

and the LUT's input encoding chooses what the table reads:

| Input | Table input | Before the LUT | Not applied | Output |
|---|---|---|---|---|
| Display (sRGB / Rec. 709), the default | The display pixel, after the base curve and sRGB encoding, `[0, 1]` | Every adjustment: white balance, exposure, black & white, tone and colour, the base curve, and the spatial (sharpening, Texture, Clarity, noise reduction), spot and geometry stages | — | Display values |
| F-Log, F-Log2 | The exposed scene-linear pixel after black & white and the tone and colour controls, lifted by the base curve's mid-grey gain (below), converted from linear Rec. 709 to F-Gamut and log-encoded | White balance, exposure, black & white, tone and colour, and the spatial, spot and geometry stages | The base tone curve and the sRGB encoding: the LUT is the tone curve and output transform | Rec. 709 display values |

Both outputs are blended in display space with the photo's own display
pixel: `out = display + (lut − display) · strength`. Strength 0 removes
the LUT from the stage key, so it is byte-identical to no LUT, and so is a
missing file. Display suits most creative LUTs; the camera-log inputs
suit LUTs built for Fujifilm's F-Log or F-Log2 footage, such as ETERNA.
The import guesses the input from the name (`F-Log2`, then `F-Log`, else
Display); it can be changed per photo. F-Log C (F-Gamut C) is not offered.

**Fujifilm log.** From Fujifilm's public data sheets (F-Log Data Sheet
Ver. 1.2, F-Log2 Data Sheet Ver. 1.0): `out = c·log10(a·in + b) + d` from
`cut1` up and `e·in + f` below, `in` scene-linear reflection and `out` the
10-bit code value over 1023:

| | a | b | c | d | e | f | cut1 | 18 % grey | 90 % white |
|---|---|---|---|---|---|---|---|---|---|
| F-Log | 0.555556 | 0.009468 | 0.344676 | 0.790453 | 8.735631 | 0.092864 | 0.00089 | 470 | 705 |
| F-Log2 | 5.555556 | 0.064829 | 0.245281 | 0.384316 | 8.799461 | 0.092864 | 0.000889 | 400 | 570 |

Tests pin grey and white to those codes (within half a code) and the
curves' continuity at `cut1`. F-Gamut has the ITU-R BT.2020 primaries and
D65, so linear Rec. 709 → F-Gamut is the ITU-R BT.2087 matrix
(`REC709_TO_F_GAMUT`), checked against the primaries.

**Mid grey.** A log LUT replaces the base curve, so it should show the
photo as bright as the curve does. Process 4's curve shows scene 0.18 at
display 0.336, +0.9 stop (as camera JPEGs show a RAW's metered grey),
while Fujifilm's LUTs show their 18 % grey near display 0.18 (ETERNA:
code 400 → sRGB 0.458). Encoding our 0.18 straight to code 400 rendered
every log LUT about a stop darker than the photo without it (and than the
camera's own Provia JPEG of the same RAW, with the PROVIA LUT). So a log
input first scales the scene by the curve's mid-grey gain,
`curve(0.18) / 0.18` (`log_input_gain`, `lut_a.w` in the shader): the
photo's displayed mid grey is what reaches the LUT's 18 % grey code. With
no curve (processes 1 to 3, which show 0.18 at sRGB 0.46 like the LUTs)
the gain is 1 and scene 0.18 lands exactly on code 470 or 400. Exposure
moves it either way.

**Interpolation and parity.** Both sides interpolate tetrahedrally (six
tetrahedra on the cube's diagonal, exact on the grid and for any linear
grade). The GPU keeps each table as a `size³` RGBA32F 3D texture (the
last four used, by table) and reads its corners with `textureLoad`, never
a filtering sampler; a frame without a LUT binds a 2³ placeholder and
branches past the lookup. `tiled_gpu.rs` checks every input at strength
100 % and 35 %, sizes 2, 17 and 33, with a non-linear grade over a hue wheel, against the CPU twin within the
existing one-code tolerance, and that strength 0 and no LUT are equal.
render-core's `final_pass_rgb8` applies the same `LookLut`, so the
Develop view, `pwl render`, export and thumbnails agree
(`render_core.rs` checks a channel swap end to end).

**CPU cost (#370).** The CPU final pass prepares the LUT once per render
(`LookLut::prepare`, like the Tone Curve's table): the log input's gain
runs the whole base tone curve, and per pixel that was about half of an
F-Log2 LUT's cost. The lookup skips its domain division over `[0, 1]`
(exact there), picks its tetrahedron's corners and weights from a small
table rather than from six branches, and is inlined into the pass, which
cut a Display LUT's extra cost from about 22 to 13 ns a pixel on one
core. All of this keeps the output bit for bit (`lut.rs` checks the
lookup against the plain formula, ties and edges included). On the M2
Ultra a full-size GFX 50R `pwl render` with an F-Log2 33-point LUT spent
about 1.8 s more CPU in the final pass than the same edit without it;
now about 0.6 s, with the same PNG bytes. `viewport-renderer`'s
`final_pass_bench` example times the pass on one thread with and without
LUTs of 33 and 65 points on the Display and F-Log2 inputs, and prints an
output hash to compare changes by.

**UI and commands.** The **LUTs panel** (`develop.section.luts`, under
Presets, collapsed by default so the panel still fits a 13" screen) works
like Presets: the store's LUTs by folder, a filter
(`develop.luts.filter`), a highlight that previews without a step (arrow
keys, or resting the pointer on a row; `develop.luts.highlight`,
`develop.luts.preview`), a click to apply (`develop.luts.apply`, one
step), and each row's ⋯ menu: Rename, Move to Folder…, Duplicate, Show in
Finder and Delete… (`develop.luts.rename`, `.move`, `.duplicate`,
`.reveal`, `.delete`). The panel's ⋯ imports a `.cube` file or a folder
of them (`develop.luts.import {path?, folder?}`; a folder's subfolder
becomes the LUTs' folder). Delete asks first and says which photos in
**this archive** (named) and which presets use the LUT, and that other
archives were not checked: their photos keep the reference and show it
missing. `ui.inspect`'s `luts_panel` reports the rows, filter, highlight,
preview and any open dialog; `luts` lists the store and `luts_store` its
folder and what moving older folders did.

The photo's LUT shows at the top of the **LUTs section** (#437; there is
no separate LUT section), collapsed by default (a collapsed heading shows
the LUT's name or "Missing"). With a LUT on the photo it shows its name
(`develop.lut.name`) with a Clear button (`develop.lut.clear`), the Input
menu (`develop.lut.input`) and the Strength slider (`slider.lut.strength`)
above the list; without one the section is just the list. The heading's
switch is the LUT's (`develop.switch.lut`, `develop.toggle_section
{"section": "lut"}`, #383); switched off, the section dims as others do.
Saved panel layouts that name the old `lut` section still load. A saved
order lists every section there was, so one that does not name `luts` is
from before the LUTs section: LUTs take the `lut` section's place and a
hidden `lut` hides them. Otherwise, including the default order, `lut` is
dropped and LUTs keep their own place and state. Separately, an opened
`lut` opens LUTs when the saved folds do not name `luts`. `develop.lut.import {path?}` imports into the
store and applies (without `path`, the dialog); `develop.lut.set {id,
strength?, input?}` chooses one by id, a unique id prefix of six or more
characters or a unique name (`id: null` or `"none"` clears it); choosing
another LUT keeps the strength. Each is one undo step, and a Strength drag
is one too; `develop.set {"lut.strength": N}` works with a LUT.
`Section::Lut` (ticked by default) copies, pastes and syncs the LUT;
Reset All and the section's reset clear it. `ui.inspect` reports `lut:
{id, name, strength, input, missing}` (or null). `pwl render --lut
FILE.cube [--lut-input f_log2] --set lut.strength=60` renders one without
importing it.

**Stages.** It is per pixel, so it is in the final stage key only
(`FinalParams.lut`): choosing, weakening or changing the input re-runs the
final pass, never source, linear, spatial or spots (`develop_view.rs` and
the control demo count the runs). `lut_strength_drag_frame` benches a
Strength drag on F-Log2, with `plain_ms`/`lut_ms` exposure ticks without
and with a LUT.
