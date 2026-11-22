# Design proposal: presets and camera recipes (#188)

**Status:** approved after Thomas's review on 2026-11-21. Step 1 (the
model, the per-user storage with its LUT shelf, and the `develop.preset.*`
commands) and step 2 (the Presets section in Develop, the Save dialog and
Settings ▸ Apply Preset) are implemented, see
[Presets](../technical-direction.md#presets-188) in the technical
direction. Step 3 is not. His answers and three follow-up questions are
under [Decisions and follow-up questions](#decisions-and-follow-up-questions);
steps 1 and 2 take the recommended answers (the L key, the section first
under the histogram and open, the LUT shelf), and they stay provisional
until answered.

Thomas, on #188: "take recipes and turn them into presets, again with
sliders, and maybe at some point also noise addition." A **preset** here is a
named, partial set of develop settings that the user applies in one step and
can then keep editing, because applying a preset only moves the existing
sliders. A **camera recipe** (a list of in-camera settings such as film
simulation, dynamic range, white balance and shift, highlight and shadow tone,
colour and clarity) becomes a preset through a documented, measured mapping
onto our controls. A recipe can be typed in, or read from the maker notes of
a photo shot with it.

## Contents

- [What we build on](#what-we-build-on)
- [User experience](#user-experience)
- [Data model and storage](#data-model-and-storage)
- [Applying a preset](#applying-a-preset)
- [Pipeline, process and cost](#pipeline-process-and-cost)
- [Camera recipes](#camera-recipes)
- [Later: grain and Colour Chrome](#later-grain-and-colour-chrome)
- [Clean room and licensing](#clean-room-and-licensing)
- [Testing](#testing)
- [Phasing](#phasing)
- [Decisions and follow-up questions](#decisions-and-follow-up-questions)

## What we build on

| Piece | Where | What presets use it for |
|---|---|---|
| Control registry | `develop_settings::registry` | Stable dotted ids (`light.highlights`, `color.saturation`, `lut.strength` …) that "are persisted by history labels and future presets, so they are never renamed or reused". A preset names its values by these ids |
| `SettingsTransfer` and `Section` (#58) | `develop_settings::transfer`, `ui/settings-sync.slint` | Apply-onto-a-photo semantics: only chosen sections, the target keeps its process, guides follow `guides_after`, one undo step or one grouped Library step |
| Settings schema and migrations | `SETTINGS_SCHEMA_VERSION` (15) | Presets store values at a schema version and are migrated forward by the same code as photos |
| LUT library (#81) | `<catalog>.luts/<sha256>.cube` and `luts.json` | A preset refers to a LUT by hash; film simulations resolve to the user's own Fujifilm LUTs |
| Crop presets (#100) | `<catalog>.crop-presets` | Precedent for presets as small files; develop presets go one level up, to the per-user folder, so every catalog has them |
| Fujifilm recipe parsing (#179) | `photo_metadata::FujifilmRecipe`, `labels.rs` | Film simulation (`FilmMode`, monochrome in `Saturation`), grain roughness and size, Colour Chrome and FX Blue, white balance, kelvin and R/B shift, highlight and shadow tone, sharpness, high-ISO NR, clarity, and the three DR tags |
| As-shot dynamic range (#174) | process 8 | The file's own DR 200 %/400 % baseline is already applied, so a recipe's DR is not a slider |
| `EditDocument` history | `develop_settings::history` | Apply is one step; the Amount slider amends that step while it is on top |

## User experience

### Panel policy

Thomas's direction from the review: room over cramming. The Develop panel
may scroll rather than squeeze its rows, and its sections collapse (they
already do, and are remembered). Hiding and reordering sections can come
later. Presets therefore get a section of their own instead of hiding in a
popup.

### Where presets live in the window

Thomas will use presets a lot. A preset list on the far side of the window
from the sliders it moves (two side panels open at once) is what he wants to
avoid. A list that is too hidden is the other failure. The options:

| Option | For | Against |
|---|---|---|
| **A Presets section at the top of the Develop panel**, with a key | One panel; the sliders the preset moves are just below the list; collapses to one heading like any section; no new pane or splitter | Pushes the controls down while expanded, so the panel scrolls sooner |
| A tab in the side panel (Adjust · Presets) | Full height for a long list | Hides the sliders while browsing, so the effect of a preset on them is not seen |
| A second side panel on the left | Separate, as in Lightroom | Two panels, one each side; the layout Thomas finds annoying |
| A popup from the panel's title bar (the first draft) | Costs no row | Not formal enough for a tool used all the time |

**Recommended: a Presets section**, the first section of the Develop panel's
scrolling content (under the pinned histogram, above White Balance). It is
expanded by default. Like every section, its heading collapses it, and the
state is kept with the layout.

```text
┌ Develop ─────────────── Process 10  ↶ ↷ ┐
│ (histogram, pinned)                       │
│ ▾ PRESETS                         ＋  ⋯   │
│   🔍 Filter                               │
│   ▾ Recipes                               │
│      Classic Cuban Neg   WB·Tone·Col·LUT  │
│      Kodachrome-ish      Tone·Col·LUT  ⚠  │  ⚠ LUT not found
│   ▸ My Looks (6)                          │
│   Amount ──────────●──── 70 %             │  after applying
│ ▾ WHITE BALANCE                           │
│   …                                       │
└───────────────────────────────────────────┘
```

- **Heading.** The heading carries **＋** (Save Current Settings as
  Preset…) and **⋯** (Make Preset from Camera Recipe…, New Recipe Preset…,
  Import…, Show Presets Folder). Collapsed, the heading names the last
  preset applied to this photo, if that is still the top history step (for
  example "Presets · Classic Cuban Neg 70 %"), as the LUT heading names the
  LUT.
- **Groups.** Presets are grouped (Recipes, My Looks and any groups the user
  makes) and sorted by name. Each group collapses on its own, remembered
  with the layout, so a long list costs only the groups in use. Rows are a
  list row (22 px) each.
- **Chips.** Each row shows the sections the preset touches as short chips,
  so it is clear that a recipe will not touch Exposure or the crop.
- **⚠.** It marks a preset whose LUT cannot be found (see
  [Where presets are stored](#where-presets-are-stored)); its hover hint
  says which film simulation or LUT is missing.
- **Filter.** Typing filters by name across groups, opening the groups that
  match.
- **Hover preview.** Hovering a row for 150 ms renders the open photo with
  the preset in the viewport and the histogram, through the same live path
  as a slider drag. Nothing is recorded. Moving off the list returns to the
  photo's settings.
- **Apply.** A click (or Enter on a row) applies the preset as one undo
  step, "Apply Preset ‘Classic Cuban Neg’". Every slider it moved stays
  editable, a few rows below.
- **Amount.** After applying, an **Amount** row (0–100 %, default 100)
  appears at the bottom of the section. While "Apply Preset" is the photo's
  latest step, dragging Amount rescales that step in place, so there is
  still one undo step. The history label gains the amount ("… 70 %"). Any
  other edit ends the chance to rescale and hides the row, and Amount is not
  stored in the photo's settings.
- **Row menu.** Right-click or ⋯ on a row: Rename, Move to Group, Update
  from Current Settings (re-captures the same sections), Duplicate,
  Export…, Re-map with Current Calibration (recipe presets), Delete.

**Keys.** **L** (for *looks*; P is Pick) in Develop jumps to the presets: it
expands the section if collapsed, scrolls it to the top of the panel and
puts focus in its filter. Then:

| Key | Action |
|---|---|
| typing | Filter by name |
| Up / Down | Move through the rows; the highlighted row is previewed, as on hover |
| Left / Right | Collapse or expand the highlighted row's group |
| Enter | Apply the highlighted preset and return focus to the photo |
| Esc | Return focus to the photo without applying; if L expanded the section, it collapses again |

So a preset is a key, a few letters, arrows to compare, and Enter, without
the pointer. L works without Alt on a Danish keyboard, and is free in the
Develop scope (the masks tool's own L is in the tool's scope).
**Save Current Settings as Preset…** is **Shift-Cmd-N**, which is free and
needs no Alt either.

The same presets also appear as **Settings ▸ Apply Preset ▸ (group) ▸
(preset)**, which is the route in the Library.

**In the Library**, Settings ▸ Apply Preset applies to the selection as one
grouped Library step ("Apply Preset ‘X’ (N Photos)"), saved atomically and
undone with Cmd-Z, exactly like a paste. Amount is 100 % there.

### Saving a preset

**Save Current Settings as Preset…** opens a dialog built from Copy
Settings' section picker (`ui/settings-sync.slint`), with a name and a group:

| Group in the dialog | Default | Why |
|---|---|---|
| White Balance | unticked | Usually per light, not per look |
| Light ▸ Exposure | unticked | Per photo |
| Light ▸ Tone (Contrast, Highlights, Shadows, Whites, Blacks) | ticked | The look |
| Colour | ticked | |
| Black & White | ticked | |
| LUT | ticked | |
| Detail (Sharpening, Presence) | ticked | |
| Lens (profile, Distortion, Vignetting) | unticked | Describes a lens, not a look |
| Effects (vignette, later grain) | ticked | |
| Crop & Rotate, Spot Removal, Masks (#198) | unticked | Per picture |

The dialog differs from Copy Settings in one way: it splits Light into
Exposure and Tone. This is a preset-only filter on control ids; the Copy
Settings checklist is unchanged. Every control of a ticked group is saved,
including those at their default, so a preset can also reset (for example,
Clarity 0). The preset's chips come from the groups it holds.

### Making a preset from a photo's recipe

For a Fujifilm photo whose maker notes carry a recipe:

- **Make Preset from Camera Recipe…** (in the Presets section's ⋯ and the Settings
  menu, and as a button beside the recipe in the Info panel, #191) opens the
  Save dialog pre-filled. The name is the film simulation and the photo's
  name (for example "Classic Negative, DSCF1753"), the group is Recipes, and
  the groups are the ones the recipe maps to. Below the checklist, a
  read-only summary lists every recipe field and what it maps to, including
  the fields with no control yet (grain, Colour Chrome, FX Blue, NR).
- **Apply Camera Recipe** (Settings menu, `develop.preset.apply_camera_recipe`)
  applies each photo's *own* recipe to itself without saving a preset. In
  Develop it applies to the open photo; in the Library it applies to every
  selected photo, each from its own maker notes, as one grouped step. This is
  "start from the look I shot".
- Both are disabled for photos without a recipe (non-Fujifilm files, or
  maker notes without these tags).

### Typing a recipe

**New Recipe Preset…** (Manage…) opens a small form: one menu per recipe
field, in the camera's own terms (Film Simulation, Dynamic Range, White
Balance and R/B shift, Highlight, Shadow, Colour, Sharpness, NR, Clarity,
Grain, Colour Chrome, FX Blue). It goes through the same mapping as a
recipe read from a photo, so a recipe found online becomes a preset by
copying its settings into the form. Parsing pasted recipe text is not part of
this proposal.

## Data model and storage

### Where presets are stored

Thomas wants presets available in every catalog, so they belong to the app,
not to a catalog:

| Option | For | Against |
|---|---|---|
| **A per-user folder of JSON files**, `~/Library/Application Support/Photo Workflow Lab/Presets/<group>/<name>.json` | Shared by every catalog; a preset file *is* the export format; easy to back up, share and inspect; survives a catalog rebuild | A preset can refer to a LUT that the open catalog lacks (solved below); writes must be atomic; names must be made filename-safe |
| A folder beside each catalog, `<catalog>.presets/` (the first draft) | Next to the LUT library it refers to, like the crop presets (#100) | Each catalog has its own presets |
| A table in a catalog | Transactions | Per catalog; needs separate import and export |

**Recommended, as Thomas suggested: the per-user folder.** It sits beside the
default catalog's own folder, but does not move with a catalog opened from
elsewhere. The subfolders are the groups (one level). The app watches nothing;
it re-reads the folder when the Develop panel opens or **⋯ ▸ Show Presets
Folder** is used. Unreadable or newer-format files are listed greyed with the
reason, and are never rewritten. Writes go to a temporary file and are renamed
into place, as export does.

**LUTs across catalogs.** The LUT library (#81) stays per catalog, with the
LUTs under `<catalog>.luts/` by content hash. So that a preset made in one
catalog works in another, the app keeps a **LUT shelf** for presets,
`Photo Workflow Lab/Preset LUTs/<sha256>.cube` beside the `Presets` folder,
with a small index of names, input encodings and film-simulation tags:

- Saving a preset that uses a LUT copies that LUT onto the shelf (once per
  hash).
- Applying a preset resolves its LUT in this order: the catalog's library
  by hash (or by film-simulation tag); then the shelf, by hash or tag, in
  which case the LUT is imported into the catalog's library first (same
  hash, so idempotent), as #81's import does; else the preset applies
  everything else and reports the missing LUT.
- The shelf is the user's own local copy. It is never exported with a
  preset or committed, so Fujifilm's LUTs are still never redistributed.
  **Export…** writes only the JSON, which names the LUT by hash, name and
  tag.

Moving the whole LUT library to the per-user folder would be simpler still,
but it changes #81's layout and its catalog-relative paths, so it is left as
a follow-up question.

### The preset file

```json
{
  "format": "photo-workflow-lab-preset",
  "version": 1,
  "name": "Classic Cuban Neg",
  "settings_schema": 15,
  "controls": {
    "light.highlights": -30,
    "light.shadows": -15,
    "color.saturation": 40,
    "detail.clarity": -40
  },
  "white_balance": { "mode": "as_shot", "shift": { "red": 4, "blue": -5 } },
  "lut": { "film_simulation": "classic_negative", "input": "f_log2", "strength": 100 },
  "recipe": {
    "mapping_version": 1,
    "film_simulation": "classic_negative",
    "dynamic_range": 400,
    "white_balance": "auto",
    "white_balance_shift": [4, -5],
    "highlight_tone": -2.0,
    "shadow_tone": 1.0,
    "colour": 4,
    "clarity": -4,
    "grain": { "strength": "strong", "size": "large" },
    "colour_chrome": "strong",
    "colour_chrome_fx_blue": "strong"
  }
}
```

The values in this example are illustrative. The real numbers come from the
calibration (see [Calibration](#calibration)).

- **`controls`** holds registry ids and values. A preset touches exactly the
  ids it lists, which makes it partial at the control level, finer than a
  section. Unknown ids are reported and skipped, and values are clamped as a
  settings document's are.
- **Structured parts** use the settings document's own shapes
  (`white_balance`, `black_white`'s switch and filter, `lut`, `effects`'
  style, and `geometry`, `spots` and `masks` when ticked). There are two
  *relative* forms that only a preset needs, each resolved per photo when it
  is applied:
  - `white_balance.shift`: a red/blue shift on top of the target's as-shot
    (or Auto) balance;
  - `lut.film_simulation`: "the LUT tagged as Classic Negative" (in the
    catalog's library, else on the presets' LUT shelf) instead of a hash (a user-saved preset stores the `id` hash, as a photo
    does).
- **`settings_schema`** is the schema of the values. Loading migrates them
  forward through the photo migrations; a preset from a newer build is
  refused, not rewritten.
- **`recipe`** is kept for presets made from a recipe. It records the source
  in camera terms, the fields we cannot map yet, and the `mapping_version`
  that produced the values. A later, better calibration never changes an
  existing preset by itself. **Re-map with Current Calibration** (the row
  menu) rewrites it explicitly, in the same spirit as Update to Current
  Process.
- **Never in a preset:** the process version (as with every transfer) and
  guides.

## Applying a preset

```mermaid
flowchart TD
  A["Preset file"] --> B["Migrate values to the current schema"]
  B --> C{"Resolve relative parts<br/>for this photo"}
  C -->|"LUT"| C1["By hash or film-simulation tag:<br/>catalog library, then the shelf<br/>(else: skip and report)"]
  C -->|"WB shift"| C2["Target as-shot multipliers,<br/>its own shift removed,<br/>preset shift applied, then temperature and tint"]
  C1 --> D["Target settings: listed ids and parts<br/>replaced, everything else kept"]
  C2 --> D
  D --> E{"Amount a"}
  E -->|"a = 100 %"| F["Commit: one undo step<br/>(or one grouped Library step)"]
  E -->|"a below 100 %"| G["Interpolate from the photo's<br/>values before the preset"] --> F
```

**Rules.**

- Only what the preset lists changes; everything else keeps its value.
- The target keeps its process (`EditDocument::apply_adjustments`). Values
  for controls that its process does not run are stored but inert, and the
  panel shows "Needs process N" as usual. The preset row's hint says so
  before applying.
- Guides follow `transfer::guides_after`, as with a paste.
- A preset that would not change the photo records nothing.

**Amount.** `a` runs from 0 to 100 %. The "before" values are the photo's own
values just before the preset was applied:

| Value kind | At Amount `a` |
|---|---|
| Numeric registry controls | `before + a·(preset − before)` |
| White balance temperature and tint | Interpolated in mireds and tint; the result is Custom, unless `a` = 100 % and the preset's mode is a mode (As Shot, Auto, a named preset) |
| LUT, same LUT as before | Strength interpolated |
| LUT, a different LUT (or none before) | The preset's LUT at `a ×` its strength; the earlier LUT is replaced |
| Switches and choices (B&W on, filter, LUT input, vignette style) | The preset's value for any `a` > 0; the B&W mix sliders interpolate |
| Crop, spots, masks (only if the preset has them) | Taken as they are for any `a` > 0 |
| `a` = 0 | Exactly the before settings; no step is recorded |

## Pipeline, process and cost

**Presets add no stage and no math.** They write values into existing
controls, so their pixels are exactly the pixels of the same values set by
hand. That gives three consequences:

- **No process gate and no schema bump** for presets themselves. The preset
  file has its own version, and photos keep their schema (16 if #198 lands
  first, else 15).
- **Look stability is unaffected.** A preset's values are fixed when it is
  saved. Recalibrating the recipe mapping changes only presets that are
  re-mapped explicitly, and never a photo that already has the values.
- **The cost of an apply** is the cost of the same edit by hand:

| A preset touching… | Re-runs | Cost (from the existing benches) |
|---|---|---|
| Light ▸ Tone, Colour, B&W, LUT, Effects | Final pass only | A slider tick: well under a frame |
| Detail (Sharpening, Presence) | Spatial stage and final pass | A Presence tick: about 10 ms (Mac Studio) to 27 ms (laptop) at 1:1 on the K10D (#184) |
| White balance | Source develop of the visible tiles | About 11 ms a tile, as any WB change |

**Hover preview** uses that same path, admission and coalescing, so a fast
sweep down the list renders only where the pointer rests. A preset with
white balance is the costly case (a re-develop per hover). If it proves
sluggish on the laptop, the preview can leave WB out and show a "WB not
previewed" hint; this is to be measured in step 2.

**Exports** are unchanged: a preset costs nothing at export beyond the
controls it set. A Library apply is one catalog transaction plus developed
thumbnail refreshes (#108), as a paste is.

## Camera recipes

### What maps to what

Highlight and shadow tone are in the camera's own steps (`−raw / 16`, half
steps on some bodies); Colour, Sharpness, NR and Clarity are in steps of ±1.
The "initial guess" column is a starting point for calibration, not a
decision.

| Recipe field | Parsed by `photo-metadata` | Our control | Mapping | Initial guess |
|---|---|---|---|---|
| **Film simulation** | `film_mode`; monochrome sims in `saturation` | LUT (F-Log2 input) | The user's LUT tagged with that simulation (below) at 100 % strength | — |
| Monochrome sims (Acros, Monochrome, ± R/Ye/G filter) | `saturation` | Black & White on, filter menu; plus the Acros or Monochrome LUT if tagged | Filter Ye/R/G → our Yellow/Red/Green filter preset; no filter → Neutral | — |
| Sepia | `saturation` | B&W on | Toning has no control yet; listed as not mapped | — |
| **Dynamic range** (100/200/400/Auto) | DR tags | None | Informational: the target file's own DR baseline (process 8) already applies | — |
| **White balance** | `white_balance`, `color_temperature` | WB mode | Auto → As Shot when the target photo was itself shot on an auto WB (its maker notes say so), else our Auto; Daylight, Cloudy, Incandescent, Fluorescent, Flash → our presets; Kelvin → Custom at that temperature | — |
| **WB shift** R/B | `white_balance_shift` | Temp, Tint (resolved per photo) | Scale the red and blue multipliers by `(1 + α·R)` and `(1 + α·B)` and invert to temperature and tint with the existing multipliers → temperature/tint routine | α ≈ 2–3 % per step |
| **Highlight tone** | `highlight_tone` | Highlights | Same sign: + is harder and brighter | ≈ 15 per step |
| **Shadow tone** | `shadow_tone` | Shadows | **Opposite sign**: + is harder and darker, and our + lifts | ≈ −15 per step |
| **Colour** | `saturation` (colour sims) | Saturation | Same sign | ≈ 10 per step |
| **Clarity** | `clarity` (`raw / 1000`) | Clarity (process 9) | Same sign | ≈ 10 per step |
| **Sharpness** | `sharpness` | Sharpening Amount | Default 40, plus steps | ≈ 10 per step |
| High ISO NR | `noise_reduction` | None yet (chroma NR is fixed; no luminance NR) | Kept in `recipe`, not mapped | — |
| **Grain** (Off/Weak/Strong × Small/Large) | `grain_roughness`, `grain_size` | None yet: Effects ▸ Grain (later) | Kept in `recipe`; mapped once grain exists | — |
| **Colour Chrome**, **FX Blue** | `color_chrome`, `color_chrome_fx_blue` | None yet (later) | Kept in `recipe` | — |

The camera applies Highlight and Shadow tone, Colour and Clarity on top of
the film simulation's own rendering. With an F-Log2 LUT, our tone and colour
controls act on the scene-linear values *before* the LUT, which replaces the
base curve (#81). That is a close analogue: the tones are reshaped and then
the film simulation renders them. The calibration measures how close.

### Film simulations come from the user's LUTs

Fujifilm publishes F-Log2 3D LUTs for its film simulations; Thomas has them,
and #81 imports them with the F-Log2 input. They are never bundled or
committed. To let a recipe say "Classic Negative" without a hash:

- `luts.json` gains an optional **film simulation tag** per LUT.
- On import, the tag is guessed from the file's name, as the input encoding
  is today (for example, a name containing "ClassicNeg" or "Classic
  Negative").
- The LUT section shows the tag as a small menu under Input, so a wrong guess
  is fixed in one click.
- The tags use the simulation names `photo_metadata::labels::film_simulation`
  already produces (Provia/Standard, Velvia/Vivid, Astia/Soft, Classic
  Chrome, Pro Neg. Hi, Pro Neg. Std, Eterna, Eterna Bleach Bypass, Classic
  Negative, Nostalgic Neg, Reala Ace, Acros, Monochrome), stored as stable
  snake-case keys.

When a recipe's simulation has no tagged LUT, the preset applies everything
else, leaves the LUT as it was, and the status line and the row's ⚠ say
"No LUT tagged Classic Negative: Import…". There are no built-in
approximations of Fujifilm's film simulations. Building our own looks is
#175's subject, and fitting tables to Fujifilm's output would be derived from
their rendering.

### The white balance shift, carefully

A photo *shot with* a recipe may already carry its shift inside its as-shot
multipliers. Step 3 starts with a measurement: the same scene shot with
shift 0 and with, for example, R+4 B−5, comparing the RAFs' recorded WB
levels. The result decides the resolution rule:

- **If the as-shot multipliers include the shift** (expected):
  - Applying a photo's own recipe to itself keeps As Shot, with no shift
    added twice.
  - Applying a recipe to another photo divides out that photo's own recorded
    shift, then applies the recipe's.
- **If they do not include it:** the recorded shift is applied on top of As
  Shot in both cases.

Either way the result is a Custom temperature and tint resolved per photo,
so a Library apply over a mixed shoot gives each photo the recipe's
*relative* look.

### Calibration

The mapping is measured, not guessed, in the way #174 measured DR:

- **Reference pairs.** Thomas makes a private calibration set with in-camera
  RAW conversion (or Fujifilm's own converter) from a few RAWs per body
  (X-Pro2 and GFX 50R, three scenes: daylight, mixed colour, high contrast).
  One setting changes at a time: Highlight −2…+4, Shadow −2…+4, Colour −4…+4,
  Clarity −5…+5, WB shift ±4 on each axis, Sharpness ±4. Everything else stays
  at the film simulation's defaults, and each simulation he uses is rendered
  once at all-zero settings.
- **Measurement.** Render each RAW with the matching F-Log2 LUT, then fit the
  slider value per step:
  - Highlight and Shadow tone: the luma response per tone band (median log
    difference in luma bands, as in #174's tables);
  - Colour: the chroma radius;
  - WB shift: a neutral patch's chromaticity;
  - Clarity and Sharpness: band energy at their scales.

  Report the residual against the camera JPEG per photo and as a group
  median.
- **Recording.** The fitted per-step values are mapping version 1 and are
  written into `docs/technical-direction.md` with the residuals. The
  before/after images go on the private quality page, never into the
  repository.
- **What Thomas makes (he has offered to).** A first batch that is small
  enough for an afternoon, then a second:
  - **Batch 1, X-Pro2, one scene.** A daylight scene with a neutral grey
    area and a range of saturated colours (a colour chart if he has one).
    From one RAF, the camera's RAW Conversion makes one JPEG per setting,
    at Classic Negative: Highlight and Shadow at each whole step from −2 to
    +4 (7 each), Colour −4 to +4 (9), WB shift R and B at −4, −2, +2, +4
    (8). Plus one JPEG at all-zero settings for each film simulation he
    uses. About 40 conversions.
  - **Batch 2.** The other two scenes (mixed light, high contrast), Clarity
    and Sharpness sweeps, and the GFX 50R.
  - No labelling is needed: each JPEG's own maker notes record the settings
    it was made with, and the harness reads them with `photo_metadata`.
  - The files stay in a private folder outside the repository; only the
    fitted numbers and residuals are committed.
- If a single linear factor fits poorly (for example, Highlight tone
  saturating at +3 and +4), the mapping becomes a small per-step table
  instead.

```mermaid
flowchart LR
  R["RAF maker notes<br/>or the recipe form"] --> M["Recipe<br/>(camera terms)"]
  M -->|"mapping v1<br/>(measured)"| P["Preset values<br/>and relative parts"]
  M -->|"unmapped fields"| K["Kept in recipe:<br/>grain, Colour Chrome,<br/>FX Blue, NR, toning"]
  P --> A["Apply: resolve per photo"]
  L["LUT library tags"] --> A
```

## Later: grain and Colour Chrome

These are separate issues once presets have landed. They are sketched here so
that the recipe's fields have a destination.

**Grain (Effects ▸ Grain: Amount, Size, Roughness).**

- **Deterministic and resolution-aware.** The grain is a pattern fixed in the
  as-shot frame (a hash of the position at a grain size given as a fraction
  of the long side), so 1:1, Fit and an export at any size agree. Below 1:1
  the pattern is band-limited to the screen's sampling, rather than aliased.
- **Where.** Luminance-only, multiplicative and strongest in the mid-tones,
  in scene-linear before the base curve or an F-Log LUT, so it rolls off in
  highlights and shadows as film grain does.
- **Exact no-op at Amount 0.** No process gate, by the same rule as the
  vignette.
- **Recipe mapping.** Weak/Strong and Small/Large become Amount and Size
  values measured against camera JPEGs, like the other fields.

**Colour Chrome and FX Blue.** A saturation-dependent darkening of strongly
saturated colours (all hues for Colour Chrome, blues for FX Blue). It goes in
the tone and colour step, per pixel, exactly a no-op at Off, and is measured
against camera JPEGs at Weak and Strong.

## Clean room and licensing

- Recipe settings are public, factual camera settings that the user types or
  that the camera recorded. We describe and map them in our own words and
  code. No converter's code or tables are used.
- The maker-note tag ids come from ExifTool's published tag table, as in
  #174 and #179. What the values *mean* for rendering comes from our own
  measurements.
- No community recipes are bundled: the recipe form and "from this photo"
  cover Thomas's use without republishing anyone's collection.
- Fujifilm's LUTs are never bundled, committed or exported inside a preset. A
  preset refers to them by film-simulation tag or by hash. Tests generate
  their own LUTs, as #81's do.

## Testing

- **File format:**
  - round trip, migration of values from an older schema, refusing a newer
    format, unknown ids skipped and reported, clamping;
  - atomic writes, and names made filename-safe without collisions;
  - a preset saved in one catalog applies in another: its LUT comes from
    the shelf and is imported once, by hash; with the LUT on neither, the
    rest applies and the LUT is reported.
- **Apply:**
  - only listed ids change;
  - the process is kept;
  - one undo step, and one grouped Library step for a selection;
  - Amount 0 changes nothing and Amount 100 % equals the preset;
  - interpolation for each value kind;
  - the Amount drag amends the top step only;
  - guides follow `guides_after`.
- **Equivalence:** a photo with a preset applied renders byte for byte like
  the same values set by commands (`pwl render` and the Develop view).
- **Recipes:**
  - mapping each field from `FujifilmRecipe` codes, including half-step
    tones, monochrome sims and unknown codes (which are kept, not mapped);
  - film-simulation tag guessing from LUT names;
  - WB shift resolution under both outcomes of the as-shot measurement, on
    test RAFs with rewritten maker notes, as #174 rewrote DR.
- **UI (`ui_check`):**
  - the Presets section, its groups, rows and chips, collapsed and
    expanded, remembered with the layout;
  - L focuses the filter; arrows preview, Enter applies, Esc restores;
  - hover and arrow preview record nothing and are undone on leaving;
  - the Amount row, the Save dialog's defaults, and the Library submenu;
  - the 13" check follows the panel policy: rows keep their `Metrics`
    heights and the panel scrolls to every control. With the Presets
    section collapsed, today's controls still fit at 1440 × 891, so
    nothing regresses for a user who collapses it.
- **Control demo:** apply a preset, change the amount and undo; make a preset
  from the X-Pro2 fixture's recipe.

## Phasing

```mermaid
flowchart LR
  S1["Step 1: model,<br/>storage, commands"] --> S2["Step 2: Presets UI"]
  S1 --> S3["Step 3: recipe model,<br/>mapping, calibration"]
  S2 --> S4["Step 4: recipe UI"]
  S3 --> S4
  S4 --> S5["Later: grain,<br/>Colour Chrome, toning"]
```

| Step | Scope | Visible result |
|---|---|---|
| 1. Model, storage, commands | `develop_settings::presets`: file format, load, save and migrate; partial apply by registry id and structured parts; Amount interpolation; history amend; `develop.preset.{list, apply, save, rename, delete, import, export}`; tests | Presets saved and applied by command, including on a Library selection |
| 2. Presets UI | The Presets section with groups, chips, filter, hover and arrow preview, and Amount; the L key; the Save dialog (the section picker with Light split); the row menu; Settings ▸ Apply Preset submenu and Shift-Cmd-N; `ui.inspect` `presets`; user guide | Thomas saves and applies his own looks |
| 3. Recipe model, mapping, calibration | A `Recipe` type from `FujifilmRecipe` (or typed); LUT film-simulation tags in `luts.json`, with guessing; the WB-shift measurement; the calibration harness and mapping v1 recorded with residuals; no new UI beyond the LUT tag menu | `pwl render --recipe-from DSCF1753.RAF` matches the camera's look as measured |
| 4. Recipe UI | Make Preset from Camera Recipe…, Apply Camera Recipe (Develop and Library), the Info panel button (#191), the recipe form, Re-map with Current Calibration | Classic Cuban Neg as a preset, with sliders |
| Later | Grain, Colour Chrome and FX Blue, toning (Sepia, monochrome WC/MG), luminance NR, preset thumbnails in the list | Each its own issue |

Steps 2 and 3 are independent once step 1 has landed.

## Decisions and follow-up questions

Thomas reviewed the first draft on 2026-11-21. He agreed with questions 2 to
7, answered 8 (yes, he can make the calibration set), and redirected 1
(storage) and 9 (where presets show). This draft follows those answers;
questions 10 to 12 are new, raised by the redirections.

1. **Storage.** *Thomas:* central to the app, so presets are available in
   every catalog. *Now:* a per-user folder of JSON files,
   `~/Library/Application Support/Photo Workflow Lab/Presets/<group>/<name>.json`,
   with a LUT shelf so presets that use a LUT work in any catalog. The file
   is also the export format.
2. **Partial presets.** *Decided:* registry ids as the unit, saved by
   section, with Light split into Exposure and Tone for presets.
   White Balance, Exposure, Lens, Crop & Rotate, Spots and Masks are
   unticked by default.
3. **Amount.** *Decided:* interpolate from the photo's own values before
   the preset. It can be adjusted while "Apply Preset" is the latest step,
   by amending that step, and is not stored in the settings.
4. **Film simulations.** *Decided:* Thomas's Fujifilm F-Log2 LUTs, tagged
   by simulation in the LUT library (guessed from the name, editable), and
   no built-in approximations for now.
5. **WB shift.** *Decided:* resolve per photo at apply time into Custom
   temperature and tint, with no new relative WB field in the schema, after
   measuring whether as-shot multipliers already include the shift.
6. **Recipe DR.** *Decided:* informational only; the file's own DR
   baseline (process 8) stays in charge, and no slider moves for it.
7. **Bundled recipes.** *Decided:* none. Thomas types recipes into the
   form or makes them from his own photos.
8. **Calibration set.** *Thomas:* yes. *Now:* it makes sense, and batch 1
   (one X-Pro2 scene, about 40 in-camera conversions, see
   [Calibration](#calibration)) is enough to fit mapping v1 for Highlight,
   Shadow, Colour and WB shift. Step 3 can start on the harness before it
   arrives.
9. **Where presets show.** *Thomas:* more formal than a popup, used a lot,
   separate from the develop settings but not in a second panel on the
   other side, perhaps with a key. *Now:* a collapsible Presets section at
   the top of the Develop panel, a key that jumps to it, and the Settings
   menu. The panel may scroll (his panel policy).
10. **The key.** *Recommended:* **L** (for *looks*), since P is Pick: it
    expands and focuses the Presets section; arrows preview, Enter applies,
    Esc goes back to the photo.
11. **Section position and default.** *Recommended:* first in the panel's
    scrolling content (below the pinned histogram), expanded by default.
    Once sections can be reordered, Thomas can move it.
12. **LUTs across catalogs.** *Recommended:* the presets' own LUT shelf now,
    so #81's per-catalog library is unchanged. Moving the whole LUT library
    to the per-user folder is a separate issue if wanted.
