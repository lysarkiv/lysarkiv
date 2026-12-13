# Tentative Technical Direction

This is an exploratory direction rather than a final architecture.

## Proposed stack

- **Language:** Rust
- **UI:** Slint
- **Image viewport and GPU processing:** wgpu
- **Catalog:** SQLite
- **Workspace and builds:** Cargo
- **Native image integrations:** narrow adapter crates where needed

## Architectural goals

- Keep UI code separate from image processing.
- Make transformations independently testable.
- Keep unsafe code and native-library calls behind narrow boundaries.
- Allow CPU reference and GPU implementations of important operations.
- Make processing jobs cancellable.
- Prevent stale render results from replacing newer results.
- Support future plugin-like composition without requiring a stable plugin ABI immediately.

## Tentative workspace

```text
apps/
  desktop/              Application executable

crates/
  application/          User actions and high-level coordination
  ui-bridge/            Slint-facing application API
  ui-render-bridge/     Connection between UI and image viewport

  catalog/              Catalog domain model
  catalog-sqlite/       SQLite persistence
  metadata/             Normalized metadata types
  sidecar/              Nondestructive edit serialization

  image-types/          Pixels, dimensions, regions and color-domain types
  image-io/             Common decoding interfaces
  decode-jpeg/          JPEG decoding
  decode-png/           PNG decoding
  decode-raw/           RAW decoding and embedded previews

  pipeline/             Processing graph and stage contracts
  pipeline-cpu/         Clear, deterministic reference implementation
  pipeline-gpu/         Accelerated wgpu implementation

  transform-basic/      Exposure, contrast and simple color operations
  transform-geometry/   Crop, rotation and resampling
  transform-lens/       Distortion and vignetting correction
  transform-color/      Profiles and color-space transformations

  scheduler/            Priorities, cancellation and render revisions
  preview-cache/        Thumbnail and developed-preview cache
  export/               Output rendering and encoding

  test-support/         Shared assertions and fixture utilities
  test-corpus/          Test-case descriptions and fixture discovery
```

The exact number of crates should evolve. A component deserves its own crate when it has a meaningful interface, independent tests, optional dependencies, multiple implementations, or a distinct safety boundary.

Small arithmetic operations can remain modules rather than becoming tiny packages.

## Implemented first durable slice

The first durable implementation narrows the tentative workspace to
`image-domain`, `raw-loader`, `viewport-renderer`, `preview-service`,
`slint-render-bridge`, and `apps/desktop`, plus the pure-logic
`develop-pyramid` for the Develop view (#51). It decodes one supported NEF,
PEF or RAF off-thread, retains the finite developed scene-linear range (including
negative and greater-than-one channels) in RGBA16F level planes and tiles on
Slint's shared wgpu device, and renders revisioned exposure changes into
immutable imported textures. (The original whole-frame RGBA32F path remains in
`preview-service` for the browse-to-edit adapter and `render-cli`; the desktop
Develop view no longer uses it.) The final display conversion alone maps negative values to black and
clips values above the display range.

This is a deliberate vertical boundary, not a commitment to collapse the later
catalog, pipeline, scheduler, or color-management architecture into these six
packages. See [Durable RAW exposure vertical slice](raw-exposure-vertical-slice.md)
for ownership, copy behavior, spike disposition, and limitations.

The edit model is now promoted ahead of the second develop control:
`develop-settings` owns the typed settings document, the declarative control
registry, process-version policy, and snapshot undo history, and
`catalog-sqlite` persists per-photo develop state and history. See
[Develop settings, controls, and process versions](#develop-settings-controls-and-process-versions).

The catalog spike now contains a deliberately isolated application adapter over
those durable crates. It keeps the spike's one SQLite/cache implementation,
maps a stable catalog asset plus selection generation onto a process-local
`ImageId`, uses the shared `FrameSession` for revision/sequence creation, and
imports a developed texture only after both selection admission and durable
`AdmissionGate` admission succeed. This proves the seam without prematurely
promoting the spike UI or schema into the workspace.

The spike's proven library schema and incremental indexing design have since
been rewritten durably: `catalog-sqlite` is one catalog for the library and
develop state (roots, scans, file identity, availability, metadata,
preview-cache index, culling, settings and history, with backed-up
per-component migrations), and `library-index` indexes folders in the
background into it, making thumbnails from embedded previews read through
`raw-loader`. Neither depends on `spikes/`. See
[The durable catalog](library-and-catalog.md#the-durable-catalog).

## Develop settings, controls, and process versions

These rules exist before a second develop control so that every later control
inherits them rather than retrofitting them.

### Settings document

`DevelopSettings` is the complete nondestructive develop state of one photo:
an explicit `process_version` plus nested adjustment groups
(`adjustments.light`, `adjustments.geometry` for crop and rotate, and
`adjustments.white_balance`). Every field has a neutral default. The
persisted form is versioned JSON with two independent numbers:

- `schema_version` describes the *document shape*. It changes when fields are
  added, moved, or renamed. Decoding is tolerant: a missing group or field takes
  its neutral default, unknown fields are ignored, and out-of-range values are
  clamped to the control's range. A newer schema, schema 0, an unknown process,
  or a non-finite value is rejected rather than silently rewritten. Migrations
  are forward-only and tested; the legacy single `exposure_ev` value is the
  implicit "schema 0" and migrates through `from_legacy_exposure_ev`.
- `process_version` describes the *image math*. A document that predates
  process versioning is evaluated as process 1, never as "latest", because its
  pixels were produced by the oldest math.

Adding a field does not need a new process; changing what an existing value
means does.

| Schema | Change |
|---|---|
| 1 | Process version plus `adjustments.light.exposure_ev` |
| 2 | `adjustments.geometry`: crop, straighten, quarter turns and flip (#61). Omitted while it is the default, so an unframed document encodes as before apart from the number. Migration 1 → 2 drops any stray `geometry` an experiment may have written (schema 1 ignored it) |
| 3 | `adjustments.white_balance`: mode plus temperature and tint relative to the camera's as-shot multipliers (#59). Omitted while As Shot, so `render_key()` and stored documents of unedited photos are unchanged. Migration 2 → 3 drops any stray `white_balance` (schema 2 ignored it) |
| 4 | Tone and colour controls (#56): `adjustments.light.{contrast, highlights, shadows, whites, blacks}` and `adjustments.color.{vibrance, saturation}`, each −100…100. Each field is omitted while 0 and `color` while both are, so unedited documents and their `render_key()` are unchanged. Migration 3 → 4 drops any stray `color` group and stray light tone fields (schema 3 ignored them) |
| 5 | Perspective and lens distortion (#121): `adjustments.geometry.{perspective_vertical, perspective_horizontal, distortion}`, each −100…100 (non-finite values are rejected, the rest clamped on load). Each is omitted while 0, so documents without a correction, their `render_key()` and their pixels are unchanged; no process bump, since geometry never changes what a developed pixel means. Migration 4 → 5 drops the three fields if a schema 4 document carries them (schema 4 ignored them) |
| 6 | Sharpening controls (#127): `adjustments.detail.{sharpen_amount, sharpen_radius, sharpen_detail, sharpen_masking}` (Amount 0…150, default 40; Radius 0.5…3.0 px, default 1.0; Detail 0…100, default 25; Masking 0…100, default 0). Each is omitted while at its default and `detail` while all are, so unedited documents, their `render_key()` and their pixels are unchanged; no process bump, since the defaults are process 6's fixed sharpening bit for bit. Processes 1–5 have no spatial stage and ignore them. Migration 5 → 6 drops a stray `detail` group (schema 5 ignored it) |
| 7 | Black & white (#130): `adjustments.black_white.{enabled, red, orange, yellow, green, aqua, blue, purple, magenta}`, the switch and eight hue mix sliders (−100…100, default 0). Each field is omitted while at its default and the group while all are, so unedited documents, their `render_key()` and their pixels are unchanged; no process bump, since off is an exact no-op under every process. The mix is kept while off. Migration 6 → 7 drops a stray `black_white` group (schema 6 ignored it) |
| 8 | Texture and Clarity (#128): `adjustments.detail.{texture, clarity}`, see [Texture and Clarity](#texture-and-clarity-128) |
| 9 | Guided perspective's guides kept with the edit (#136): a top-level `guides` beside `adjustments`, `{guides: [{axis, start, end}], base: {vertical, horizontal, straighten_degrees}}`, see [Crop and rotate](#crop-and-rotate-61). Not an adjustment: never rendered, not in `render_key()`, not copied. Omitted while there are none (and `base` while zero), so documents without guides encode as before apart from the number. On read guides are sanitised (ends clamped to the frame, zero-length or non-finite ones dropped, at most two per axis) and a base without guides is dropped. Migration 8 → 9 drops a stray `guides` (schema 8 ignored it) |
| 10 | Spot removal (#131): `adjustments.spots`, a list of `{mode, x, y, source_x, source_y, radius, feather, opacity}` (`mode` `heal` or `clone`; centres as fractions of the stored, sensor, frame; `radius` a fraction of its long side, 0.0005…0.1; `feather` and `opacity` 0…1), at most 100, blended in order. See [Spot removal](#spot-removal-131). Spots are edits: in `EditParameters`, `render_key()`, `edited_everywhere()` and copy/paste. Omitted while empty, so documents without spots, their `render_key()` and their pixels are unchanged; no process bump, since no spot is an exact no-op under every process. On read spots are clamped into range (non-finite values reset) and cut to 100. Migration 9 → 10 drops a stray `adjustments.spots` (schema 9 ignored it) |
| 11 | LUTs (#81): `adjustments.lut.{id, name, strength, input}`: the SHA-256 (lower-case hex) of an imported `.cube` 3D LUT, the name shown for it, Strength 0…100 % (default 100) and the input encoding (`display`, the default, `f_log` or `f_log2`). See [LUTs](#luts-81). A LUT is an edit: in `EditParameters`, `render_key()`, `edited_everywhere()` and copy/paste. `id` is omitted without a LUT, and the other fields while at their defaults, so documents without a LUT, their `render_key()` and their pixels are unchanged; no process bump, since no LUT (or strength 0) is an exact no-op under every process. On read the id is lower-cased and anything but 64 hex digits fails the document (it is a file name), strength is clamped to 0…100, the name is cut to 256 characters, and without an id the group resets. Migration 10 → 11 drops a stray `adjustments.lut` (schema 10 ignored it) |
| 12 | Lens profile corrections switch (#92): `adjustments.geometry.profile_corrections`, on when absent and written only while `false`. See [Lens profile corrections](#lens-profile-corrections-92). Under process 7 it turns the RAF's embedded distortion profile off; earlier processes keep it but render without a profile. It is an edit (in `EditParameters`, `render_key()` while `false`, `edited_everywhere()` and Copy Settings' Lens section); documents with it on keep their shape and render key. The bump makes older builds refuse a pasted `false` they would drop on re-save. Migration 11 → 12 drops a stray `geometry.profile_corrections` (schema 11 ignored it) |
| 13 | Texture ▸ Threshold and Clarity ▸ Size (#172): `adjustments.detail.{texture_threshold, clarity_size}`, 0…100, default 50, omitted while 50. See [Presence detail](#presence-detail-process-9-172-152). They render from process 9 on and are disabled ("Needs process 9") before it; they are edits (in `EditParameters` and `render_key()` while not 50, `edited_everywhere()`, and Copy Settings' Detail ▸ Presence with Texture and Clarity). Documents without them keep their shape and render key. The bump makes older builds refuse a pasted Threshold or Size they would drop on re-save, which would change the photo once it is updated. Migration 12 → 13 drops a stray `detail.texture_threshold` or `detail.clarity_size` (schema 12 ignored them) |
| 14 | Vignetting (#189): Lens ▸ Vignetting, `adjustments.lens.vignetting{,_midpoint,_hardness,_roundness,_x,_y}` (amount and offsets −100…100, the rest 0…100; defaults 0, 50, 0, 100, 0, 0), and Effects' post-crop vignette, `adjustments.effects.vignette{,_midpoint,_roundness,_feather,_highlights}` (amount and roundness −100…100, the rest 0…100; defaults 0, 50, 0, 50, 0). See [Vignetting](#vignetting-process-10-189). Each value is omitted while at its default, so a document without them keeps its shape and render key. Lens ▸ Vignetting renders from process 10 on and is disabled ("Needs process 10") before it; the post-crop vignette renders under every process. Both are edits (`EditParameters`, `render_key()` while not default, `edited_everywhere()`), copied by Copy Settings' Lens and Effects. The bump makes older builds refuse a pasted vignette they would drop on re-save. Migration 13 → 14 drops a stray `lens` or `effects` (schema 13 ignored them) |
| 15 | The post-crop vignette's style (#197): `adjustments.effects.vignette_style`, `exposure` (a scene-linear exposure offset with highlight protection, the default, omitted) or `paint` (#189's display-referred vignette). See [Vignetting](#vignetting-process-10-189) and [Exposure vignette](#the-exposure-vignette-and-the-reusable-mask-197). Migration 14 → 15 drops a stray `effects.vignette_style` and then writes `paint` for a document whose `effects.vignette` is non-zero, so every schema 14 vignette keeps its look (#199); one at 0 (shape only, or none) takes the default and keeps its shape and render key. It is Effects state: copied, reset and marked edited with the section. The bump makes older builds refuse a document they would render as Paint |
| 16 | Vignetting amounts beyond 100 (#204): `adjustments.lens.vignetting` and `adjustments.effects.vignette` take −200…200 (were −100…100); every other value keeps its range and meaning. See [Vignetting range, Lens groups and the scroll gutter](#vignetting-range-lens-groups-and-the-scroll-gutter-204). Values within ±100 render byte for byte as before and keep their shape and render key, so no process bump. Migration 15 → 16 clamps the two amounts to ±100, as schema 15 read them. The bump makes older builds refuse a document they would clamp back to ±100 |
| 17 | Masked local adjustments (#198): `adjustments.masks`, a list in application order of at most 16 `{name, kind, …shape, visible, amount, invert, edits}`; `kind` `linear` (`start`, `end`) or `radial` (`centre`, `radius` per axis, `angle`, `feather`, `roundness`), points as fractions of the as-shot frame, radii of its long side; `edits.{exposure (±4 EV), contrast, highlights, shadows, saturation (±100)}`. See [Masked local adjustments](#masked-local-adjustments-198). Masks are edits (`EditParameters`, `render_key()` for the masks that render, `edited_everywhere()`, Copy Settings' Masks, unticked by default). Omitted while empty, so documents without masks keep their shape, render key and pixels; no process bump, since no mask is an exact no-op under every process. On read values are clamped, non-finite ones reset, names cut to 64 characters and the list to 16; an unknown `kind` fails the document. Migration 16 → 17 drops a stray `adjustments.masks` (schema 16 ignored it) |
| 18 | Lens ▸ Defringe (#173): `adjustments.lens.defringe_{purple,green}_{amount,hue_min,hue_max}`, amounts 0…20 (default 0, off) and hue ranges in degrees 0…360 (defaults purple 250–320, green 90–150; a range whose maximum is below its minimum wraps through 0°). See [Defringe](#defringe-axial-chromatic-aberration-173). Each value is omitted while at its default, so documents without it keep their shape, render key and pixels; no process bump, since amounts 0 run nothing under every process. It renders from process 6 (it is the spatial stage's pre-pass) and is disabled ("Needs process 6") before; it is an edit (`EditParameters`, `render_key()` while not default, `edited_everywhere()`), copied and reset with Copy Settings' Lens. The bump makes older builds refuse a pasted Defringe they would drop on re-save. Migration 17 → 18 drops stray `lens.defringe_*` values (schema 17 ignored them) |
| 19 | The Tone Curve (#248): `adjustments.tone_curve.{highlights, lights, darks, shadows}` (−100…100, default 0), `{shadow_split, midtone_split, highlight_split}` (percent, defaults 25, 50, 75; kept in 5…95 and at least 5 apart) and the point curves `{point, red, green, blue}`, each a list of `[input, output]` pairs in 0…255 (2…16 points, whole numbers, inputs strictly increasing; empty for the straight line). See [Tone Curve](#tone-curve-248). Each value is omitted while neutral and the group while all are, so documents without a curve keep their shape, render key and pixels; no process bump, since the identity is skipped under every process. It is an edit (`EditParameters.curves`, `render_key()` while not neutral, `edited_everywhere()`), copied, reset and saved in presets with its section (ticked by default). On read non-finite values fail the document, amounts are clamped, splits sanitised and points rounded, clamped, sorted, deduplicated and cut to 16 (a curve left with fewer than two points is straight). The bump makes older builds refuse a curve they would drop on re-save. Migration 18 → 19 drops a stray `adjustments.tone_curve` (schema 18 ignored it) |
| 20 | Colour Mixer and Calibration (#249): `adjustments.color_mixer.{red,orange,yellow,green,aqua,blue,purple,magenta}_{hue,saturation,luminance}` and `adjustments.calibration.{red,green,blue}_{hue,saturation}` and `shadows_tint`, all −100…100, 0 neutral. See [Colour Mixer and Calibration](#colour-mixer-and-calibration-249). Each section is omitted while neutral, so documents keep their shape, render key and pixels; no process bump, since neutral values skip the stage under every process. They are edits (`EditParameters`, `render_key()` while not neutral, `edited_everywhere()`), copied and reset with Copy Settings' Colour (the mixer) and its new Calibration box, and presets carry them. The bump makes older builds refuse a document they would re-save without its colours. Migration 19 → 20 (after 18 → 19) drops a stray `color_mixer` or `calibration` |
| 21 | Camera profiles (#254): `adjustments.profile.{name, hash}`, the DNG camera profile (`.dcp`) the photo's colour starts from: its ProfileName (up to 256 characters) and the SHA-256 of the file chosen (64 lower-case hex digits, or empty for "whichever file the camera has"). See [Camera profiles](#camera-profiles-254). Omitted while there is none (PWL's own colour, the default), so documents keep their shape, render key and pixels; no process bump, since no profile skips the stage under every process. It is an edit (`EditParameters.profile`, `render_key()` while chosen; `render_key_for(camera)` also keys the file it resolves to, or that it is missing), copied (ticked by default), reset and saved in presets (unticked by default, so a preset saved from a photo without one does not take every photo's profile away; an imported preset that names one sets it) with the new Profile section. On read a name is trimmed and bounded and a malformed hash dropped. The bump makes older builds refuse a profile they would drop on re-save. Migration 20 → 21 drops a stray `adjustments.profile` |
| 22 | Film grain (#265): `adjustments.effects.{grain_amount, grain_size, grain_roughness}`, 0…100 (defaults 0, 25, 50; Amount 0 is off). See [Film grain](#film-grain-265). Each is omitted while at its default, so documents without grain keep their shape, render key and pixels; no process bump, since Amount 0 is an exact no-op under every process. Grain is an edit (`EditParameters`, `render_key()` while on, `edited_everywhere()`), copied, synced and saved in presets with Effects, and fades with a preset's Amount. Migration 21 → 22 drops a stray `effects.grain_*` (schema 21 ignored them) |
| 23 | Colour Grading (#267): `adjustments.color_grading.{shadow,midtone,highlight,global}_{hue,saturation,luminance}` (Hue 0…360, 360 the same as 0; Saturation 0…100; Luminance −100…100; all default 0), `blending` (0…100, default 50) and `balance` (−100…100, default 0). See [Colour Grading](#colour-grading-267). Each value is omitted while at its default and the group while all are, so documents keep their shape, render key and pixels; no process bump, since the stage is skipped under every process while every saturation and luminance is 0 (a hue alone does not grade). It is an edit (`EditParameters.grading`, `render_key()` while not at its defaults, `edited_everywhere()`), copied (its own Copy Settings box), reset and saved in presets with its own section. On read non-finite values fail the document and the rest are clamped into range. The bump makes older builds refuse a grade they would drop on re-save. Migration 22 → 23 drops a stray `adjustments.color_grading` (22 is #265's grain) |

### Control registry

Each numeric control is declared once in the `develop-settings` registry with a
stable dotted id (`light.exposure`), label, section, panel group (the heading
it shows under in the Develop panel; the section's label unless a section is
split, as Geometry is into Transform and Lens), minimum, maximum, default,
keyboard step, display precision, unit, and a typed field accessor. The
registry provides get, set, clamp, normalize (round to display precision),
reset, is-default, and format by id. The desktop panel renders its rows from
the registry, so labels, ranges, steps, formatting, and double-click reset are
not duplicated in Slint. Ids are persisted by history labels and future
presets, so they are never renamed or reused. A test asserts that every
registered id is unique and round-trips, clamps, and formats.

Adding the next numeric control therefore needs exactly:

1. a field with a neutral default in the appropriate adjustment group;
2. one registry entry;
3. its evaluation in the current process (CPU reference and shader), with
   reference tests.

### Process versions

`image_domain::ProcessVersion` is a closed enum with no `Default`. It travels
inside `EditParameters`, so every `FrameRequest` names the math that must
evaluate it. The renderer and the CPU reference `match` on it exhaustively
under `#[deny(clippy::wildcard_enum_match_arm)]`: adding a process cannot
compile until every evaluation path handles it. `FrameSession::change_edits`
advances the edit revision on any difference, including a process change, and
`DevelopSettings::render_key()` hashes the process together with the
adjustments (but not the schema version, which never affects pixels), so any
future derived-image cache keyed by it cannot serve one process's pixels for
another's.

Add a new process version only when an *existing* stored setting would render
differently: a changed formula, curve, default interpretation, stage order,
color transform, or demosaic/development change that alters output for
unchanged settings. Do not add one for a new control whose neutral value is an
exact no-op, a performance change that preserves the reference within its
documented tolerance, or a pure UI change. When a new process is added:

- keep every older process's evaluation path and its reference tests;
- new and fully reset photos use `ProcessVersion::LATEST`; existing photos
  keep their process until the user explicitly updates it with
  **Photo ▸ Update to Current Process** (`develop.update_process`, #140),
  which keeps every adjustment and is one undo step;
- per-control and per-section resets keep the photo's process;
- copy/paste, presets, and multi-photo sync transfer adjustments only, never a
  process version (`EditDocument::apply_adjustments` enforces this), so a paste
  never silently changes another photo's math.

Processes so far:

| Process | Change |
|---|---|
| 1 | Original: as-shot white balance and camera matrix on unclipped scaled camera RGB |
| 2 | Highlight reconstruction before the camera matrix (`raw_loader::HighlightMode::for_process`): channels near the sensor's white level are blended towards the pixel's brightest white-balanced channel, so clipped areas develop neutral instead of magenta (#54) |
| 3 | Edge-directed, residual-interpolation X-Trans demosaic (`raw_loader::XTransDemosaic::for_process`) instead of nearest-shell interpolation: on the private X-Pro2 report crops, chroma high-frequency noise goes from 1.49× to 0.75× LibRaw's (median) with no maze artefacts. Bayer output is unchanged (#60) |
| 4 | Base tone curve in the final pass (`image_domain::ToneCurve::for_process`), between exposure and the sRGB encoding: a gentle toe, mid grey lifted from 0.18 to 0.34 display-linear (sRGB 118 → 157) with 1.2× mid-tone contrast, a smooth soft-clip shoulder that reaches white only asymptotically, hue-preserving max/min channel mapping, and near-white desaturation towards the brightest channel so very bright coloured light burns out neutral. The develop is process 3's; only the final pass differs (#55) |
| 5 | Lens vignetting correction from the RAF's embedded Fujifilm profile (`raw_loader::VignettingCorrection::for_process`): a scene-linear radial gain in source coordinates, applied in the develop after white balance, highlight reconstruction and the camera matrix, so it is before exposure and the curve. The gain is position-only, so a region develops bit-exactly like the whole frame, and binned draft blocks use the gain at their centre. Files without a usable profile (non-Fujifilm, manual lenses that record a flat profile, implausible values) develop exactly as in process 4 (#78) |
| 6 | Default detail in a keyed spatial stage (`image_domain::SpatialLook::for_process`), between the linear stage and the final pass: light luminance sharpening (unsharp masking of `log2(Y + floor)` with a soft noise threshold and a halo limit, scaling whole pixels so hue is kept) and edge-aware chroma noise reduction (a joint bilateral average of `rgb − Y` guided by log luminance, so luminance is untouched and colour does not bleed across edges) whose radius grows with the capture ISO. Kernels are defined in developed pixels and resampled to each level with variance-matched taps; see [Spatial stage](#spatial-stage-process-6-55). The develop and the final pass are process 5's (#55) |
| 7 | Lens distortion correction from the RAF's embedded Fujifilm profile (`image_domain::LensDistortion`, from `raw_loader::DistortionCorrection::Embedded`): framing warps the developed frame by the lens's own radial distortion while the photo's `profile_corrections` is on (the default), in the same `Warp` as perspective and the manual Distortion slider, scaled so the corrected frame just fills the canvas as the camera's JPEG does. The develop, spatial stage and final pass are process 6's; with profile corrections off, or for files without a usable profile (non-Fujifilm, flat or implausible profiles), the output is process 6's bit for bit. See [Lens profile corrections](#lens-profile-corrections-92) (#92) |
| 8 | As-shot dynamic range (`raw_loader::DynamicRangeCompensation::AsShot`): Fujifilm RAFs shot at DR 200 % or 400 % (by hand or DR Auto) were exposed one or two stops darker to protect highlights; the develop puts that back as a scene-linear baseline gain of 2^1 or 2^2 after the vignetting gain, followed by a hue-preserving highlight roll-off so the protected highlights are not clipped again by the base curve. The spatial stage, final pass and framing are process 7's; DR 100 % photos, other files and RAFs without the tags develop exactly as in process 7. No slider moves: the baseline is the file's. See [As-shot dynamic range](#as-shot-dynamic-range-174) (#174) |
| 9 | Presence detail (`SpatialLook::BASE_V9`, #172 and #152): the spatial stage's coarse band (Texture's σ 4 blur and its window's second moment) runs in its own passes on half-resolution cells; Texture's band is gated by its window's variance against the capture's noise model (Texture ▸ Threshold); Clarity compares a Lee adaptive signal, not the σ 4 blur, with its base (no dark ghost beside thin lines), and its base's cells scale with Clarity ▸ Size. Without Texture and Clarity the stage is process 6's bit for bit; the source (with #174's dynamic range baseline) and framing are process 8's. See [Presence detail](#presence-detail-process-9-172-152) |
| 10 | Manual lens vignetting removal (#189): Lens ▸ Vignetting's Amount, Midpoint, Hardness, Roundness and centre offset become a scene-linear radial gain in the developed (stored, sensor) frame before exposure, on top of process 5's embedded Fujifilm profile gain where there is one. Position-only, applied in the final pass at each pixel's stored point, so no stage re-runs for it and regions and binned levels stay exact. At Amount 0 (the default) process 10 renders process 9's bytes exactly; source, linear, spatial and framing are process 9's. See [Vignetting](#vignetting-process-10-189) |
| 11 | Noise-aware sharpening (`SpatialLook::BASE_V11`, #176): above base ISO the sharpening's edge mask turns on by itself, centred on twice the luminance noise the ISO adds to base ISO's (#172's noise model, `0.015 · √(2^stops − 1)` stops, lowered as `√level_scale` on coarser levels), so flat areas are not sharpened while edges are; Masking takes over where it asks for more. On the ISO 100 fixtures with the model's noise added, default sharpening lifts flat-area noise at most ×1.03 at ISO 400–3200 (process 10: ×1.19–1.62) and keeps 99–100 % of the edges' sharpening. At base ISO (100) or below, and for files without an ISO, process 11 renders process 10's bytes exactly; source, linear, final pass and framing are process 10's. See [Noise-aware sharpening](#noise-aware-sharpening-process-11-176) |
| 12 | Lateral chromatic aberration from the RAF's embedded Fujifilm profile (`raw_loader::ChromaticCorrection::Embedded`, #167): while the photo's Profile corrections is on, red and blue sensor samples are moved onto green's magnification by the lens's recorded per-channel radial scale, on the CFA mosaic before demosaicing (all of it on Bayer, `X_TRANS_GAIN` = 0.65 of it on X-Trans, as measured). The corrected mosaic replaces the decoded one, so every develop, region, tile and binned level reads the same samples. Profile corrections off, or a file without a usable profile (non-Fujifilm, manual lenses' zero profiles, implausible values), renders process 11's bytes exactly; linear, spatial, final pass and framing are process 11's. See [Lateral chromatic aberration](#lateral-chromatic-aberration-process-12-167) |
| 13 | Hue-preserving highlight reconstruction (`raw_loader::HighlightMode::ReconstructHue`, #213): a channel in the highlight roll-off moves towards a floor its unclipped neighbours imply (green: the geometric mean `√(r·b)` of red and blue; red and blue: the smaller of the other two) and only on to the neutral brightest channel as the other two channels clip too, instead of straight to the brightest channel. A bright sky whose green clipped before its blue stays blue instead of turning cyan when Exposure or Highlights are lowered (DSCF1753: 177° → 212°, clear sky 212°); fully clipped pixels are still neutral, and pixels with no channel above 0.9 of the white level develop bit for bit as in process 12, whose lateral chromatic aberration correction it keeps. See [Hue-preserving highlight reconstruction](#hue-preserving-highlight-reconstruction-process-13-213) |
| 14 | DNG rendering for LinearRaw DNGs (`ProcessVersion::applies_dng_rendering`, #284): Apple ProRAW's `ProfileGainTableMap` (local tone mapping, `raw_loader::GainTableMapping::Embedded`) scales each pixel after the lens vignetting gain, with `BaselineExposure` then a plain gain as in the DNG SDK; and, when the photo has no profile chosen, the DNG's embedded camera profile (matrices, HueSatMap, LookTable and `ProfileToneCurve` in place of the base curve) binds like a DCP. On Thomas's iPhone 13 Pro ProRAWs the render tracks Apple's embedded preview (luminance correlation 0.993–0.998 and mean within ±0.1 EV on 8 of 9; process 13: 0.915–0.988, +0.30 to +0.66 EV). Every CFA file, a JPEG XL-compressed frame (#290) and a LinearRaw DNG with neither a map nor an embedded tone curve render process 13's bytes exactly. See [DNG rendering](#dng-rendering-process-14-284) |
| 15 | Scene-linear JPEG XL ProRAW (`raw_loader::JpegXlDecoding::Linear`, #290): a LinearRaw DNG whose tiles are JPEG XL (iPhone 14 Pro and later) is decoded a second time from its XYB samples straight to scene-linear RGB (the opsin inverse scaled by `255 / intensity_target`, then one matrix to the header's primaries), instead of rawler/jxl-oxide's Rec. 2408 tone map to 255 nits, which left mid-tones about 2 EV bright; and, the frame now being linear, process 14's gain map and embedded profile bind for it too. On the CC0 iPhone 15 Pro the render matches Core Image (luminance correlation 0.9995, +0.00 EV; process 14: 0.970, −0.06 EV) and Apple's preview as Core Image does (0.9987, −0.12 EV). Every other file renders process 14's bytes exactly, except that a lossless (non-XYB) JPEG XL frame, whose samples do not change, now takes the gain map and profile too. See [Scene-linear JPEG XL](#scene-linear-jpeg-xl-process-15-290) |
| 16 | CRW ISO (`raw_loader::MakerNoteIso::Fallback`, #288): a Canon CRW, whose EXIF rawler cannot read, is denoised by the ISO its CIFF `ShotInfo` records (the one Info shows) rather than as base ISO, so chroma noise reduction, process 11's automatic edge mask, Texture's noise gate and a user-set sharpening Masking follow its ISO as for every other camera. On 10D CRWs flat-area chroma noise falls 22 % at ISO 200 and 32–62 % at ISO 800–1600. A CRW at ISO 100 and every other file render process 15's bytes exactly. See [CRW ISO](#crw-iso-process-16-288) |

Controls that a later change adds without altering what existing values
mean do not add a process: they apply identically under every process and
their neutral value is an exact no-op. White balance (#59) and the tone and
colour controls (#56) are such controls. Per control:

| Control | Process note |
|---|---|
| Temperature, tint, presets, Auto, eyedropper (#59) | Source calibration, every process. As Shot takes the unchanged develop path, so no process was added |
| Contrast, highlights, shadows, whites, blacks (#56) | Final pass after exposure and before the process's base curve (none in processes 1–3, `BASE_V4` from process 4), every process. Skipped while all controls are 0, so no process was added |
| Vibrance, saturation (#56) | Final pass, same place and rule as the tone controls |
| Colour Grading (#267) | Final pass, on the encoded display values after the Tone Curve and before the post-crop vignette's Paint style; every process. Skipped while every saturation and luminance is 0, so no process was added |
| Camera profile (#254) | Final pass: the matrices and HueSatMap after the lens vignetting gain and before exposure, the LookTable after the tone and colour controls, and the profile's tone curve (when it has one) in place of the process's base curve; every process. Skipped while no profile is chosen (or it is missing for the camera), so no process was added |

So in process 4 or later, a tone control reshapes the scene-linear values the
base curve then maps, and in processes 1–3 the same values go straight to the
clipped sRGB encoding. A later change to any of these formulas for non-zero
values adds a process.

The raw develop is chosen per process through `raw_loader::DevelopOptions`
(`DevelopOptions::for_process`), with `MosaicSource::for_process` and
`RawDeveloper::develop_for_process` as the entry points; the Develop view opens
each photo with its stored process. The convenience entry points
(`MosaicSource::new`, `develop_as_shot`) use the latest process.

Frame geometry is a decoding fact, not part of a process: it decides which
sensor samples form the image, and every process develops the same frame. So
the X-Trans RAF crop fix (#50: the X-Pro2 frame changed from rawler's
5920×4038 active area, which included unexposed rows, to the camera's
6000×4000 recorded area) did not add a process. Interior pixels are
bit-identical, only shifted; only pixels near the old frame edges change.
Crop settings (#61) now reference frame coordinates, normalised to the
oriented frame (see "Crop and rotate" below), so a later frame-geometry
change must come with a migration of those coordinates, whether or not it
also adds a process.

Lens geometric distortion from the same RAF profile is corrected from
process 7 (#92) as a geometry warp, not in the develop: see
[Lens profile corrections](#lens-profile-corrections-92). The develop stays
unwarped (demosaicing a warped mosaic would break the CFA pattern), so no
source, linear or spatial stage key changes and process 7 develops exactly
like process 6.

#### Look stability (#199)

How much a new process may change how photos look depends on the
project's stage. Part of #199; the look-drift tooling is still to come.

- **Until alpha (now).** A process may change the look when that makes the
  rendering better. It stays opt-in per photo through **Update to Current
  Process**.
- **From alpha on:**
  - **Neutral at defaults.** A new process renders photos that use none of
    its new controls identically to the previous process: byte-identical
    where possible, otherwise within a stated tolerance (for example a mean
    ΔE00 below 0.5 and a maximum below 2 on the reference set). Process 10
    at Amount 0 rendering process 9's bytes is the model.
  - **New looks are opt-in.** Improvements that change the look become new
    controls, or new defaults for new imports only, never silent changes
    for existing photos.
  - **No silent changes.** Effects outside the process (LUT handling, the
    final pass, the vignette) may not silently change how existing
    settings render. When their meaning changes, the settings schema
    migrates old values to the old behaviour.
  - **Before/after preview.** Update to Current Process shows a before/after
    preview and lists what changes.
- **Tooling (later, approaching alpha).** A look-drift report renders a
  fixed reference set (K10D, X-Pro2, GFX 50R and XF10, at defaults and with
  typical edits) under the old and the new process and reports ΔE per
  photo. It runs in CI, or in verify-on-studio, for any change that bumps
  the process.

### White balance (#59)

`adjustments.white_balance` is `{ mode, temperature_k, tint }`. The mode is
As Shot (default), Auto, a preset (Daylight, Cloudy, Shade, Tungsten,
Fluorescent, Flash) or Custom. As Shot and Auto are per-photo: they store
neutral numbers and are resolved against the file when it is developed, so
copying them to another photo means that photo's own as-shot or auto balance.
Presets store their rounded temperature and tint and develop like Custom.
Temperature is 2000–15000 K and tint ±150; the Temp/Tint sliders show the
resolved values of the current mode (the As Shot values are the sliders'
reset position), and moving either one switches the mode to Custom.

The model (`image_domain::white_balance`, `raw_loader::CameraWhiteBalance`)
uses published colourimetry only, cited in the technology register:

- A temperature and tint name a chromaticity: the Planckian locus point for
  the temperature in CIE 1960 uv (Krystek's rational approximation), moved
  along the locus normal by `tint / 3000` Duv. Positive tint is greener
  (towards +Duv), so +10 is about 0.0033 Duv.
- A chromaticity becomes multipliers the way the DNG specification's
  camera-neutral works: its XYZ goes through the camera's colour matrix to
  the camera-RGB response of that neutral, and the multipliers are the
  reciprocals, normalised so green matches the as-shot green multiplier.
  That keeps the exposure of a neutral grey the same as As Shot. Responses
  are floored at 2 % of green, so an extreme setting cannot divide by zero.
- The reverse, multipliers → temperature and tint, inverts the same chain and
  finds the nearest locus point (a 1-mired scan, then a golden-section
  refinement), so the
  as-shot temperature and tint shown are exactly what reproduces the camera's
  multipliers within rounding.
- Presets are CIE 15:2004 illuminant chromaticities: Daylight D55, Cloudy
  D65, Shade D75, Tungsten A, Fluorescent F2, and Flash 5500 K on the locus.
- Auto is a shades-of-grey estimate (Finlayson and Trezzi, Minkowski p = 6)
  of the illuminant's camera response over up to 256 × 256 whole CFA periods
  of the mosaic, skipping periods with a sample near clipping and near-black
  ones; it is neutralised like a picked patch and cached per open photo.
  Grey-world estimates fail on scenes dominated by one colour (foliage reads
  as a green illuminant and Auto went magenta on a private garden shot), so
  an estimate outside 2500–10000 K or ±20 tint is moved to the nearest of
  those limits: about the ±0.006 Duv band ANSI C78.377 allows white lamps.
- Only the single D65 colour matrix is used; interpolating between a
  camera's two calibration illuminants by temperature is a follow-up.

White balance is a *source calibration* parameter: custom multipliers replace
the camera's where raw-loader applies them today, before highlight
reconstruction, the camera matrix and lens vignetting, so clipped highlights
reconstruct towards the new neutral. `MosaicSource::white_balance_multipliers`
returns `None` for As Shot, and the develop then takes the unchanged
`develop_region` / `bin` path, so an As Shot photo is byte-identical to
before and no process was added. Otherwise `develop_region_with`,
`bin_with` and `develop_with_white_balance` take the multipliers; a region is
still bit-identical to the same rectangle of the whole frame. The Develop
view's `DevelopKey` and every cache key include the resolved multipliers.

The eyedropper (Pick button or W, Escape cancels, crosshair cursor) samples
the clicked point in the left (or only) pane: a square of developed pixels,
`ceil(2 × screen pixel size)` clamped to 2–32 pixels of radius, is developed
as shot and mapped back to scaled camera RGB; samples near clipping are
skipped (a patch with no usable sample is refused with a status message), and
the mean of the rest becomes the neutral. The result is converted to
temperature and tint, clamped, and committed as one undo step labelled "White
Balance Picker".

### Tone and colour controls (#56)

Contrast, highlights, shadows, whites, blacks, vibrance and saturation are
final-pass controls: `image_domain::ToneAdjustments` evaluates them per pixel
on exposed scene-linear RGB, after exposure and before the base tone curve
and the sRGB encoding, in `display.wgsl`'s `adjust()` on the GPU and in
`ToneAdjustments::apply` on the CPU (`final_pass_rgb8`, so render-core and the
viewport reference too). Both read the same packed uniform
(`ToneAdjustments::uniform`, two `vec4`s appended to the frame and viewport
parameters) and the same constants; `tests/tiled_gpu.rs` checks the GPU
against the CPU reference within one 8-bit code over several settings and
processes. Each control is −100…100 with neutral 0, step 5 in the panel, a
Light (the five tone controls, after Exposure) or Colour section, and
double-click reset; a drag is one undo step.

The model is the project's own, written in stops so that every control is a
smooth, strictly increasing curve (no tone inversion at any setting):

- Intensity is `n = (Y + max) / 2`, the mean of BT.709 luminance and the
  largest channel, and `s = log2(n / 0.18)` its stops from scene mid grey.
  Using luminance alone would leave saturated blues almost untouched by
  highlights and shadows; the largest channel alone would treat a dark
  saturated colour like a bright one.
- Contrast: `s + k·2.5·tanh(s / 2.5)`, `k = 2^(c/100) − 1`. Mid grey is
  fixed, the slope there is 2 at +100 and ½ at −100, and it fades to 1 a few
  stops away, so the ends do not run away.
- Highlights, shadows and whites: `s + A·σ(±(s − centre) / width)` with a
  logistic mask σ. Highlights centre at +1.25 stops (±1.5 stops at ±100),
  shadows at −2 stops with the mask rising towards black (±1.5 stops),
  whites at +2.5 stops (±1 stop), each 0.6 or 0.4 stops wide. Applied as a
  gain `2^(s' − s)`, so chromaticity is kept: −100 highlights pulls bright
  sky down without greying it, +100 shadows lifts dark areas without
  washing them out.
- Blacks moves the black end within 0.02 scene-linear: a positive value adds
  a neutral lift `½·b·0.02·e^(−n/0.02)`, a negative one maps intensity to
  `max(0, n − |b|·0.02·e^(−n/0.02))`, crushing the darkest tones.
- Saturation scales each pixel's distance from its luminance by
  `1 + sat/100`; vibrance multiplies that by `1 + vib/100·(1 − S)²·(1 − ½·skin)`,
  with `S = (max − min) / max`, so it boosts weak colours most and only half
  as much on skin-like hues (R ≥ G ≥ B, G 30–70 % of the way from B to R).
  −100 saturation is greyscale by luminance.

Because they are per-pixel functions with no neighbourhood, the final stage
key carries them (`FinalParams.tone`) and a change only recomposes: no tile
is re-developed at any zoom, and the drag tick's median is within about
1.3 ms of the exposure tick's (see "Durable Develop view" below).

Highlights and shadows are *global* in v0.1: the mask depends on the
pixel's own intensity, so a large bright or dark area is flattened along
with its local contrast at strong settings. A local version is the proposed
follow-up: a mask from an edge-aware, heavily blurred intensity image (for
example a guided filter over the log-intensity of a low-resolution level) as
a spatial-stage input, so the tone shift follows regions rather than pixels.
It needs a spatial key (the process 6 spatial stage now provides one) and a
draft-level equivalent, and it lands as a new process, since it changes what
existing highlights and shadows values render.

### Black & white (#130)

A Black & White treatment converts the photo to grey, mixed per hue, in
the final pass on exposed scene-linear RGB, **before** the tone controls
and the base curve:

```
… exposure → black & white → contrast … saturation → base curve → sRGB
```

So white balance still steers which colours read light or dark, the tone
controls shape the grey image, and vibrance and saturation do nothing to
it. `image_domain::BlackWhite` is the model (`black_white.rs`), carried in
`ToneAdjustments::black_white`; `display.wgsl`'s `black_white()` is its GPU
twin, called before `adjust()` in both final passes, with the eight slider
gains and the switch packed as three more uniform `vec4`s
(`BlackWhite::uniform`), so both evaluate the same constants.

The grey model is the project's own:

- **Neutral plus chromatic.** With `low = min(r, g, b)`, BT.709 luminance
  `Y` and the hexcone hue `h ∈ [0, 6)`, `grey = low + (Y − low) · gain(h)`.
  Only the chromatic part is scaled, so neutral pixels keep their
  luminance whatever the mix, the result is continuous as saturation goes
  to 0, it is linear in the pixel (exact under exposure), and never
  negative. With every slider at 0 it is plain BT.709 luminance.
- **Eight hues.** Red 0, orange 0.214, yellow 1, green 2, aqua 3, blue 4,
  purple 4.214 and magenta 5 on the linear hexcone; orange and purple sit
  at sRGB's half-way colours (display 0.5 is linear 0.214). A slider `s`
  is a gain `2^(4 s / 100)` on that colour's chromatic luminance, ±4 stops
  at ±100.
- **Smooth windows.** Between neighbouring centres `i`, `j` at fraction `t`,
  `gain = ((1 − t) Lᵢ gᵢ + t Lⱼ gⱼ) / ((1 − t) Lᵢ + t Lⱼ)`, with `L` each
  centre's pure-colour luminance: a tent per slider, fading to nothing at
  its neighbours' centres. Because the pure hue is linear within a hexcone
  sector, this reproduces any 3×3 channel mix with weights summing to 1
  exactly at every hue once the sliders hold its log ratios; a smoothstep
  window would miss saturated blues by up to 1.5 stops. A test sweeps the
  hue in 0.01° steps at ±100 for continuity.
- **Filter presets.** A coloured lens filter passes each band by a
  transmittance `T`; with exposure compensation keeping neutrals, the mix
  is `w = L∘T / (L·T)`. Neutral, Red (1, .08, .02), Orange (1, .35, .03),
  Yellow (1, .85, .15), Green (.3, 1, .25) and Blue (.05, .25, 1) are the
  project's own coarse three-band approximations, not measured data;
  `BlackWhiteFilter::mix` holds each as whole slider values, within 0.02
  stop of its channel mix at every hue (pinned by tests). The preset is
  not stored: choosing one sets the eight sliders and turns black & white
  on, and the panel shows whichever preset the sliders match, or Custom.

**UI and commands.** A Black & White heading (between Colour and
Sharpening) holds a checkable Black & White button
(`develop.black_white.enabled`) and a filter menu
(`develop.black_white.filter`); the eight sliders
(`slider.black_white.red` … `magenta`) show while the photo is black and
white, so the panel still fits a 13" screen in colour. Photo ▸ Black &
White toggles it too. They run `develop.black_white {enabled?}` and
`develop.black_white_filter {filter}`, one undo step each; `develop.set`
takes the sliders, and setting one turns black & white on. Off keeps the
mix, so on again restores it. `Section::BlackWhite` copies, pastes and
syncs the switch with the mix. `ui.inspect` reports
`black_white: {enabled, filter}`; `pwl render --black-white red` (or `off`,
`neutral`, …) and `--set black_white.blue=-40` render it.

**Stages.** It is per pixel, so it is in the final stage key only
(`FinalParams.tone`): a filter or slider change re-runs the final pass and
never source, linear or spatial (`develop_view.rs` and the control demo
count the stage runs). No new pass, so no new bench stage. Thumbnails
follow through the render key; render-core applies it in
`final_pass_rgb8`. **Parity:** `tiled_gpu.rs` checks every filter and an
extreme mix over the hue wheel, with and without the base curve, against
the CPU reference within the existing one-code tolerance, and that the
output is grey.

### Colour Mixer and Calibration (#249)

Two colour stages to match Lightroom and VSCO looks, both in the final
pass on exposed scene-linear RGB (linear sRGB primaries, D65), before the
tone controls:

```
… exposure → calibration → black & white | colour mixer → contrast … saturation → base curve → sRGB → LUT → Tone Curve (#248) → Colour Grading (#267)
```

`image_domain::colour_mixer` is the model (`ColourMixer`, `Calibration`,
carried in `ToneAdjustments`); `display.wgsl`'s `calibrate()` and
`colour_mix()` are the GPU twins, fed twelve more uniform `vec4`s
(`colour_uniform`: nine for the mixer, three for calibration) in the
viewport's and the tiled final pass. The maths is the project's own,
from first principles; Lightroom's behaviour was only observed (its
previews against ours on DSCF1577 and DSCF1659, see the PR).

- **Calibration** is a 3×3 matrix: each primary's chroma (the primary
  minus its BT.709 luminance) is turned about the grey axis (Hue, up to
  20°) and scaled (Saturation, 1 ± 0.5), and the matrix keeps every
  pixel's luminance, so neutrals stay neutral. A result with a channel
  below 0 moves towards grey at its luminance instead of being clipped.
  **Shadows Tint** is a green gain (up to ±¼ stop) weighted by the
  Shadows control's tone mask, luminance restored. Calibration runs
  before black & white too, as Lightroom's does.
- **The mixer** has eight bands at the black & white mix's hue centres,
  weighted by a smoothstep between neighbouring centres (C¹, summing to
  one). Hue builds one monotone hue map (cubic Hermite through the moved
  centres, Brodlie tangents, at least 20 % of each gap kept), so hues
  never swap or jump; the pixel keeps its largest and smallest channels
  and its luminance. Saturation scales chroma about luminance, a boost
  rolling off smoothly (`1 + F·(1 − e^(−(f−1)/F))`) before the gamut
  edge so no channel clips (clipping reversed hues at +100). Luminance is
  a gain of up to ±1.5 stops, so chromaticity and hue are unchanged,
  faded in with the pixel's saturation so greys and near-whites stay.
  It is off while black & white is on (the black & white mix replaces it).
- **CPU constants once per render.** `ToneAdjustments::prepare` builds
  calibration's matrix, the mixer's hue map and the controls' constants
  once; `final_pass_rgb8` / `final_pass_at_rgb8` take that
  `PreparedTone`, and a local mask (#198) only swaps the controls'
  (`PreparedTone::with_controls`). Output is bit-identical to the
  per-pixel path (DSCF1577 with #249's preset: CPU final pass 29 s → 24 s
  summed over workers).
- All-neutral values skip both, so default output is bit-identical:
  `pwl render` of DSCF1577 and DSCF1659 at defaults and with Thomas's
  basic values gives byte-identical PNGs on main and this branch.
- **No process bump**: no existing photo changes. Settings schema 20, on
  top of the Tone Curve's 19 (#248): the migrations chain 18 → 19 → 20.
- **Parity:** `tiled_gpu.rs` checks the mixer and calibration over the
  hue wheel at extreme and preset values against the CPU reference within
  the existing tolerance. The image-domain tests check continuity over a
  hue ramp under #249's preset and at ±100, that luminance moves never
  shift hue, that boosts stay in gamut with hue and luminance kept, and
  that out-of-gamut calibration keeps luminance and hue.
- **Desktop.** `apps/desktop/src/colour_mixer.rs` owns the panel's view
  (a band, or one channel for all bands; per session) and the target
  tool: while armed, a drag on the viewport samples the pixel under the
  press (the mask colour pick's readback) and moves each band by
  `0.5 × points × weight / max weight`, as one undo step ("Saturation
  (Target)"). A drag ended early (Esc, another band or view, black &
  white turned on, another photo) drops its preview, so nothing reaches
  the photo or a later undo step. Commands `develop.color_mixer.view`,
  `.target` and `.target_cancel` (Esc), and `ui.inspect`'s `color_mixer` object, drive
  and report it. The mixer is a **Mixer** disclosure on the Colour
  heading (13" fit); Calibration is its own section, last (after
  Effects and the Tone Curve),
  collapsed by default.

### Camera profiles (#254)

A camera profile is the colour rendering Lightroom and Camera Raw start
from: Adobe Standard, the camera-matching ones (Camera PROVIA/STANDARD …)
and third-party packs such as VSCO's. They are DNG camera profiles,
`.dcp` files, and PWL reads them **where they are installed**, never
copying them (`crates/camera-profiles`): the user's and the system's Camera
Raw profile folders and Lightroom Classic's own
(`…/Adobe Lightroom Classic.app/Contents/Resources/CameraProfiles`), or the
folders in `PWL_CAMERA_PROFILE_DIRS` (colon-separated; the control demo
and tests point it at synthetic profiles). Everything follows Adobe's
public DNG specification 1.7.1.0 (chapter 6, "Mapping Camera Color Space
to CIE XYZ Space", and the profile tags), clean room: no other raw
converter's or the DNG SDK's code.

**Reading.** `camera_profiles::parse` reads the file's IFD (TIFF layout
with the magic `0x4352`, "IIRC" or "MMCR"): UniqueCameraModel, ProfileName, CalibrationIlluminant1/2,
ColorMatrix1/2, ForwardMatrix1/2, ProfileHueSatMapDims/Data1/Data2/
Encoding, ProfileLookTableDims/Data/Encoding, ProfileToneCurve,
BaselineExposureOffset, DefaultBlackRender, ProfileEmbedPolicy and
ProfileCopyright, bounded (64 MB a file, a million entries a table, 8192
curve points) and validated (finite, invertible matrices, increasing
curve). Refused, with why: HDR profiles (ProfileDynamicRange 1), four-colour
matrices, a third illuminant. Of the 6708 `.dcp` files on the development
Mac (Lightroom's bundle and the VSCO packs) 6675 load; the other 33 are
HDR or four-colour. The index reads only each file's header and IFD (name
and camera, 1.6 s for all, once, in the background from launch); a
profile's tables are read when a photo uses it, hashed and interned for
the process (`EditParameters` is `Copy`, so it carries an interned
`ProfileChoice` and the final pass an interned `ProfileRef`; capped at
256 MB).

**Choosing.** A photo stores the profile's **name** and the chosen file's
**hash**. Per photo, the file with that hash wins if it is for the photo's
camera (UniqueCameraModel against `camera_model(make, model)`, compared
lower-case and alphanumeric only), else the camera's profile of that name,
else none: the photo renders with PWL's own colour and the panel, the
render key and `ui.inspect` say the profile is **missing**. So a choice
travels by name to other cameras and in presets, as Lightroom's does.
`DevelopSettings::render_key_for(camera)` keys the resolution for the
photo's camera: the resolved file's hash, `missing` or `pending`, so
installing or changing the file is a new key (`render_key()` keys the
choice alone). "Pending" is no lasting identity, so what is kept on disk
never uses it: the developed thumbnails, Survey's previews and the
offline previews key on `resolved_render_key_for(camera)` on their worker
threads (it waits for the resolution, as their render does) or, in the
grid, on `settled_render_key_for(camera)`, which is `None` while pending:
the tile keeps what it showed (else its framed embedded thumbnail) and is
asked for again when resolution settles. The camera comes from the
catalog's make and model (`library_index::photo_camera`). A render whose
profile resolved differently by the time it finished (installed or
removed meanwhile) is shown but not written under the key.

**Never on the UI thread.** The index is read in the background from
launch, and a profile's file is read, hashed and parsed in the background
too: `camera_profiles::try_resolve` (and `try_stage_for`, which the
Develop view binds with) answers only what is known — resolved, missing
or pending — and resolves the rest on a worker thread. The view renders
without the profile while it is pending; when the background settles
(`camera_profiles::settled` moves) the app binds the visible views again
(the open photo and the compare companion, #57; a parked view binds when
it is shown), redraws, and asks the grid and Survey again. Every 10 s the
app checks the profile folders (`camera_profiles::refresh`: a `stat` of
each folder read and of each profile file in use, in the background) and
reads them again only when one changed, the old index answering
meanwhile; then every choice resolved so far is resolved again in place,
so installing, removing or replacing a profile (a Lightroom update) takes
effect without a restart. A loaded file is reused only while its size and
modification time are unchanged. Exports and the CLI resolve on their own worker threads and may
wait.

**Where it sits.** PWL develops white-balanced camera RGB to linear Rec.
709 (D65) through its own camera matrix `M` (`raw_loader`, from the
camera's colour matrix). The profile replaces that colour rendering in the
final pass, so the cached source, linear and spatial stages are shared
with and without one:

```
lens vignetting → profile: M⁻¹ → forward matrix (or colour matrix + Bradford) → ProPhoto → HueSatMap → Rec. 709, × 2^BaselineExposureOffset
  → exposure → masks / vignette → calibration → black & white | colour mixer → tone controls
  → profile: LookTable (ProPhoto) → ProfileToneCurve, else the base curve → sRGB → LUT → Tone Curve (#248) → Colour Grading (#267)
```

1. **Matrices**, before exposure: the working pixel is taken back to
   white-balanced camera RGB (`M⁻¹`), through the forward matrix
   interpolated for the photo's white balance to XYZ D50 (or, without
   forward matrices, the inverse colour matrix and a linear Bradford
   adaptation to D50) and on to linear ProPhoto RGB: one 3×3 matrix
   (`ProfileStage::input`), rows normalised so a neutral stays neutral.
   The weight between the two calibrations is the spec's: the neutral's
   xy found by iterating colour matrix → XYZ → xy → correlated colour
   temperature, linear in inverse temperature between the illuminants.
2. **HueSatMap** in ProPhoto, the two tables blended by the same weight,
   trilinear in hexcone HSV (hue wrapping). When ProfileHueSatMapEncoding
   (or ProfileLookTableEncoding) is 1 and the table has value divisions,
   V is sRGB-encoded for the index **and the table's value scale applies
   to the encoded V**, decoded after (`decode(encode(V) · scale)`, the
   curve continued above 1), as the spec says; a 2.5D table scales the
   linear V. Back to Rec. 709 (linear
   Bradford D50 → D65), times 2^BaselineExposureOffset. Scene values above
   1 are kept (V is clamped for the lookup only), so highlight headroom
   survives for the tone controls and the curve.
3. **LookTable** after exposure and the tone and colour controls, where
   the spec puts it ("after any exposure compensation … but before any
   tone curve"), in ProPhoto.
4. **ProfileToneCurve**, when the profile has one, replaces the process's
   base curve (#55), applied the same hue-preserving way (largest and
   smallest channel, the middle one following) in ProPhoto. Without one
   (Adobe Standard has none) the base curve stays: it plays the part of a
   converter's default curve, which the spec does not define.

Range masks (#198) read the exposed pixel **before** the profile, in the
final pass as in the spatial stage (`RangeScene`, which has no profile)
and as the colour range eyedropper samples, so a local Texture or Clarity
and the mask's other edits select the same pixels; the profile only
recolours what they select. The LUT's log inputs (#81) see
the profiled, adjusted pixel. The CPU reference (`viewport-renderer`
`reference.rs`, `image_domain::ProfileStage`) and the GPU
(`profile.wgsl`; the tables in one RGBA32F texture, 1024 texels wide, the
constants in eight `vec4`s) are twins; `tiled_gpu.rs` checks them on a
synthetic profile with a tone curve and two maps, without a curve and one
map, with a curve and no maps, and without a curve and one 3D sRGB-encoded
map whose value scale differs from 1, at several exposures and with a LUT.
No profile is bit-identical to before (no process bump, schema 21).

**Measured** (private, `~/Desktop/pwl-quality-check/p254`): a separate
implementation of steps 1–2 written from the spec reproduces
`ProfileStage::scene` to four decimals on the GFX 50R's Adobe Standard.
Against Lightroom's previews of DSCF1659 and DSCF1577 (Thomas's settings
and VSCO preset, Adobe Standard, L*-matched) ΔE00 moves from 5.90 to 5.93
and 9.07 to 9.37: Adobe Standard's scene colour is close to PWL's own, and
the remaining gap is Lightroom's own default tone curve and process.

**Lightroom and presets.** `CameraProfile` maps to the Profile section by
name (#252's shared mapping): Mapped when a profile of that name is
installed, Approximated (with a note) when not. "Embedded" and the legacy
"ACR x.y" names are skipped (no `.dcp`); `Look` (Adobe Color and other
creative `.xmp` profiles) is reported as the missing tool "Creative
profiles (Look)". A preset's profile applies at any Amount above 0 (a
choice, not a value to blend).

**Front doors.** The Develop panel's **Profile** section (last, after
Calibration, where Lightroom 6's Camera Calibration panel held the
profile, so the 13-inch panel keeps its fit; collapsed by default, its
heading names the photo's profile) lists
"None" and the camera's profiles, Adobe Standard first, then the
camera-matching ones, then the rest (a DNG whose process renders the
profile it embeds lists "Embedded (<name>)" first, #284 and #293); `develop.profile.set {name | path}`
and `ui.inspect`'s `profile` and `camera_profiles` drive and report it.
`pwl render|export --profile NAME|FILE.dcp|embedded|none|off` (`off` is
`none`, the explicit *None*, #293) and `--camera-profiles DIRS` do the
same from the CLI (a file without a ProfileName is named by
its file name), and warn for each photo whose camera has none of it.

**Not yet.** `.xmp` camera and creative profiles (Lightroom's newer
camera-matching profiles for many Fujifilm bodies are only `.xmp`), HDR
profiles, the third illuminant.

### LUTs (#81)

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

**Import, not reference.** `develop.lut.import` copies the file into the
catalog's LUT library, `<catalog>.luts/<sha256>.cube` next to the catalog
(`develop_settings::luts`), with `luts.json` naming each (its file name
without `.cube`; a re-import keeps the first name). The settings store the hash, so moving or
deleting the original breaks nothing, and importing the same file twice
is one LUT. Tables are parsed once and interned for the process
(`&'static Lut3d`, at most 256 MiB, as `EditParameters` is `Copy`); a
missing file is remembered for 2 s before it is looked for again. If the
library file is missing, the photo renders **without** the LUT, keeps the
reference, its collapsed heading reads "Missing" and the section says
the file is missing and to import the same file again; it re-applies
when the file is back. The render key carries the missing flag, so thumbnails redraw
when the file is back. No LUT is bundled or committed: tests and the
control demo generate theirs.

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

**UI and commands.** A LUT heading after Black & White, collapsed by
default (so the panel still fits a 13" screen; a collapsed heading shows
the LUT's name or "Missing"), holds the LUT menu (`develop.lut.choice`:
None and the imported LUTs), an Import… button (`develop.lut.import`, a
file dialog), and with a LUT the Input menu (`develop.lut.input`) and the
Strength slider (`slider.lut.strength`). `develop.lut.import {path?}`
imports and applies (without `path`, the dialog); `develop.lut.set {id,
strength?, input?}` chooses one by id, a unique id prefix of six or more
characters or a unique name (`id: null` or `"none"` clears it); choosing
another LUT keeps the strength. Each is one undo step, and a Strength drag
is one too; `develop.set {"lut.strength": N}` works with a LUT.
`Section::Lut` (ticked by default) copies, pastes and syncs the LUT;
Reset All and the section's reset clear it. `ui.inspect` reports `lut:
{id, name, strength, input, missing}` (or null) and `luts`, the imported
list. `pwl render --lut FILE.cube [--lut-input f_log2] --set
lut.strength=60` renders one without importing it.

**Stages.** It is per pixel, so it is in the final stage key only
(`FinalParams.lut`): choosing, weakening or changing the input re-runs the
final pass, never source, linear, spatial or spots (`develop_view.rs` and
the control demo count the runs). `lut_strength_drag_frame` benches a
Strength drag on F-Log2, with `plain_ms`/`lut_ms` exposure ticks without
and with a LUT.

### Tone Curve (#248)

Lightroom's Tone Curve, so a Lightroom or VSCO preset's curves can be typed
in as they are: a parametric curve (four region amounts and three splits),
a master point curve ("RGB") and a point curve per channel.
`image_domain::curves` is the model and `develop_settings::tone_curve` the
section; the desktop editor is `apps/desktop/src/tone_curve.rs` with
`ui/tone-curve.slint`.

**Where it applies.** On the finished, encoded display pixel (sRGB code
values in 0…1): after the base tone curve, the sRGB encoding and the LUT
(#81), before the post-crop vignette's Paint style and the mask overlay.
That is what the histogram shows, so a point drawn over the histogram
moves exactly those tones, as in Lightroom, and Lightroom's numbers (0–255
code values) mean the same here. Per channel `c` the composition is
`channel_c(point(parametric(v)))`. The master curve applies to each
channel alike, not hue-preserving, as Lightroom's point curve does: an S
curve adds saturation, and a matched preset needs that.

**Shapes.** The parametric curve is a monotone cubic (Fritsch–Carlson with
Brodlie's weighted harmonic mean) through black, one knot at the centre of
each region and white; a region's amount moves its knot by up to half the
region's width, so at ±100 it reaches the region's edge and no amount can
invert tones. This is our own construction, matched to Lightroom by eye
and by the measurements below, not a copy of Adobe's. Point curves are
natural cubic splines through 2…16 points, flat beyond the end points and
clamped to 0…1.

**Rendering.** The splines are never evaluated per pixel:
`ToneCurves::table` samples the composed curve of each channel (and the
master composite, for the editor) at 257 evenly spaced inputs, and
`CurveTable::apply` interpolates linearly. The GPU gets the same table in
the frame uniform (`tone_curves` in `tiled.wgsl`, 257 × 4 floats) and the
CPU twin (`viewport_renderer::reference::display_rgb`, so `render-core`'s
export and `pwl render`) applies the same samples; `tiled_gpu.rs` holds
the two within one code value. The table is per pixel, so it is in the
final stage key only: a curve change re-runs the final pass, never
source, linear, spatial or spots (`develop_view.rs` and the control demo
count the runs). Curves at their identity are skipped altogether, so a
photo without a curve renders byte for byte as before under every
process: there is no process bump, only schema 19.

**Settings and commands.** The four amounts are registry controls
(`tone_curve.highlights`, `.lights`, `.darks`, `.shadows`; keyboard step
5), so `develop.set`, sliders, presets and Copy Settings treat them like
any control; the splits and points are the section's structured values.
`develop.tone_curve.points {channel, points}` sets a point curve
(`"X:Y,X:Y,…"` with 2 to 16 points, or `"off"`; more are refused rather
than cut), `develop.tone_curve.splits {shadows?,
midtones?, highlights?}` the splits, `develop.tone_curve.reset
{channel?}` one curve or all, `develop.tone_curve.channel {channel}` the
editor's tab, and `develop.tone_curve.target {armed?}` /
`.target_cancel` the target tool; each edit is one undo step. `ui.inspect`
reports `tone_curve: {channel, targeting, edited, summary, splits,
points, shown_points, active, marker}`. `pwl render --curve
rgb=0:0,34:40,255:255 --curve red=… --curve-splits 20,42,72 --set
tone_curve.shadows=-20` renders one.

**Editor.** A channel row (Parametric, RGB, R, G, B and the target
button), the plot (150 px) over the dimmed histogram and, under the
parametric curve, the split handles and its four slider rows. Rust keeps
the curves and turns presses (in curve units, with the grab tolerance) into
previews and one commit per gesture. The section is last in the panel and
collapsed by default: its heading costs a row, and above Effects it would
push Effects' heading below a 13" screen's filmstrip with the histogram
collapsed.

**Target adjustment.** `DevelopSession::pick_tone` reads the display
values entering the curve over the white balance eyedropper's patch
(about four screen pixels across): the developed patch's mean through
white balance, the matrix, exposure, the tone controls, the base curve
and the LUT; spatial and local edits are left out, so it is the area's
tone rather than one pixel's. The
tool takes the region (parametric) or point (within 4 units; otherwise one
is added on the curve) where that tone enters the shown curve: the
Rec. 709 luma of the encoded values for the parametric curve, the luma
after the parametric curve for RGB, and the channel's own value after the
parametric and RGB curves for R, G and B. A vertical drag moves it by half
a curve unit per physical pixel; the input stays fixed, and a point stays
within the plot (dragging a point off is the plot's way to remove it, not
the tool's). Lightroom's shortcut for it needs Alt, so it has none here
(Danish keyboard); Esc ends it and it and the white balance eyedropper end
each other.

**Measured against Lightroom.** Two test RAFs with a made-up preset's
curves, rendered by `pwl render` and compared with Lightroom's own
previews: the curve takes most of the way. With matching Basic values too,
DSCF1659's mean CIEDE2000 falls from 10.5 without the curve to 8.2 with
it (6.5 with exposure matched), and DSCF1577's histogram intersection
rises from 0.80 to 0.90 at matched exposure. The gap left is the HSL and
calibration of #249, the Adobe Standard profile and how Lightroom's Basic
sliders differ from ours. The images are private.

### Colour Grading (#267)

Lightroom's Colour Grading (and the split toning it replaced), so a
Lightroom or VSCO preset's tints can be typed in and imported: four
ranges, **Shadows**, **Midtones**, **Highlights** and **Global**, each
with Hue (0…360°), Saturation (0…100) and Luminance (−100…100), plus
**Blending** (0…100, default 50) and **Balance** (−100…100). The maths
is the project's own (`image_domain::colour_grading`, module doc);
Lightroom's behaviour was only observed, through its previews.

```
… Tone Curve (#248) → Colour Grading → post-crop vignette (Paint style) → film grain (#265)
```

It runs in the final pass on the encoded display values, after the Tone
Curve, so a grade sees the photo's finished tones and a change re-runs
only the per-pixel final pass. In OKLab:

- **Tonal position.** The pixel's OKLab lightness is remapped piecewise
  linearly so that the pivot lands on 0.5: mid-grey's lightness (0.6),
  lowered by up to 0.3 at Balance +100 (more of the photo counts as
  highlights) and raised at −100.
- **Masks.** Highlights weigh a smoothstep across the pivot whose half
  width grows with Blending (0.05 → 0.5), Shadows the rest, so the two
  sum to 1. Midtones weigh a bell around the pivot (half width 0.15 →
  0.5). Global weighs 1.
- **Tint.** A range's hue is the OKLab hue of the fully saturated sRGB
  colour at that HSV hue, so the slider's hue track and the result
  agree; Saturation 100 adds 0.08 of OKLab chroma that way. The weighted
  tints are summed and faded out towards black (over 0.45 of lightness)
  and white (0.1), so blacks and whites stay neutral.
- **Luminance** moves lightness by up to 0.12 at ±100, weighted the same
  way and shaped by `4·L·(1 − L)` so black and white stay put.

`tiled.wgsl`'s `grade()` is the GPU twin, fed by four uniform `vec4`s
that `PreparedGrading` builds once per render (each range's tint and
lightness step, the pivot and widths). All saturations and luminances at
0 skip the stage, so default output is bit-identical. It applies in black
& white too (split-toned black and white is its classic use).

- **No process bump**, settings schema 23 (on #265's grain, 22).
- **Parity:** `tiled_gpu.rs` grades the hue wheel (a split tone, a
  three-way grade at extremes, and Blending 0) at three exposures, with
  and without the Tone Curve, against the CPU reference within one code.
  The image-domain tests check the identity, that hue directions follow
  the wheel, that each range tints its own tones, that Shadows and
  Highlights sum to one and Balance moves the split, that black and white
  keep their ends, Luminance, and smoothness over a lightness ramp.
- **Presets.** The section is its own preset part ("Grading"). The
  Amount blends Saturation, Luminance, Blending and Balance linearly and
  a hue along the shorter arc when both ends tint (saturation above 0);
  otherwise the hue of the end that tints, so fading in a tint never
  sweeps through other hues.
- **Desktop.** One section after the Tone Curve (Lightroom's order, and
  above Calibration so its heading fits a 13" screen), collapsed by
  default; the heading's note names the ranges that tint
  ("Shadows, Highlights"). A row of four range buttons, each with a dot
  while its range grades, shows one range's Hue, Saturation and
  Luminance at a time (per session), then Blending and Balance; Hue
  sliders show a hue track. Colour wheels are a follow-up once the UI
  rollout (#264) has restyled the sliders. The command
  `develop.color_grading.view` {view} and `ui.inspect`'s
  `color_grading` object ({view, changed}) drive and report it.
- **CLI.** `pwl render --grade RANGE=HUE,SAT[,LUM]` (RANGE shadows,
  midtones, highlights or global; repeatable); Blending and Balance with
  `--set color_grading.blending=…`.

**Measured against Lightroom.** On two virtual copies in Thomas's catalog
that differ from their masters by a grade (and white balance), the
predicted Lightroom render (its master plus our grade's change) falls
from a mean CIEDE2000 of 3.35 and 2.61 without the grade to 2.21 and 1.57
with it; that measurement set the chroma (0.08) and the dark fade (0.45).
Directly against Lightroom's previews, the grade closes 14–16 % of the
remaining error on those photos. The images are private.

### Edit history

An interaction is one undo step. While a slider is dragged (or an arrow key is
held), the live settings change and render through the existing revisioned
exact-current admission path, but nothing is recorded. Releasing commits one
entry holding the complete settings snapshot before and after; a reset,
undo-able process update, or paste is likewise exactly one entry, and a
release with no net change records nothing. Undo restores the `before`
snapshot exactly and redo the `after` snapshot; a new commit after undo drops
the redo branch. History is bounded (default 100 entries per photo, oldest
evicted) with a cursor and monotonically increasing sequence numbers, and is
persisted with the settings so it survives restart. Snapshots rather than
deltas keep undo exact for any future control without per-control inverse
logic; the history stores only small settings documents, never pixels.

`EditDocument` is the Slint-free state machine for this policy. The desktop
app uses it through `apps/desktop/src/edits.rs`, maps Cmd-Z / Shift-Cmd-Z
(Ctrl on other platforms) and the Edit menu to undo/redo, and treats a failure
to save as a visible, non-fatal warning.

The crop tool (#61) follows the same rule: every drag, preset and straighten
change while it is open is a preview, and closing it commits one "Crop"
step (`EditDocument::preview_geometry` and `commit`); Esc drops the
preview. The straighten ruler (#120) and guided perspective (#129) are
such changes too: a line drawn and released (or guides drawn and
adjusted), Done, is one step, and undo straight after takes it back. Rotate Left/Right and Flip Horizontal are one step each.
So are Vertical, Horizontal, Distortion and Profile corrections
changed while the tool is open (#170): they preview into the session,
Done commits them with the crop and Esc takes them back (see
[Perspective and lens distortion](#perspective-and-lens-distortion-121)).

### Copying, pasting and syncing settings (#58)

A transfer is a `SettingsTransfer`: a snapshot of the source photo's
adjustments plus the registry sections chosen to carry. The groups in the
copy and sync checklist are the registry's `Section`s, so a new section
shows up without UI work. `Section::copy` moves every registry control of
the section through its setter, then an exhaustive match copies the
section's structured values (Crop & Rotate copies `geometry`, normalised to
the oriented frame, so it means the same framing on any photo). A section
that adds structured state must add its arm there, or the build fails; for
example white balance copies its mode, so As Shot and Auto resolve per
target photo and Custom copies its values, while Light and Colour (#56)
hold only registry controls and have empty arms. Crop & Rotate and Spot
Removal (#131) are unticked by default (`Section::copied_by_default`): one
is per-photo composition, the other retouches what one frame shows. Ticked,
Spot Removal replaces the target's spots with the source's, which land on
the same sensor pixels (they are kept in the stored frame), so dust healed
on one frame of a shoot is healed on the rest whatever their orientation,
crop or warp. LUT (#81) is ticked: a look travels, like a profile; it
copies the LUT's id, name, input and strength (or its absence). The
checklist choice is remembered
for the session.

Pasting builds the target's new adjustments with `SettingsTransfer::apply_to`
and commits them through `apply_adjustments`, so **the target keeps its own
process version**: a transfer never moves a photo to another process, and
the values are interpreted under the target's process. A target whose
settings would not change records nothing.

Guided perspective's guides (#136) never travel: they describe what one
photo shows, so copy, paste, sync and presets carry only the values they
solved (Vertical, Horizontal and the straighten angle, with Crop & Rotate).
`transfer::guides_after` decides what the target keeps: its own guides,
unless the paste changes the framing values they were solved into
(Vertical, Horizontal, straighten, distortion, quarter turns or flip; a
crop alone does not), in which case they no longer match and are dropped
in the same step.

- **Paste** in Develop applies to the open photo as one step of its own
  history. In the Library it applies to the selection.
- **Sync** applies the current photo's settings (the Library's current
  photo, or the one open in Develop) to the rest of the Library selection.
- **Reset All (#118)** (`develop.reset_all`, Shift-Cmd-R) commits
  `DevelopSettings::default()` whole (`EditDocument::reset_all`), so every
  section, including fields added later, returns to a never-edited photo's
  values under `ProcessVersion::LATEST` and renders byte for byte like one.
  It is one step of the open photo's history, or a grouped Library step on
  the selection like a paste; the history is kept, so undo restores.
- **Reset Geometry (#169)** (`develop.reset_geometry`, Photo menu
  "Reset Geometry", "Reset Geometry of Selection" in the Library, and the
  crop panel's Crop heading; no shortcut, Shift-Cmd-R being Reset All) returns the
  framing to as shot and keeps everything else
  (`EditDocument::reset_geometry`, `Geometry::reset_keeping_orientation`):
  the crop (back to `None`, the default crop) and its aspect, straighten
  (and so the ruler's line), the guided-perspective guides, Vertical,
  Horizontal and Distortion go, and Profile corrections is on
  again (Lens ▸ Vignetting stays: it is tone, not geometry, #189); the quarter turns and the flip stay, as do tone, colour, detail,
  black & white, the LUT and the spots. It is one "Reset Geometry" step,
  or one grouped Library step "Reset Geometry (N Photos)" over the
  selection that skips photos already as shot. In the crop tool, the
  Crop heading has **Reset Crop** (the crop and straighten only, keeping
  Transform and Lens, as Reset was) and **Reset Geometry**; both are part
  of the session (Done commits one "Crop" step, Esc takes them back). The
  Transform and Lens section resets stay per-section.
- **Update to Current Process (#140)** (`develop.update_process`, Photo
  menu, no shortcut) moves the photo to `ProcessVersion::LATEST` and keeps
  its adjustments exactly (`EditDocument::update_to_latest_process`, history
  label "Update Process"). In the Library it applies to every selected photo
  on an older process, as a grouped step like a paste ("Update Process
  (N Photos)"); it is disabled when no target is on an older process. The
  look changes with the processes it crosses (3: X-Trans demosaic, 4: base
  tone curve, 5: RAF vignetting, 6: default sharpening and chroma noise
  reduction), which is why it is never automatic. Controls the photo's
  process does not run are greyed out (`ControlSpec::applies_to`); their
  section heading then says "Needs process N" (`ControlSpec::minimum_process`)
  with an Update button (`develop.update_process`) that runs the command, and
  the Develop title shows "Process N" ("Process 2 of 6" when older).
  `ui.inspect` reports `process_version` (the open photo's in Develop, the
  grid's current photo's in the Library) and `latest_process`.
- **Grouped undo (#26).** A Library paste, sync, reset or process update is one transaction in the
  catalog (`EditCatalog::apply_group`): every changed photo gets one entry in
  its own persisted history, and the members (photo and entry sequence
  number) are one step on the Library's session undo stack, which it shares
  with culling. Undoing that step (`undo_group`) is again one transaction and
  undoes each member only while that entry is still at the top of the
  photo's history; a photo edited since is skipped and keeps its newer edit,
  and redo works the same way. If any photo is missing, the whole group rolls
  back. Because each photo has the step in its own history, a photo can still
  undo it in Develop after a relaunch, when the session stack is gone. A
  photo open in Develop is reloaded from the catalog after a group step
  changes it.

**Before** (`EditDocument::before`) is the photo's default adjustments under
its own committed process version: what the photo looks like with no edits,
developed the same way. It keeps the live geometry, so the framing does not
jump while toggling. Showing it records nothing, and any edit, opening the
crop tool, or opening another photo returns to *after*. A side-by-side
before/after split is not implemented yet.

### Presets (#188)

A **preset** is a named, partial set of develop settings, applied in one
step and then edited like any other settings
(`develop_settings::presets`, design in
[docs/design/presets.md](design/presets.md)). Step 1 is the model, the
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
  LUT (id, name, input), the vignette's style, the crop, the profile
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
White, LUT, Detail and Effects; not: White Balance, Exposure, Lens,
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
sequence number, since the catalog treats saved steps as immutable;
Amount 0 removes it), and the label gains the Amount ("Apply Preset
‘Punch’ 50 %"). After undo, another edit, or another photo, the Amount
is fixed.

**Storage.** Presets are per user, not per catalog:
`~/Library/Application Support/Photo Workflow Lab/Presets/<group>/<name>.json`
(the default catalog's folder, also when `--catalog` names another), one
level of group folders; files directly in `Presets` are the group "". New
presets go to "My Looks". Names compare case-insensitively within a group;
saving over a name needs `replace`, and names that map to the same file
name get " 2". Import picks the next free name ("Look 2"). Unreadable
files are listed with their error and can be deleted but not renamed or
exported. `--presets-root DIR` uses `DIR/Presets` and `DIR/Preset LUTs`
instead; the tests and `--commands` have no presets folder until one is
set, so they never touch the user's.

**The LUT shelf.** A preset refers to its LUT by hash, like a photo. Saving
a preset copies the LUT from the catalog's library onto the presets' own
shelf, `Preset LUTs` beside `Presets` (a LUT library folder with its
`luts.json`). Applying a preset whose LUT the catalog lacks copies it from
the shelf into the catalog's library first (`luts::copy_lut`, checking the
hash), so a preset made in one catalog works in another. A LUT on neither
is reported ("LUT “X” missing, so the rest was applied") and the rest of
the preset applies.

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
presets; which groups are closed is kept in the catalog's layout file as
`presets.collapsed=A/B` (`develop.preset.group`). Rust owns the state
(`PresetState`): it publishes the rows when the presets, the filter, the
highlight or a group change, updating the model in place so a row's hover
and rename survive, and the Amount row and the collapsed heading's note
with every other edit. Every gesture runs a command: `develop.preset.focus`,
`filter` (`text`), `highlight` (`delta` or `name`), `preview` (`name`, or
none to end), `new` (the Save dialog), `update`, `duplicate` and `reveal`;
the dialog's Move, Update and Delete confirm before running `rename`,
`update` and `delete`.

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
previews from there, and applying imports it into the catalog as before.
Dragging the Amount previews `PresetApplication::preview_amount` and the
release commits `develop.preset.amount`, amending the same step.
`ui.inspect`'s `presets.panel` reports the section: expanded, filter,
rows (with each preset's summary, such as "Tone, Colour +4", and any status or warning), highlight, preview, Amount, heading note,
closed groups, the Apply Preset menu and the dialog.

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
- Process 2010 fields without a 2012 one, local corrections, Defringe's
  hue ranges (another scale) and `Incremental*` (JPEG only) are skipped
  with why.

**Missing tools** are reported, not built: creative profiles (`Look`;
`CameraProfile` maps to the Profile section since #254, see [Camera
profiles](#camera-profiles-254)), dehaze, noise reduction, auto
tone and manual chromatic aberration. The review and the CLI's report
count the presets that use each, which is how the next tools for #175
are chosen.

**Partial presets.** A converted preset holds exactly the fields the
Lightroom preset held (`Preset::from_parts`): its controls by id, its
parts (white balance, black & white, vignette style, tone curve), and
nothing else, as PWL presets already are.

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
import**. Applying writes through `PresetStore` and returns what it wrote
(`Written`: path, name and bytes), which `remove_written`/`restore_written` use
for undo and redo: undo removes only files still byte-identical to what
was written, and redo never overwrites. A name taken between the dry run
and the import is numbered on rather than stopping the batch.

**In the app.** `preset_import.open {path?, group?}` (a picker without
`path`) reads and plans synchronously (about 1.4 s for a pack of ~3 800
presets in release) and opens the review, a dialog like the Lightroom
import's: counts, the groups (a pack opens with its presets, a preset
with its fields: name, value, outcome, PWL control or why), the missing
tools and **Into group**. `preset_import.group {group}`,
`preset_import.toggle {row}`, `preset_import.import` and
`preset_import.close` drive it; `ui.inspect`'s `presets.import` reports
it. Importing is one Library step (`LibraryStep::PresetImport`), so the
Library's undo (Photo ▸ Undo, Cmd-Z in the Library) removes the presets
again from any view.

**Licensing.** Third-party presets (VSCO's and others') are never
committed, nor any value copied or derived from them; the tests and the
control demo use synthetic presets written for this project
(`crates/preset-import/tests/fixtures`). Field names are learnt from
presets on the maintainer's machine, read as copies, and Adobe's public
XMP namespace; see the technology register.

## Derived images and live rendering

Thumbnail, quick-preview, live-develop, and export artifacts have different
responsibilities:

- thumbnails are small display-referred cache entries for grid browsing;
- quick previews provide immediate single-image display from an embedded or
  cached image;
- live-develop sources are transient, versioned scene-linear data used for
  current edits and zoom;
- exports freshly evaluate the original and current parameters at final
  resolution and quality.

Original files and nondestructive edit parameters remain authoritative. Every
derived artifact must identify its source fingerprint, edit revision,
dimensions or resolution level, color/pipeline version, and encoding version.
Cache storage and catalog records belong behind a project-owned boundary so
encoded files, SQLite BLOBs, or packed stores can be compared without changing
application policy.

The current whole-image RGB-f32 and retained RGBA32F implementation proves one
correct rendering path. It is not the final full-resolution memory strategy.
Fit views should use a suitable resolution level; 100% views should request
full-resolution visible tiles with operation-specific neighbor margins; export
should evaluate the complete image. Preview and export share edit parameters
and stage definitions but can use distinct resolution and quality policies.

The disposable tiled Develop spike now validates that downstream model in
isolation. View centers remain in level-0 source coordinates; level selection
matches physical screen density; stable spatial tiles carry checked half-open
core/expanded rectangles and an explicit level-pixel neighbor radius; fixed
workers, queues, result channels, and byte-bounded CPU/GPU LRUs prioritize
visible tiles and reject non-exact frame/view generations. Small RGBA32F tile
textures compose into immutable viewport-sized Slint images, so level-0 100%
view does not require a full-resolution GPU texture. A lazy generated 100.7 MP
source proves the navigation/display memory bound.

Interactive presentation is layered after a complete backing exists. Incomplete
generations remain offscreen; each newly complete submitted generation may
advance the transformed exact viewport during sustained input, even when a newer
desired view is pending. Zero missing visible tiles with no newer desired input
marks final settle. This avoids checkerboard/map-load arrival without mutating a
texture Slint may still sample.

Input response uses a retained viewport-sized full-image backing preview beneath
the last exact tiled viewport. Click, slider, mouse-drag, and trackpad input
transform both immediately around the interaction anchor: retained exact pixels
remain sharp, while the backing covers only newly exposed regions. The current
exact generation refines asynchronously and advances the exact layer when complete. The
backing is display-only, never a full-resolution texture, processing source, or
authoritative cache artifact. This layered two-rate contract is the intended
product direction: frame-rate interaction from retained display surfaces, then
exact screen-density tiles.

Exact refinement is input-coalesced and GPU-asynchronous: rapid click, slider,
mouse-drag, and trackpad events update the proxy immediately, while tile
generations are submitted at a controlled cadence and CPU results are admitted
one GPU-sized upload batch at a time. Every tile samples from one global
source-to-screen equation; tile bounds only clip ownership, avoiding
fractional-zoom edge distortion. One viewport composition may be in flight; a
nonblocking device poll dispatches completion before another submission, keeping
driver work bounded without stalling interaction.

That spike deliberately does not promote a durable tile architecture.
At the time, `raw-loader` supplied only a complete `WorkingLinearRgb`: rawler 0.7.2 has
no RAF/PEF reduced-resolution or region decode parameter, materializes the whole
mosaic, and clones/scales/demosaics whole-frame data. Private 51 and 24 MP RAF
cases drove whole-process peak RSS to approximately 2.09 and 1.02 GB despite
bounded post-preparation tile caches. A later RAW capability must discover
levels without full development, return deterministic scene-linear requested
regions plus stage-specific margins/exact cores, cancel during decode/demosaic,
and document concurrent memory proportional to regions/workers. Do not infer
scalable RAW memory from the validated tiled GPU delivery boundary.

The follow-up isolated `spikes/raw-region/` experiment now establishes a
plausible upstream replacement shape. LibRaw 0.22.2 discovers full/half output
sizes without unpack, retains one complete format mosaic, and applies `cropbox`
before its processing image and demosaic. Project-owned checked regions, CFA
alignment/halos, exact core trimming, f32 as-shot calibration, source/pipeline/
frame identity, cancellation, and memory ownership sit outside the native
boundary. On the same reviewed 51 MP GFX fixture, whole-process peak RSS fell
from 2,078,916,608 bytes through rawler's whole-frame path to 258,211,840 bytes
through the region harness; a 1024-square core followed 636.109 ms prepare in
12.909 ms, and repeated pan-like cores took about 1 ms. Preparation includes
before/after source-byte hashing to reject path changes across LibRaw's opens.

This is a **continue**, not promotion or immediate backend replacement.
Full-resolution cores are bit-deterministic and seam-exact and retain negative/
greater-than-one scene-linear values. LibRaw's native half-size path is not
viable as-is: repeated X-Trans requests differ by up to 0.127783, while GFX
misses the proposed cross-level p99 consistency bound (0.109510 versus 0.05).
Both reviewed compressed RAF decoders also ignore the fast cancellation flag
during unpack. Production demosaic/color quality, reduced-level policy,
system-library packaging, and broader platform/camera evidence remain open. The
result does not justify a demand-driven raster engine: format unpack is still
whole-mosaic, while PR #19 already proved the general downstream tiled-raster
model.

The durable answer to the regional-development requirement is now pure Rust
on the existing decode. `raw-loader`'s `MosaicSource` retains the decoded
`u16` mosaic and the as-shot calibration and serves:

- `develop_region(rect)`: any developed-frame rectangle from the rectangle
  plus a declared demosaic margin (Bayer 8 samples; X-Trans 24 for the
  process 3 residual demosaic, 6 for the nearest-shell interpolation of
  processes 1 and 2), bit-identical with the same crop of the whole-frame
  develop. Bayer runs rawler's own PPG per region; X-Trans runs the project's
  own demosaic per region.
- `bin(k)`: deterministic binned levels for fit and overview zoom (Bayer
  k = 2/4 with a bilinear-registered kernel, X-Trans k = 3/6) with a
  per-channel clip mask, inside the #33 draft gates.

Neither path allocates a whole-frame RGB buffer; the mosaic is the memory
floor. Decode itself is still whole-mosaic and not cancellable, which remains
the open #21 risk. LibRaw cropbox regions are deferred to a later backend
comparison. See the
[decision record](viability-checkpoint.md#zoom-level-editing-and-regional-raw-decision-record)
and `crates/raw-loader/README.md`.

### Durable Develop view (#51)

The desktop Develop view now runs that design end to end, rewritten from the
`spikes/edit-demo`, `spikes/zoom-edit` and `spikes/tiled-develop` evidence
into durable crates (production code does not depend on `spikes/`):

- `develop-pyramid` (pure logic, no GPU or RAW dependencies) owns the view
  geometry in level-0 developed coordinates, including the EXIF orientation
  affine; the click-versus-drag gesture; level choice; tile grids with
  sampling margins; stage keys; and byte-bounded LRU planning. A view
  draws from a binned draft plane (Bayer k = 2/4, X-Trans k = 3/6: the
  finest binned level within a pixel and texture-size budget), then the
  1:2 or 1:1 level whose density matches the screen. 1:2 and 1:1 are regional `develop_region`
  tiles (1:2 is box-reduced from 1:1 regions); no level ever holds a
  whole-frame RGB image.
- `viewport-renderer`'s `TiledCompositor` keeps every plane and tile as an
  RGBA16F texture. Layers are drawn coarse to fine with one global
  screen-to-source affine, so tiles meet without seams at fractional zoom.
  Lower layers are skipped once the target level covers the viewport. A
  final GPU pass applies the edit (exposure, then the tone and colour
  controls of #56), the process's base tone curve
  (process 4, #55) and the linear-to-sRGB display conversion into a fresh
  immutable texture per frame. The curve is per pixel with no neighbourhood,
  so it is final-pass-only and costs the same at every zoom level.
- `preview-service::develop` runs the decode and binning on one open
  thread and regional develops on tile workers, nearest-visible first.
  Stage keys are source, linear, spatial and final. An exposure change
  reruns only the final GPU pass (the final key also carries the tone
  curve, so a V3 ↔ V4 difference is final-pass-only in the keys too; the
  V5 vignetting gain is part of the source, so V4 ↔ V5 is a source change); a white balance change
  is a source change too (see "White balance while dragging" below); a linear-stage change re-encodes
  resident tiles once and is cached. Process 6's spatial stage runs once per
  drawn plane or tile into a new cached plane (`TiledCompositor::apply_spatial`),
  keyed by its linear key (with the white balance the plane was developed
  under) and look, so exposure ticks never rerun it; with
  a non-identity stage each source keeps two planes resident, and the
  visible-tile budget is shared accordingly. Results for a superseded view or
  source are dropped. A frame is presented only when its edit identity is
  still exact-current in the #38 `FrameSession` (stale identities are
  rejected), and quality is reported as draft (moving, or visible
  target tiles still pending) or settled. CPU and GPU caches are
  byte-bounded LRUs (GPU 256 MiB by default). If the visible tiles of
  the matching level would not fit the GPU budget left after the draft
  plane (a very large viewport just above 1:2), the view settles on the
  next coarser level instead of thrashing.
- Eviction protects the binned planes, the visible tiles and only those
  stage outputs that the current edits draw from them; the outputs of
  earlier edits (for example spatial planes under an earlier white
  balance) go first. A refused insert leaves the entry it would have
  replaced in place, and a refused tile is requested once more. Until #115,
  stale outputs of visible tiles stayed protected, so after a few white
  balance changes the budget filled. A redeveloped tile was then refused
  and never asked for again, and the view reported settled with tiles
  missing. Refused spatial outputs were also filtered again on every frame.
- A source is one file under one process version. The view opens the
  photo with its stored process (`MosaicSource::for_process`: V1
  unclipped, V2 reconstructed highlights, V3 also the residual X-Trans
  demosaic, V4 the same develop as V3 plus the base tone curve, V5 also
  the embedded lens-vignetting gain, V6 the same source plus the spatial
  stage, V7 V6's source with the lens profile in framing, V8 also the
  as-shot dynamic range baseline, V9 V8's source with the second Presence
  model in the spatial stage, V12 also the lateral chromatic aberration
  correction of #167, V13 also the hue-preserving highlight reconstruction
  of #213, V14 also a LinearRaw DNG's ProfileGainTableMap of #284), and an edit that changes the process (for example undoing a
  process update) re-opens the photo under a new source id, so no tile
  developed under another process is reused.
- `apps/desktop` drives it from the Slint rendering notifier on the shared
  wgpu device. Click toggles Fit and 100 % anchored on the clicked pixel,
  drag pans and never zooms, and a two-finger trackpad drag or a mouse
  wheel pans too (#119), clamped to the image like a drag, with Shift
  turning a plain wheel sideways; there is no modifier+scroll zoom. Pinch
  zooms around the pointer, and Z / F / Cmd-0 / Cmd-1 / Cmd-2 and the Fit /
  1:2 / 100% buttons cover the same actions. Linked Compare panes follow
  every pan and zoom. The diagnostics overlay shows level, reruns, pending tiles, GPU
  bytes and RSS. Left and Right step between photos (see below).

Animated zoom (#71): click-to-zoom, Z, F, Cmd-0/1/2 and the zoom bar glide
to where they used to jump, over `Metrics.zoom-ease` (200 ms, in
`ui/theme.slint`), easing out (cubic). Pinch, scroll and drags stay direct.
`develop_pyramid::ViewEase` interpolates the zoom geometrically and moves
the centre so that the point the jump keeps fixed stays fixed all the way:
the clicked pixel stays under the pointer, the viewport centre for keys and
buttons. Its first and last views are exactly the jump's ends, so the view
it lands on is the one the jump showed (the ui_check
`animated_zooms_land_exactly_where_the_jumps_do` compares them). While it
glides, `DevelopView` (`apply_preset_over`, `toggle_at_over`) composes at
draft quality from what is resident: it plans the landing view once,
settled, and requests its tiles at the start, so no tile of a level it
passes through is developed; each frame draws the Fit plane and only those
resident tiles whose stage outputs are already cached or that belong to
the landing view (staged once, as they arrive). No histogram is counted
until it lands, and the frame that lands is the settled frame. A new click,
key or preset turns it round from wherever it has got to (Z, Z returns);
a drag, pinch or scroll takes over from there; a resize, a new frame mode
or the crop tool's fit bounds land it at once. Linked Compare panes glide
together: the follower eases to the leader's landing view with the same
start and length (`DevelopView::follow_over`). With macOS Reduce Motion
(`NSWorkspace.accessibilityDisplayShouldReduceMotion`, read per gesture)
zooms jump as before, and so does the crop tool's fit ease. The zoom bar
shows where a zoom is heading. `ui.inspect` reports `motion
{zoom_ease_ms, reduced}`; the control demo checks that a round trip with
both ends resident runs no source, linear or spatial stage and that every
composition fits in a 60 Hz frame.

White balance while dragging (#59): a white balance change re-develops
tiles, about 11 ms per 1:1 tile, which is too slow per drag tick. So for
`SETTLE_DELAY` (150 ms) after the last change the view requests nothing and
draws every resident plane with a per-draw 3×3 correction in the tile pass:
the diagonal ratio of the new to the plane's multipliers, conjugated by the
camera matrix (`CameraWhiteBalance::correction`). That is exact for every
pixel except reconstructed highlights (the reconstruction depends on the
multipliers) and is reported as draft quality. From process 6 the corrected
plane is the spatial stage's output, so the correction follows the
sharpening and chroma averaging instead of preceding them; the chroma
bilateral's range weights and the sharpening act on luminance, which the
correction barely moves, so this draft differs from the settled frame by
well under a display code on average (`develop_view.rs`). Once the change has settled,
the stale planes and visible tiles are re-developed nearest-visible first and
replace the corrected ones as they arrive; a stale arrival never replaces a
current one. Measured on the reviewed fixtures (2560x1600, release, M2), the
white balance tick is the same as the exposure tick, and settling includes
the 150 ms delay:

| Fixture | Level at Fit / 1:2 / 100 % | WB tick median (max) | Settled after release |
|---|---|---|---|
| GFX 50R | binned k=4 / 1:2 / 1:1 | 3.1 (3.2) / 4.8 (6.7) / 4.8 (5.3) ms | 0.24 / 0.66 / 0.38 s |
| X-Pro2 | 1:2 / 1:2 / 1:1 | 6.2 (8.3) / 4.4 (4.7) / 4.7 (5.7) ms | 1.7 / 1.7 / 1.0 s |
| K10D | 1:1 / 1:1 / 1:1 | 6.3 (7.5) / 6.2 (6.3) / 4.7 (4.8) ms | 0.42 / 0.43 / 0.33 s |

X-Pro2 settles slowest because the residual X-Trans demosaic dominates a
regional develop. `develop_bench` prints these lines after the exposure ticks.

The first 1:2 zoom on the X-Pro2 (#109) cost about 1.45 s: at Fit the 1:2
view covers nearly the whole frame, so it develops all 24 MP through the
residual demosaic. That demosaic now does the same arithmetic in the same
order with far less memory traffic (`raw_loader::xtrans`): box sums stream
through row ring buffers, each worker reuses its scratch across tiles,
each pass computes only the pixels later passes read, and the site counts
are `u8` planes. Its output is bit-identical (the golden developed
checksums and the region-versus-whole-frame tests are unchanged). In
interleaved `develop_bench` runs at load about 27 (X-Pro2, 1280x800, where
Fit is binned k=3), the first 1:2 settles in 0.48–0.62 s against 1.0–1.3 s
before and the first 100 % in 0.16–0.18 s against 0.28–0.46 s; regions
develop about 1.9× faster and the whole frame about 1.5×. Developing 1:2
from a cheaper half-size interpolation or warming it while idle would go
further, but the first changes 1:2 pixels and the second costs CPU and
cache budget on every open, so neither is done. The zoom glide (#71) shows
the resident levels meanwhile.

Tone controls while dragging (#56): every tone and colour control is in the
final pass, so a drag re-runs only that pass at every level, with no source,
linear or tile work (`develop_bench` prints the source and linear rerun
counts during the drag: both +0). Measured on a busier machine than the
table above (2560x1600, release, M2, process 5), with all seven controls moving every
tick against the exposure tick measured in the same run:

| Fixture | Exposure tick median, Fit / 1:2 / 100 % | Tone tick median (max) |
|---|---|---|
| GFX 50R | 5.1 / 6.5 / 6.2 ms | 6.4 (7.7) / 7.2 (26.3) / 7.4 (12.7) ms |
| X-Pro2 | 8.4 / 5.4 / 6.7 ms | 8.8 (15.7) / 6.5 (13.6) / 6.6 (10.1) ms |
| K10D | 8.1 / 8.4 / 6.2 ms | 8.9 (14.0) / 8.8 (15.3) / 6.9 (9.1) ms |

There is no separate settle: the frame after the last tick is final.

On the reviewed GFX 50R fixture at a 2560x1600 viewport (release build,
loaded M2 with 16 GB), the binned draft is visible after about 0.56 s (decode
about 0.41 s). The exposure tick (edit to composed frame to GPU idle) has a
median of about 3.1 ms at Fit, 1:2 and 100 %. Peak RSS is about 0.55 GB and
the peak memory footprint is about 0.83 GB. Use
`cargo run --release --locked -p preview-service --example develop_bench --
fixtures/raw/fujifilm-gfx-50r-iso100-compressed.raf 2560x1600` to repeat the
measurement (wrap the built example in `/usr/bin/time -l` for peak RSS).

### Drafts, readback and the frame pool (#28, #25)

Issues #28 and #25 were written before the Develop view existed. An audit
of main found most of their "Done when" lists already met; this section
records what was there, what was added, and why the rest was left out.

Already in place:

- **Draft versus settled.** `develop_pyramid::PresentationKey` carries the
  frame's quality. `PresentationGate` refuses a frame for an older edit
  identity or view generation, and a draft that arrives after a settled
  frame of the same state (`frames_never_step_backwards`). A drag (pan,
  zoom or white balance) composes at draft quality; the settled frame
  replaces it `SETTLE_DELAY` (150 ms) after the last input. Exposure and
  the tone curve are final-pass uniforms, so their ticks are exact.
- **Stale tiles.** A tile result is admitted only if it is current or
  nothing current is resident (`admits_tile`, now a named function with
  its own test, `a_stale_tile_never_replaces_a_current_one`).
- **Persistent caches.** `preview-service` does not depend on
  `library-index` or `catalog`, so Develop frames, drafts included, cannot
  reach thumbnails or quick previews.
- **GPU-resident planes.** Stage outputs stay on the GPU as RGBA16F planes
  in a byte-bounded LRU (256 MiB), shown in the diagnostics overlay. The
  app never read a frame back; `read_texture` served tests and benchmarks.

Added:

- **Readback counter.** `TiledCompositor::readbacks()` counts every GPU →
  CPU copy (count and bytes). `DevelopStats::readbacks` exposes it, the
  overlay shows it, and `a_drag_never_reads_back_and_settles_after_release`
  drags exposure, white balance and pan for 20 ticks each and asserts the
  count does not move.
- **Frame pool.** Every compose used to allocate a viewport-sized texture.
  `TexturePool` keeps composed frames keyed by size, format and usage
  under a byte cap (`FRAME_POOL_BYTES`, 192 MiB) and evicts least recently
  used free frames. `compose` returns an `Arc<wgpu::Texture>`; a frame is
  free once only the pool holds it. Reuse is safe because every pass that
  sampled a frame was submitted earlier on the same queue; what must not
  happen is overwriting the frame on screen, so the desktop holds the
  shown frame's `Arc` until the next one replaces it. Compose clears the
  frame first, so stale contents never show. A frame that would exceed the
  cap is created unpooled. Leaving Develop trims the pool.
- **CPU fallback.** A frame wider or taller than the device's
  `max_texture_dimension_2d` (Slint asks for the default limits, 8192 px;
  a window across two displays can exceed that), or a compose that runs
  out of memory, is composed on the CPU by `compose_reference_parallel`
  (row bands on scoped threads, identical to `compose_reference`) instead
  of leaving the view unavailable. Each drawn plane is read back once and
  cached while it is drawn, so drags in fallback mode read nothing back
  either. A draft frame in fallback mode is composed within 2 MP and
  stretched by the display; the settled frame is full size and exact.
  The CPU frame applies the same final pass as the GPU, tone controls
  (#56) included: `the_cpu_fallback_applies_the_tone_controls_like_the_gpu`
  compares the two within one code with every control off neutral.
  `ComposedFrame::image` is a `FrameImage` (`Gpu` or `Cpu`).

Not adopted:

- **Banded dispatch.** No dispatch covers a whole frame: the largest is the
  Fit plane's spatial pass (about 15 ms on the GFX 50R), well inside a
  frame budget.
- **Pooled spatial intermediates.** Creating the Fit plane's RGBA32F rows
  costs about 3 ms more than reusing them, once per settle, off the drag;
  pooling would hold about 51 MiB idle. Superseded by #138 (below): once
  sharpening could be dragged (#127), the intermediates were created on
  every tick, once per tile, and pooling them paid off.

Measured on the GFX 50R at 2560x1600 with `develop_bench`, two interleaved
runs before and after on a heavily loaded M2 (load average 60 to 90, so
treat small differences as noise); medians:

| | Fit | 1:2 | 100 % |
|---|---|---|---|
| Exposure tick before | 3.10 / 3.17 ms | 4.63 / 4.71 ms | 4.65 / 4.72 ms |
| Exposure tick after | 3.10 / 3.10 ms | 3.12 / 3.12 ms | 3.13 / 3.13 ms |
| White balance tick before | 3.10 / 4.61 ms | 4.62 / 4.74 ms | 4.62 / 4.75 ms |
| White balance tick after | 3.09 / 3.12 ms | 4.70 / 4.72 ms | 3.11 / 3.16 ms |
| WB settled after release, before | 271 / 277 ms | 996 / 744 ms | 393 / 355 ms |
| WB settled after release, after | 255 / 267 ms | 708 / 708 ms | 439 / 396 ms |

The draft was visible after 0.49 / 0.43 s before and 0.34 / 0.40 s after
(decode dominates). Peak RSS was 649 / 673 MB before and 667 / 653 MB
after; the planes' GPU high water stayed at 255.9 MiB, and the frame pool
held 46.9 MiB (three 2560x1600 frames: two for display, one readable for
the benchmark) after 551 reuses and 3 allocations. Readbacks during every
drag: 0. `step_bench` (six private RAFs) and `compare_bench` (synced pan
of two panes, 120 frames, 0 readbacks) were unchanged within noise. At
5120x2880 the GPU exposure tick was 4.6 ms (Fit) to 7.8 ms (100 %); with
the texture limit capped at 4096 to force the CPU fallback (last argument
of `develop_bench`), exact ticks took 0.4 s to 1.6 s and reduced white
balance drafts 56 ms to 105 ms on the loaded machine.

After rebasing onto the tone controls (#56), three more interleaved runs
(load average 80 to 100) added the tone-control drag, every control moving
each tick. Its median tick was 5.0 to 6.0 ms at Fit, 6.0 to 6.8 ms at 1:2
and 6.4 to 7.2 ms at 100 % before, and 4.7 to 6.0 ms, 3.5 to 7.0 ms and
3.6 to 6.6 ms after, with no readbacks and no re-developed tiles. Exposure
ticks in the same runs were 4.8 to 8.2 ms before and 3.2 to 6.1 ms after;
peak RSS was 612 to 646 MB before and 584 to 646 MB after.

### Spatial stage (process 6, #55)

Process 6 adds the default detail as the first non-identity spatial
operator. It follows the processing-stage contract:

- **Domains.** Scene-linear working RGB in, scene-linear working RGB out, same
  dimensions. It runs after the linear stage and before exposure, so an
  exposure change never reruns it.
- **Operator.** Two separable passes. Rows, then columns: a joint bilateral
  average of the chroma `d = rgb − Y` (BT.709 `Y`) with a Gaussian spatial
  weight and a range weight on the difference of `log2(Y + 0.01)` (σ 0.35
  stops), and a Gaussian blur of `ℓ = log2(Y + 0.025)`. The output is
  `(Y + d̄) · 2^(1.2 · D')`, where `D = ℓ − blur(ℓ)` is soft-thresholded at
  0.03 stops (noise) and limited to 0.3 stops (halos). The chroma average has
  zero luminance, and sharpening scales the whole pixel, so luminance moves
  only by the sharpening and hue never does. The sharpening radius is
  0.9 developed pixels; the chroma radius is 1.0 at ISO ≤ 100 plus 0.75 per
  ISO stop, at most 4 (ISO from EXIF via `CameraMetadata::iso`; unknown is
  treated as base).
- **Resampling and halo.** Radii are in developed pixels. A level at scale
  `s` (1 at 1:1, 0.5 at 1:2, `1/k` binned) uses `σ · s` with sampled
  Gaussian taps whose discrete variance equals `(σ · s)²`, so coarse levels
  keep the response instead of collapsing to identity (decision record
  #4: on fixture regions the reduced 1:1 and the 1:4 level agree within
  p99 3–4 display codes, 8 on thin dark lines on a bright GFX wall, which
  1:1 sharpening lightens on average). The kernel reaches at most 12 level
  pixels, and a const assert keeps that plus the 4-pixel sampling reach
  within the tile halo (16 pixels; 24 since Defringe's pre-pass, #173), so a
  tile's drawn core equals the same rectangle of the whole level. Binned and
  Fit planes are whole levels; their edges see only the frame, as do the
  frame edges of every level.
- **CPU and GPU.** `image_domain::SpatialKernel` is the CPU reference
  (`apply`, or row by row via `row` and `finish_row`); `spatial.wgsl` mirrors
  it operation for operation through an RGBA32F row-pass intermediate. The
  GPU stage reads the f16 plane; on f16-rounded input the two agree within
  2e-3 relative (`tiled_gpu.rs`), and a 1:1 Develop view frame matches a CPU
  develop + spatial + final pass within one display code
  (`develop_view.rs`). render-core runs the CPU twin per output row at the
  output's scale, developing the kernel's reach around 1:1 regions, and is
  pinned bit-exactly to `SpatialKernel::apply` (`render_core.rs`).
- **Straighten (#61).** The stage runs in source orientation, before any
  geometric resample. The Develop view filters level planes and tiles and
  then rotates them in the compositor; a straightened render filters the
  developed pixels at 1:1 (each strip develops the kernel's reach around
  its rows) and then samples them through `Framing::output_to_stored`. So
  at 1:1 the detail is the same at any angle, and a test pins a
  straightened render to sampling an independently filtered region. A
  downsized straightened render averages 1:1-filtered samples, so it can
  differ from a level render of the same size by the decision-record #4
  residue (thin dark lines).
- **Measured.** On the GFX 50R fixture at 2560x1600 (`develop_bench … 6`
  against `… 5`, interleaved, same loaded M2), the exposure tick keeps its
  median of about 3.1 ms at Fit and 4.7 ms at 1:2 and 100 %, the draft and
  settled times are unchanged within run-to-run noise, and the spatial
  stage runs once per drawn plane or tile (25 runs to settle 1:2, none per
  tick). The pass itself costs about 14 ms on the 2064x1548 Fit plane and
  3 ms per 1:1 tile at the widest (ISO 3200) kernel. GPU residency grows by
  the spatial planes: 49 MiB at Fit (24), 195 MiB at 1:2 (117) and 254 MiB
  at 100 % (211).
- **Budget.** Spatial planes count against the same GPU budget as source
  planes, so the visible-tile budget is divided by the stage count. At very
  large viewports that sit just above a level's threshold, the view may
  settle one level coarser than process 5 would.

### Sharpening controls (#127)

Process 6's sharpening was fixed (#55). Four registry controls now set it,
in a Detail section (panel heading "Sharpening", sliders
`slider.detail.sharpen_amount`, `…_radius`, `…_detail`, `…_masking`):

| Control | Range (default) | Maps to the operator |
|---|---|---|
| Amount | 0…150 (40) | gain `1.2 · A / 40` on the log-luminance detail; 0 turns sharpening off, the chroma noise reduction stays |
| Radius | 0.5…3.0 px (1.0) | blur `σ = 0.9 · R` developed pixels |
| Detail | 0…100 (25) | `f = 2^((D − 25) / 25)`: halo limit `0.3 · f` stops and noise threshold `0.03 / √f` stops, so low values suppress halos on strong edges and high values let fine, low-contrast detail through |
| Masking | 0…100 (0) | an edge mask multiplied into the detail (below); 0 sharpens everywhere |

- **Defaults are process 6 bit for bit.** `SpatialLook::for_edits` maps
  the defaults onto exactly the constants #55 shipped, and with Masking at
  0 the arithmetic is the old one, operation for operation (no mask term
  is evaluated). So no process bump: a test pins the default kernel to
  `SpatialLook::for_process(V6)`, render-core renders equal the plain
  process 6 bytes, and `pwl render` on all three fixtures (full size,
  `--size`, `--process 5` and an edited, rotated render) is byte-identical
  to main before the change.
- **Masking.** An edge-strength mask from the same log luminance `ℓ`: the
  local standard deviation `√(E[ℓ²] − E[ℓ]²)` over a Gaussian window
  (σ 1.5 developed px at the default radius, `0.9 · R + 0.6` otherwise, so
  the window covers the blur), mapped by `smoothstep(0.5 c, 1.5 c, ·)` with
  `c = (M / 100) · 10 · 0.015 · 2^(ISO stops / 2)` stops, which follows the
  ISO's noise. Flat areas (only noise) fall below `0.5 c` and get no
  sharpening; edges and texture above `1.5 c` get all of it. The window
  sums are two more separable passes over the same rows (an RG32F moments
  target next to the row intermediate on the GPU), run only when Masking
  is above 0, so unmasked renders cost what they did. The mask stays
  within the kernel's 12-pixel reach. A unit test sharpens a step edge and
  a flat patch with 0.06 stops of noise at Amount 100: Masking 100 changes
  the patch by under a thousandth of a stop on average (under a tenth of
  the unmasked change) while the edge keeps over 90 % of its gain.
- **Preview.** Alt/Option-dragging Masking shows the mask (white =
  sharpened), and Amount, Radius or Detail shows the detail (mid grey plus
  the change in stops), in greys, while Alt/Option is held (#197: letting
  go of it mid-drag shows the photo again). Hovering one of these
  sliders for 400 ms shows the hint "⌥-drag to preview the mask" (or "the
  detail"; "Alt-drag" off macOS) above it, and the slider's accessible
  description says the same (#143). View ▸ Show Sharpening
  Mask toggles the mask. Both run `view.detail_preview`
  (`{"mode": "off" | "mask" | "detail"}`), a viewport display mode:
  `StageParams::with_preview` keys a preview spatial plane and neutralises
  the final pass (exposure 0, no tone curve, no tones) so the greys show
  as computed, and the session drops the white balance correction while
  previewing. render-core never sees it, so exports are always the photo.
  Opening another photo or a process change ends it; `ui.inspect`
  reports `detail_preview`.
- **Levels.** Radii are in developed pixels, as for the rest of the stage:
  a level at scale `s` uses `σ · s` with the variance-matched taps, and
  the mask window and its thresholds follow the same rule (the window at
  least one level pixel), so sharpening looks alike at Fit, 1:2 and 100 %.
  On a heavily binned level the window spans many developed pixels and
  sees mostly structure, so Masking matters less there, as it should: the
  binning has already averaged the noise away.
- **Stage keys.** The four values are in the spatial stage's key only
  (`SpatialKey`), so a slider tick re-runs the spatial stage and the final
  pass, never source or linear (`develop_view.rs`, the control demo and
  the `sharpen_drag_frame` bench check this). Processes 1–5 have no
  spatial stage: the sliders are disabled and `ControlSpec::applies_to`
  says so.
- **Registry.** Ordinary rows: a drag previews live and commits one undo
  step, double-click resets, `develop.set`/`develop.reset` and
  `pwl render --set sharpen_amount=120` (or `detail.sharpen_amount`) take
  them, and `Section::Detail` copies all four on copy/paste. The edit
  summary lists them only when changed.
- **Parity.** The GPU and CPU twins agree within 2e-3 relative on six
  control sets and both previews (`tiled_gpu.rs`), a 1:1 Develop frame
  within one display code (`develop_view.rs`), and render-core equals
  `SpatialKernel::apply` exactly (`render_core.rs`).

**For #128 (Texture, Clarity).** Keep `SpatialLook` the one description of
the stage and add terms to it, each with its CPU and WGSL twin and its
values in `SpatialKey`. Texture (a medium radius, a few pixels) fits this
stage as is: a second band of the same log-luminance difference of
Gaussians, with its own amount, inside the 12-pixel reach. Clarity needs
tens to hundreds of pixels, which no tile halo can carry: build a small
low-resolution base of `ℓ` per photo (a Gaussian or guided-filter pyramid
on a reduced plane, like the binned draft), key it by its own parameters,
sample it bilinearly in the spatial pass of every level and tile, and add
`k · (ℓ − base)` with a midtone weight and a halo-limiting edge-aware
filter. render-core would build the same base from its own reduced
render first. Both would reuse the mask and the preview mode.

### Texture and Clarity (#128)

Built as recommended above. Detail ▸ **Presence** holds two sliders,
−100 to 100, under their own heading below Sharpening. Both are terms of
`SpatialLook` (`Texture`, `Clarity`; `SpatialLook::with_presence`), with a
CPU twin in `SpatialKernel::finish_row_with` and a WGSL twin in
`spatial_rich.wgsl`. Both work on the sharpening log `ℓ = log2(Y + 0.025)`
and add stops to the sharpening's, so they scale whole pixels and keep
colour, like sharpening.

- **Texture.** A band of `ℓ`: a Gaussian blur at σ 1 developed pixel
  minus one at σ 4, soft-limited as `x / √(1 + x²/0.35²)` and scaled by
  `T / 100` (−100 removes the band, +100 doubles it). σ 4 reaches 12
  pixels, so the band fits the 16-pixel tile halo; radii are resampled
  per level like sharpening's.
- **Clarity.** `ClarityBase` (`image-domain`'s `local_contrast.rs`) is
  the photo's large-scale `ℓ`: cells of the coarsest binned level, about
  160 across the long edge, each the mean `ℓ` of its blocks (the guide),
  then a 7×7 bilateral filter over the cells (σ 1.5 cells, range 1 stop;
  Tomasi and Manduchi 1998), so the base does not average across strong
  edges. A pixel samples it by joint bilateral upsampling (Kopf et al.
  2007): the four nearest cells' bilinear weights, each times a range
  weight between the cell's guide and the pixel's σ 4 blur (0.5 stops),
  so a pixel takes its base from its own side of an edge. Clarity adds
  `C/100 · w · softlimit(coarse − base, 1 stop)`, where `w` is a
  midtone weight (Gaussian, σ 2.5 stops, around the photo's median guide)
  times an edge fade (`exp(−(ℓ − coarse)² / 2 · 0.5²)`, where the σ 4
  blur straddles a strong edge it is not the pixel's tone).
- **Where the base comes from.** The Develop view builds it on its
  pool with the draft (the coarsest binned level, about 6 ms for the
  K10D's 1552×1032 draft) and uploads it as a small RG32F texture
  (`TiledCompositor::upload_clarity_base`); the session keeps one per
  white balance (four at most). render-core and thumbnails build the same
  base from their own source binned at the same coarsest factor (4 for
  Bayer, 6 for X-Trans), so exports, thumbnails and the viewport agree. Until the base is ready
  a plane is filtered without Clarity; `SpatialKey.clarity_base` keys it
  apart, so it reruns once the base arrives.
- **Defaults.** At 0 both terms are off (`amount` exactly 0), the stage
  takes the plain or masked pipeline it always did, and output is bit for
  bit what it was: a temporary hash test of default and masked GPU
  planes, render-core equality and the pinned-hash tests all agree. No
  process bump: Texture and Clarity need process 6's spatial stage and
  are disabled (with "Needs process 6") on older processes.
- **Settings.** Schema 8 adds `adjustments.detail.{texture, clarity}`
  (omitted at 0, clamped to ±100 on read; a schema 7 file's stray values
  are dropped). `edited_everywhere()` sets both. `Section::Detail` copies
  and pastes them with sharpening; `develop.set`, `pwl render --set
  texture=40` and the edit summary take them like any registry control.
- **Stage keys.** Both are in `SpatialKey` only: a tick reruns the spatial
  stage and the final pass, never source or linear (`develop_view.rs`,
  the control demo and the `presence_drag_frame` bench check this).
- **Preview.** Alt/Option-dragging Texture or Clarity shows the detail
  preview, which now shows the total stops of Sharpening, Texture and
  Clarity around mid grey.
- **Parity.** GPU and CPU agree within 2e-3 relative on 18 control,
  mask, preview and level-scale combinations (`tiled_gpu.rs`), a 1:1
  Develop frame within one display code (`develop_view.rs`), and
  render-core equals the CPU twin exactly (`render_core.rs`).
- **Panel.** Headings are 20 px (were 24) and slider rows 25 px (were
  26; `Metrics.section-heading-height` and `Metrics.control-row-height`), so with the histogram (#144) collapsed every control still fits a
  13" screen (1440×891) above the filmstrip, with half a pixel to spare;
  with it expanded, Transform and Lens scroll beneath it.

**Costs.** The base takes about 6 ms on the pool (the K10D's 1552×1032
draft, under load) and about 100 KB of GPU memory. With both at 0 nothing
changes: exports are byte-identical and their CPU time is within the
noise of main's (five interleaved X-Pro2 renders). A rich pass costs more
than a sharpening pass, mostly the σ 4 blur's 25 taps a pixel at 1:1.
Medians of six `cargo xtask bench` runs on an M2 at load average 15 to 54
(every stage marked busy), CPU / wall ms per tick:

| Photo | `sharpen_drag_frame` | `presence_drag_frame` |
| --- | --- | --- |
| GFX 50R (one binned Fit plane) | 2.8 / 11.1 | 3.1 / 12.3 |
| X-Pro2 (1:2 Fit tiles) | 11.7 / 19.7 | 12.5 / 32.2 |
| K10D (48 1:1 Fit tiles) | 14.9 / 29.2 | 17.7 / 64.7 |

`drag_frame` and `ui_tick` are unchanged (3.1–4.4 ms and 0.27–0.29 ms
wall against main's 3.1–7.7 and 0.25–0.28 in interleaved runs). On views
made of many 1:1 tiles a Presence drag is GPU-bound at about 15 frames a
second; computing the σ 4 blur on a reduced plane is the obvious
follow-up.

### Sharpening drag cost (#138)

A sharpening tick reruns the spatial stage on every drawn plane or tile
(24 at the X-Pro2's 1:2 Fit level, 48 at the K10D's 1:1 tiles). Each run
used to create its RGBA32F row intermediate (and, masked, the RG32F
moments target), a uniform buffer and four bind groups, and to submit its
own command buffer. Now:

- **Pooled intermediates.** `texture_pool::Pool` is the frame pool's
  logic made generic: entries keyed by size and kind, free once only the
  pool holds them, least recently used evicted under a byte cap. The
  spatial stage's intermediates (`ScratchKey`: width, height, masked)
  live in one with their bind groups, under `SPATIAL_SCRATCH_POOL_BYTES`
  (128 MiB: the masked set of a 50 MP photo's binned Fit plane plus the
  1:1 tiles). A tick at 1:1 reuses the one set of its tile size
  (`spatial_scratch_pool()` reports allocations and reuses). Leaving
  Develop trims it with the frame pool.
- **Cached parameters.** Stage uniforms are immutable buffers in a small
  cache keyed by their bytes (32 bind groups), so a tick makes one per
  kernel, not one per tile, and a repeated value makes none.
- **Batched submits.** Stage runs are recorded into one pending encoder.
  A compose, a readback or `wait_idle` submits it with its own work; so
  does every eighth run (`STAGE_RUNS_PER_SUBMIT`). One submit per compose
  was tried first: it left the GPU idle while all 48 tiles were recorded,
  and batches of 6 to 16 were 2–4 ms faster in wall time on the K10D and
  X-Pro2 in interleaved `stage_bench` runs. `TiledCompositor::submits()`
  counts them.
- **Fewer cache scans.** The session computes the stage outputs the
  current edits need once per compose instead of once per inserted plane.

Output is bit for bit what it was: the shaders are unchanged and every
pass clears its pooled target (`LoadOp::Clear`). A GPU test records six
mixed linear and spatial runs and compares them with runs submitted and
read back one at a time; outputs of 12 kernel and size combinations,
previews included, hashed the same before and after the change; and the
parity and pinned-hash tests are untouched.

Measured on an M2 at load average 30 to 115 (every stage marked busy).
Because the load swung so much, the table pairs four interleaved
`stage_bench` runs of main and the change (the same binary `cargo xtask
bench` runs, alternated so both see the same load); medians of CPU / wall
ms per tick:

| Stage | Photo | Before | After |
| --- | --- | --- | --- |
| `sharpen_drag_frame` | GFX 50R | 5.3 / 19.6 | 1.9 / 11.3 |
| `sharpen_drag_frame` | X-Pro2 | 22.9 / 20.4 | 10.9 / 19.9 |
| `sharpen_drag_frame` | K10D | 35.9 / 32.1 | 18.6 / 29.9 |
| `drag_frame` | GFX 50R | 0.27 / 3.2 | 0.34 / 3.2 |
| `drag_frame` | X-Pro2 | 0.46 / 5.9 | 0.38 / 5.5 |
| `drag_frame` | K10D | 0.43 / 4.6 | 0.41 / 4.1 |
| `ui_tick` | GFX 50R | 0.26 / 0.47 | 0.30 / 0.59 |
| `ui_tick` | X-Pro2 | 0.29 / 0.53 | 0.31 / 0.57 |
| `ui_tick` | K10D | 0.31 / 0.37 | 0.32 / 0.66 |

`cargo xtask bench` itself (three runs before, five after) agreed:
`sharpen_drag_frame` 6.2 / 20.0, 23.3 / 20.4 and 39.8 / 33.5 before
against 2.9 / 11.3, 13.2 / 21.0 and 18.6 / 30.4 after. `drag_frame` and
`ui_tick` do not run the spatial stage (`ui_tick` renders no pixels), and
their spread between runs (`drag_frame` wall 3 to 10 ms) is larger than
any difference between the two builds.

The CPU side of a sharpening tick fell by more than half. On the GFX 50R
(one Fit plane) the wall time followed. On the X-Pro2 and K10D it is now
bound by the GPU work of the spatial passes themselves: a microbenchmark
of 48 batched 544² tiles took about 7 ms for the linear pass, 20 ms for
unmasked and 30 ms for masked spatial passes, against 0.35 ms to record
them. Reaching the white balance drag's 3–6 ms there needs a cheaper
shader (shared-memory rows, fewer `log2` per tap), which can change the
output bits and so is left to a follow-up.

### Spatial shader cost (#152)

After #138 a sharpening or Presence tick on many tiles was bound by the
spatial passes' GPU time. Profiling them (`viewport-renderer`'s
`spatial_bench` example: 96 batched 544² tiles, GPU timestamps around the
passes, compositors interleaved in one process because the shared M2's
GPU speed swings with other work) found the cost was not the taps'
arithmetic or texel loads but how naga compiles the tap loops for Metal.
Each loop is bounded by a uniform radius, so it stays a loop. It gets
naga's forced loop bound (two counters per iteration), and each tap
looks up its weight with a dynamic `[d / 4][d % 4]` index into a
uniform array. Replacing only that lookup with a constant cut a Texture
run by about 30 %. Removing the loads or the `log2` per tap saved
little.

- **Unrolled tap loops.** Each tap loop in `spatial.wgsl` and
  `spatial_rich.wgsl` is marked `// unrolled over NAME`, naming the
  radius that bounds it (`REACH`, `MASK_REACH`, `BAND_REACH`). Its body
  skips a tap by an `if` rather than `continue`. `unroll.rs`, a
  line-based preprocessor of about 100 lines, writes such a loop out once
  per tap from `-NAME` to `NAME`, each copy a block with the counter as a
  `const`. Every weight index then folds to a constant and the loop
  bookkeeping disappears. The copies are the loop's iterations in order,
  each skipping what it skipped, so the shader does the same arithmetic in
  the same order.
- **Per-kernel variants.** Unrolling every loop to the widest reach (12)
  was tried first. The copies a kernel never takes still cost: code
  size, and a uniform test each. A masked kernel then ran little faster
  than before. So each kernel gets passes unrolled over its own radii
  (`SpatialVariant`: plain, masked or rich, and the chroma/sharpening,
  mask and band reaches). A drag that changes only amounts (Amount,
  Masking's strength, Texture, Clarity) stays on one variant. Radius and
  Masking from zero move to another.
- **No hitch on a new variant.** A cold Metal compile of one variant's
  two pipelines took about 0.3 s, and 10–25 ms once the system's shader
  cache has it. The compositor therefore still compiles the generic
  passes at construction, like before: the loops as written, bounded by
  the uniform radii. A kernel's first run starts its own variant's
  compile on a background thread and runs the generic passes until it is
  done. `TiledCompositor::prepare_spatial` compiles a variant
  synchronously, for tests and benchmarks. Variants are kept for the
  compositor's life; there are a few dozen at most per session.

Tried and dropped:

- A compute-shader row pass staging the row in workgroup memory was
  about 5 ms slower per 96 tiles than the fragment pass, with 64×4 and
  64×1 workgroups alike.
- Storing one tap per `vec4` (a constant-stride lookup) gained about
  14 % on its own and nothing once the loops were unrolled.
- `create_shader_module_trusted` without runtime checks gained about
  20 % on the loops but was 5–10 % slower on the unrolled variants, and
  would have needed `unsafe`.

**Bits.** The unrolled variants compute what the generic passes compute,
bit for bit, so a drag that switches from generic to specialised passes
mid-way shows no change. This was not assumed: unrolling the 4-corner
loop in Clarity's base sampling let Metal reorder its `exp` weights and
moved a few values of a Clarity kernel by one half-float step, so that loop
stays a loop. `unrolled_tap_loops_render_the_rolled_loops_bit_for_bit`
(`tiled_gpu.rs`) compares a compositor that specialises with one that
never does (`with_rolled_spatial_loops`). It covers 48 kernels
(defaults; strong sharpening with Masking; Texture; sharpening, Masking,
Texture and Clarity together; at ISO 100, 3200 and none; level scales 1,
½ and ¼; the mask and detail previews), on 61×37, 130×71 and 9×5 planes.
GPU outputs of 240 kernel and size combinations, up to 300×200, also
hashed the same as main's for both kinds of passes. The CPU twin, the
uniforms and render-core are untouched, so exports, the parity
tolerances and every pinned hash are unchanged. Default settings render
exactly as before. #151's batched-versus-alone test is unchanged and
passes.

`spatial_bench`, median GPU ms per 96 tiles (main's shaders, then the
change, in alternated runs in the quietest of three rounds, load 12–16):

| Kernel | Before | After |
| --- | --- | --- |
| default (chroma 4, sharpen 3) | 42.9 | 23.5 |
| sharpening with Masking (mask 5) | 64.4 | 40.1 |
| Texture (fine 4, coarse 12) | 101.7 | 57.0 |
| Texture + Clarity | 107.3 | 64.7 |
| Texture + Clarity, masked | 125.8 | 78.5 |

`cargo xtask bench --no-record --repeats 5`, main and the change
alternated, median cpu / wall ms per drag tick at Fit (K10D is 48 tiles of
the full-resolution level). The load average was 17–36 throughout, above
the 10–20 of the figures in #152; main's K10D Presence tick measured 60 ms
here against about 50 there.

| Stage | Photo | main (3 runs) | change (3 runs) |
| --- | --- | --- | --- |
| `presence_drag_frame` | K10D | 13.7/59.9, 14.8/63.3, 23.2/59.8 | 14.0/32.2, 13.9/31.8, 19.3/34.3 |
| `presence_drag_frame` | X-Pro2 | 12.2/31.1, 11.9/32.2, 12.7/28.5 | 7.4/18.0, 7.7/18.2, 14.4/20.6 |
| `presence_drag_frame` | GFX | 1.1/9.2, 1.1/9.2, 1.3/9.2 | 2.1/10.8, 1.6/9.3, 3.5/8.5 |
| `sharpen_drag_frame` | K10D | 12.4/27.9, 12.8/28.4, 12.5/28.4 | 13.0/20.1, 17.4/21.1, 17.4/20.8 |
| `sharpen_drag_frame` | X-Pro2 | 11.4/19.8, 11.1/20.0, 9.8/19.5 | 8.4/17.0, 8.5/15.9, 11.3/18.3 |
| `sharpen_drag_frame` | GFX | 1.1/9.2, 1.1/6.1, 1.5/9.2 | 1.6/6.2, 2.0/9.5, 2.1/6.4 |

The K10D Presence tick roughly halves, the sharpening tick drops by about
a quarter, and other stages (`drag_frame` and the rest) are unchanged
within noise. GFX ticks spend little in the spatial stage at Fit. Scaled
by main's slowdown at this load, the K10D Presence tick lands near 26 ms
and sharpening near 17 ms at the load in #152.

Remaining cost. With the loops unrolled, removing the band loops' `log2`,
their plane loads in the rows pass or their moment loads in the columns
pass, or the bounds branches, each made no difference that stood out
from the noise. What is left of the Texture cost appears to be the
coarse band's 25 taps a pixel in each direction. Cutting that further
means computing a different blur (a downsampled coarse band, half-res
moments), which changes output bits and was left out of this change.
Process 9 does that (Presence detail, process 9, below): its coarse band
runs on 2 × 2 cells, and older processes keep this band bit for bit.

### Presence detail, process 9 (#172, #152)

#172 found two defects in process 6's Texture and Clarity (the
investigation, its crops and numbers are on the issue):

- **Texture lifts noise.** Its band (σ 1 minus σ 4, periods of about
  5–24 px) holds most of demosaiced grain, which is correlated over
  3–8 px, and nothing in the pipeline removes luminance noise first:
  Texture +100 raised flat-sky noise ×1.34 on the GFX 50R fixture at
  ISO 100.
- **Clarity draws a ghost beside thin detail.** It compares the σ 4 blur
  with an edge-aware base. A twig or a cable thinner than that blur
  smears into a cloud 4–10 px wide that the base does not hold, so +100
  darkened the sky beside a 2-px dark line by up to 0.2 stop and
  *lowered* the line's contrast (1.96 to 1.83 stops), the opposite of
  what Clarity promises. Negative Clarity drew the inverse.

Process 9 (`SpatialLook::BASE_V9`, on process 8's source) fixes both, adds a
control to each, and moves the coarse band to half resolution as #152
proposed, so the fix costs no GPU time. Processes 6 to 8 are
`BASE_V6`, unchanged bit for bit.

- **Coarse moments (#152).** The σ 4 band's mean `μ` and its second
  moment `E[ℓ²]` come from two passes of their own on cells of
  `step × step` pixels (`CoarseBand::Moments`): `cell_rows_main`
  averages `ℓ` and `ℓ²` over each cell's pixels in a row, then blurs
  them along the row of cells; `cell_columns_main` does the same down
  the column. Since #184 both are compute dispatches in one pass (see
  [Presence drag tick](#presence-drag-tick-184)). The rich columns pass
  reads them back bilinearly. The
  step is 2 where the level's coarse σ is at least 2 developed pixels
  (σ 4 at 1:1, σ 2 at ½) and 1 below, where the stage stays at the
  level's resolution; the coarse taps then reach 5 cells, not 12
  pixels. Cells lie on the level's grid (`phase` is the plane's origin
  modulo the step), so tiles and binned planes of one level agree where
  they overlap, and the 16-pixel halo still covers the reach. This is
  He and Sun's subsampled guided filter (2015). The fine σ 1 blur is
  unchanged.
- **Texture's noise gate.** The band is scaled by `v / (v + (k σn)²)`,
  where `v = max(E[ℓ²] − μ², 0)` is the σ 4 window's variance and `σn`
  the noise model Sharpening's Masking already uses: 0.015 stop at ISO
  100, √2 per stop, times `√scale` on binned levels. This is a Wiener
  gain (Wiener 1949) with Lee's local statistics (Lee 1980): grain whose
  window holds about the noise model's variance is barely lifted, real
  texture well above it is lifted as before. `k` is 2 at the default.
- **Clarity's adaptive signal.** Clarity compares `μ + a (fine − μ)` with
  the base, not `μ`, with `a = min(0.7, v / (v + (5 σn)²))`: Lee's
  filter, a one-step guided filter (He, Sun and Tang 2013). Where the
  window holds detail, the signal follows the detail instead of a blur of
  it, so there is no cloud to paint; in flat or noisy areas `a` falls to
  0 and the signal is the blur, as before. The 0.7 cap keeps a bright
  halo from replacing the dark ghost beside isolated high-contrast lines.
  The edge fade, the midtone weight and the base are process 6's.
- **Texture ▸ Threshold** (0–100, default 50) scales `k` by `T / 50`: 0
  is process 6's ungated band, 100 gates up to 4 σn.
- **Clarity ▸ Size** (0–100, default 50) sets how wide "local" is: the
  base has `round(160 / s)` cells across, `s = 2^((S − 50) / 50)`, so 0
  is 320 cells, 50 the 160 of process 6 and 100 is 80. The session keeps
  the binned level a base is built from (`ClarityLevel`) and builds other
  sizes from it on the pool when a look first reads them (four at most,
  by white balance and blocks per cell; nearby sizes that round to the
  same blocks share one). render-core and thumbnails build the same base.
- **Defaults.** At Threshold 50 and Size 50 a process 9 look is
  `BASE_V9` exactly, so an untouched photo updated to process 9 gets the
  gate and the adaptive signal. Without Texture and Clarity a process 9
  stage takes the plain or masked passes and is process 6's bit for bit.

Measured on the CPU twin (exact) and the fixtures (`image-domain`'s
`process_nine_*` tests pin the synthetic ones):

- Demosaic-like grain at ISO 800: Texture +100 lifts its std by more
  than ×1.15 under process 6 and by less than ×1.08 under process 9;
  Threshold 0 gives process 6's lift back, and a medium texture above the
  grain still grows by more than ×1.15.
- The 2-px line at Clarity +100: the ghost beside it is −0.171 stop under
  process 6 and −0.047 under process 9, and its contrast 1.83 against
  1.94 stops (1.96 before Clarity).

**Settings and UI.** Schema 13 adds `detail.texture_threshold` and
`detail.clarity_size` (omitted at 50). They are registry controls with the
"Needs process 9" rule; Copy Settings carries them in Detail ▸ Presence;
`render_key()` and `edited_everywhere()` include them; `pwl render --set
detail.texture_threshold=…` takes them. The Develop panel was at its 13"
fit limit, so they take no row by default: a **Detail** disclosure toggle
on the Presence heading row opens two compact 20-px sub-rows (Threshold
under Texture's slider column, Size under Clarity's, indented 12 px)
inside the Presence section. Closed, it costs nothing; open, it adds
40 px and the panel scrolls like an expanded histogram. Its state is
remembered like a heading's (`develop.expanded=presence_detail` in the
layout file, the `develop.section` command). Closed with either control
off its default, the toggle shows the edited colour and "(changed)" in its
accessible description. On processes before 9 the sub-rows are disabled
and the Threshold row carries a compact **Update** button (Update to
Current Process), unless the heading already offers one. Before process
6 Presence itself is disabled, so its heading carries no toggle and the
sub-rows stay hidden even when another photo left the disclosure open.

**Cost.** Measured on the shared machine at load 45–84 (no quieter
window came), interleaved with main and the investigation's prototype:

- GPU, `spatial_bench` (48 tiles of 544², minimum ms, process 6 against
  process 9 in one binary, three rounds): Texture 32.8 / 36.9 / 36.6
  against 32.1 / 33.5 / 36.1 (about −2 %), Texture and Clarity 38.3 /
  45.9 / 45.6 against 38.8 / 37.9 / 39.2 (about −10 %), with Masking
  51.7 / 55.8 / 61.7 against 47.6 / 46.4 / 49.3 (about −15 %). The
  prototype's full-resolution gate cost +8 % over process 6, so the cell
  band makes process 9 about 17 % cheaper than it. `cell_mean` and
  `cell_row_mean` spell out their one or two pixels rather than loop to
  the uniform step; the loop cost about 15 %.
- Drag, `stage_bench` at 1:1 (median ms a tick, main against process 9,
  three interleaved runs): Presence on the K10D 37.8 / 31.8 / 38.2
  against 29.4 / 50.7 (one outlier) / 32.2, minimums 32.5 / 29.1 / 33.0
  against 27.6 / 30.8 / 29.0; on the X-Pro2 20.0 / 20.0 / 20.8 against
  24.7 / 24.6 / 18.4. Sharpening is unchanged (K10D 21–23, X-Pro2
  17–21 ms on both). Process 9 records four render passes a tile, not
  two, which adds about 6–8 ms of CPU a K10D tick in Metal's render-pass
  setup; at this load the K10D tick is CPU-bound. #152's 25 ms target at
  load 10–20 could not be checked here. Process 9's minimums average
  about 8 % below main's, so with main near 26 ms at that load (#152's
  estimate) it would land near 24 ms if the ratio holds; unverified.
  Folding the two cell passes into one compute pass is the next step if
  it does not; #184 did, below.
- Export (`pwl render`, Texture 30 and Clarity 50, full frame, four
  interleaved rounds at load 139–168): CPU time is unchanged (K10D
  8.0–8.4 s on both, X-Pro2 31.8–33.4 s on main and 32.5–32.9 s on
  process 9); wall time swung 2.6–10 s with the load.

**Bits.** Every earlier process is unchanged: their looks are `BASE_V6`,
their passes and pipelines are the ones they had (process 9's are in a
module of their own, `spatial_presence.wgsl`), and the pinned hashes and
#152's rolled-versus-unrolled test pass unchanged. Process 9's GPU and
CPU twins agree within the 2e-3 relative tolerance on Texture, Clarity,
Masking, Threshold and Size combinations at level scales 1, ½ and ¼,
planes at odd origins and both previews (`tiled_gpu.rs`, which also runs
process 9 looks through the rolled-versus-unrolled test); a 1:1 Develop
frame within one display code (`develop_view.rs`); and render-core and
thumbnails equal the CPU twin exactly (`render_core.rs`).

### Presence drag tick (#184)

Process 9 recorded four render passes a tile (rows, the two cell steps,
columns), and #181 left the K10D's 1:1 Presence tick at about 29–30 ms
against #152's 25 ms. A tile now records two render passes and one
compute pass, and every value is computed as before.

- **Fused rows.** `rows_presence_main` walks one tap loop over the
  widest of the reach, the fine radius and the mask reach (unrolled over
  `PRESENCE_REACH`), loading and preparing each tap once for every sum
  it feeds. Its targets are split: RGBA32F rows, an R32F fine band, and
  RG32F moments only when masked (an unmasked pipeline has no target
  there). This saves about 2.5 ms of GPU time a K10D tick.
- **Cell steps as compute.** `cell_rows_main` and `cell_columns_main`
  are dispatches in one compute pass, workgroups of 64 cells along a row
  or down a column. Each workgroup sums its cells and the 12 either side
  into workgroup memory once, and every tap reads them from there. The
  shared values are the sums before their division, which each tap
  still does. Sharing the divided means changed bits, because Metal's
  fast math folds the division into the tap's multiply. This saves about
  2.5–3 ms of GPU time and two render-pass setups a tile.
- **Held intermediates.** The last three process 9 runs' intermediates
  are held out of the pool, so consecutive tiles of a tick write
  distinct sets and the GPU need not finish one tile's columns before
  the next tile's rows. A tick uses about four sets of about 6 MB at
  544², within the pool's cap. A tick saves about 1 ms.
- **Requirements.** Process 9 now needs compute shaders, which every
  wgpu primary backend and GL 4.3 / GLES 3.1 have. A device without
  them fails the compositor's creation, as other unsupported devices do.
- **Tried and dropped.** These were bit-identical but slower on the M2:
  compute rows (with or without shared memory), the cells pass before
  the rows pass, eight held sets instead of three, and smaller submit
  batches. These changed bits: a compute columns pass, and fusing the
  columns' tap loops. `columns_presence_main` is therefore unchanged
  apart from reading the fine band from its own texture.

**Bits.** Every process renders the same bits. The evidence:

- The pinned hashes pass.
- A scratch sweep of 16512 GPU output hashes over every process, the
  kernel kinds, masks, previews, scales, origins and sizes is identical
  to main on the laptop's M2 and the Mac Studio's M2 Ultra.
- `tiled_gpu.rs` runs process 9's GPU-vs-CPU twin test and the
  rolled-versus-unrolled test.
- A new test, `batched_process_nine_runs_hold_their_intermediates_bit_for_bit`,
  checks that seven batched runs on planes wider and taller than a
  workgroup's run, masked and not, equal the runs submitted alone, and
  that they take the expected six sets.

**Cost.** `stage_bench` at 1:1, median of interleaved rounds, main
against #184, in ms:

| Machine | Load | K10D Presence | X-Pro2 Presence | Sharpening K10D / X-Pro2 | Export K10D / X-Pro2 |
| --- | --- | --- | --- | --- | --- |
| Mac Studio (M2 Ultra), 8 rounds | 2–11 | 12.07 → **9.79** (spread 12.03–12.11 → 9.62–9.86) | 7.99 → **6.27** (7.86–8.05 → 5.83–7.19) | 7.72 → 7.37 / 5.48 → 5.49 | 377 → 376 / 967 → 971 |
| Laptop (M2), 30 rounds in 4 runs | 34–132 | 31.6 → **27.05** (IQR 30.5–34.9 → 24.8–31.4; run medians 29.9 / 30.6 / 32.7 / 33.1 → 28.2 / 24.9 / 27.2 / 27.6) | 8 rounds, load 51–82: 20.50 → 20.81 (17.5–39.2 → 15.9–37.7) | unchanged within noise | unchanged within noise |

The laptop is GPU-bound. Recording is about 13 ms of CPU, and its GPU
clock swings with the other work, so only the interleaved ratio is
stable: about −15 % on the K10D. The Studio is CPU-bound and drops
about 19 % on the K10D and 21 % on the X-Pro2. At the loads available,
the laptop's median did not reach 25 ms reliably: one run read 24.9,
the others 27–28. #152's target was set at load 10–20, where main
was estimated near 26 ms; that is still to be measured.

### Vignetting, process 10 (#189)

Thomas: "Vignetting probably needs more than one slider: some vignettes are
small but hard, and depending on the image shape they might have different
shapes." Two controls answer it: a manual lens correction for lenses the
embedded profile does not cover (the K10D, manual lenses, an over- or
under-correcting profile) and a creative post-crop vignette. Both are this
project's own shapes (`image_domain::vignette`); nothing is taken from
another editor's code.

- **Shape.** Both measure a distance `d` from a centre in frame-centred
  coordinates, 1 at the frame's corners: `d = (|sx·Δx|ⁿ + |sy·Δy|ⁿ)^(1/n)`.
  Roundness blends the axis scales between the ellipse through the frame's
  corners (the frame's aspect) and a circle; for the post-crop vignette,
  negative Roundness raises `n` towards a rounded rectangle. `d` is clamped
  before the falloff, so an offset centre cannot lift the far corner
  without bound.
- **Falloff.** `f(d) = (1 − h)·d^p + h·(S(d) − S(0))/(S(1) − S(0))`: a power
  law that reaches ½ at the midpoint (`p = ln ½ / ln m`), blended by
  Hardness `h` into a smoothstep band around the midpoint that narrows as
  `h` rises. 0 at the centre and exactly 1 at the corners, monotonic. That
  covers soft, wide fall-off (Hardness 0) and the small, hard vignettes
  of a hood or a stacked filter (Midpoint high, Hardness high).
- **Lens ▸ Vignetting (process 10).** Amount −100…100 (−200…200 since
  #204, as Vignetting Correction), Midpoint, Hardness,
  Roundness (0 frame-aspect ellipse … 100 circle, default 100: lenses are
  round) and Centre X/Y (−100…100 % of the half-size, in the EXIF as-shot
  frame, so "up" is up whatever the orientation). The gain is
  `2^(amount/100 · 2 · f(d))`: +100 lifts the corners exactly 2 EV, which
  ui.inspect reports as `lens.vignetting.corner_ev`. At the defaults
  (Midpoint 50) `f(d) = d²`, the shape of the GFX 50R's embedded profile.
  It is scene-linear, in the developed (stored, sensor) frame, before
  exposure, and multiplies on top of process 5's profile gain, so it
  works with the profile on or off, or without one.
- **Placement.** The issue suggested the source stage. The gain is applied
  in the final pass instead, at each pixel's stored point before
  exposure. It is position-only, so this is the same image as a
  source-stage gain, but no stage re-runs while it is dragged: a source
  re-develop costs about 11 ms a tile, the final pass well under a frame.
  Regions, tiles and binned levels evaluate the same point, so they stay
  exact; the GPU and CPU twin agree within a code. It is process-gated:
  under processes 1–9 the controls are disabled ("Needs process 10") and
  ignored, and process 10 at Amount 0 is process 9 byte for byte (the
  pinned hashes are unchanged; render-core's export and the GPU's fitted
  and 1:1 Develop frames, the latter with Presence through #184's fused
  passes, are compared in `render_core.rs` and `develop_view.rs`).
- **Post-crop vignette (Effects).** Amount −100…100 (−200…200 since #204,
  as Post-Crop Vignette; negative darkens),
  Midpoint, Roundness −100…100 (0 the ellipse through the crop's corners,
  100 a circle, −100 nearly the rectangle), Feather (the transition's
  width), Highlights and, since #197, a Style. It is relative to the crop
  on screen (`output_clip`) and to the export's frame, so it follows a
  crop as a frame around the picture does. The default style, Exposure, is
  a scene-linear exposure offset of up to ±2 EV before the tone controls
  (see [the exposure vignette](#the-exposure-vignette-and-the-reusable-mask-197)).
  The Paint style is #189's original vignette, display-referred: the last
  step of the final pass, after the LUT; darkening scales linear light
  towards black and lightening blends towards white, and its Highlights
  spares bright pixels from darkening (a smoothstep over luma 0.5…1). It
  is not a process change: it is off by default, applies under every
  process and is an exact no-op at Amount 0 in either style.
- **Previews.** Holding Option (Alt) while dragging any Lens ▸ Vignetting
  slider shows its falloff in greys (black at the centre, white where the
  corners get the full amount), and the Effects vignette's Amount,
  Midpoint, Roundness or Feather its mask, as Sharpening's Masking and
  Presence's detail do. Since #197 a drag without Option renders the photo
  with the new shape (#189 previewed the shape sliders on every drag), and
  the preview follows Option during the drag: pressing it mid-drag shows
  the preview, letting go shows the photo. `view.detail_preview` takes
  `falloff` and `vignette`. The previews are not edits; the histogram and
  spot overlays pause while they show.
- **UI.** Develop ▸ Lens gains a **Vignetting** disclosure in its heading
  row (closed by default, id `develop.section.lens_vignetting`) over six
  compact rows; the profile checkbox is shortened to **Profile
  corrections** to make room. A new **Effects** section (the future home
  of grain, #188) holds the vignette's Amount, with its shape behind an
  Effects **Detail** disclosure. Effects and Transform start collapsed so
  the 13" panel still fits with the new heading (slack 9 → 38 px); a
  collapsed Effects heading names a changed vignette (and "(Paint)" for
  a painted one, #197). The vignette's Style menu heads the Detail
  disclosure, so it costs the 13" panel no row while closed. The crop tool's
  panel (#177) shows Lens's profile and Distortion but not Vignetting, and
  no vignette: neither is geometry. Copy Settings copies Lens ▸
  Vignetting with Lens and the vignette with Effects; Reset Geometry
  keeps them. #204 renamed both and moved the disclosure out of the
  heading row (see [below](#vignetting-range-lens-groups-and-the-scroll-gutter-204)).
- **Measured** (corner patches against the centre, linear light, 2048 px
  `pwl render`; content included): K10D, no profile, +0.35 EV plain,
  +1.23 EV with Vignetting +50, −0.64 EV with a −50 post-crop vignette;
  GFX 50R with its profile, −3.47 EV plain, −2.59 EV at +50, −4.46 EV with
  −50. A uniform plane darkened by a synthetic vignette is flattened to
  within one code by the matching correction on the GPU and the CPU twin,
  and a uniform plane without one stays exactly uniform
  (`tiled_gpu.rs`); render-core's binned thumbnail render with both
  vignettes on stays within its existing tolerance of the exact render
  (`render_core.rs`).
- **Cost.** Drag ticks re-run no stage (`stage_bench`'s
  `vignetting_drag_frame`: `stage_runs` source, linear and spatial 0): a
  Lens ▸ Vignetting tick with the post-crop vignette on took 6.2 ms wall
  and 0.33 ms CPU on the GFX 50R and 4.8 ms / 0.38 ms on the K10D, against
  3.2–6.2 ms for a plain exposure tick (this was measured at a load
  average of about 120 on the M2, so the wall times are mostly
  contention; the CPU times are the signal). In an export, the CPU final
  pass costs about 136 ns a pixel on one core without vignettes (exactly
  the old path: render-core skips the vignette code while both are off),
  +40 ns with Lens ▸ Vignetting, +70 ns with the post-crop vignette (its
  sRGB decode and re-encode) and +97 ns with both: about 1 s of summed CPU
  on a 10 MP K10D export (+21 % of its 4.6 s) and 5 s on the 51 MP GFX
  (+18 % of 28 s), spread over the strip workers.

### Noise-aware sharpening, process 11 (#176)

Process 6's default sharpening has a fixed noise threshold (0.03 stops at
Detail 25, two noise deviations at ISO 100), so at high ISO it sharpens the
noise: on flat patches process 10 lifts the luminance noise by about ×1.19
at ISO 400, ×1.49 at 1600 and ×1.6 at 3200. Process 11 masks the default
sharpening against the noise the ISO adds, with the same noise model as
Texture's gate (#172).

- **The automatic mask.** `EdgeMask::auto` (2 in `BASE_V11`, 0 before)
  sets a floor under Masking's centre: `c = max(c_Masking, 2 · 0.015 ·
  √(2^stops − 1) · √min(s, 1))` stops, `stops` the ISO's above 100 and `s`
  the level scale, mapped by Masking's `smoothstep(0.5 c, 1.5 c, ·)` on
  the local standard deviation of `ℓ`. `√(2^stops − 1)` is the noise the
  ISO *adds* to base ISO's (variance grows by 2 a stop): at ISO 100, below
  it and for unknown ISOs the floor is 0, the mask stays off and the
  kernel is process 10's bit for bit; base ISO's own noise is already
  what process 6's threshold was tuned for. `√s` is #172's measured fall
  of the noise on binned levels, so Fit and 1:2 previews are masked about
  as much as the pixels they show. Masking's own centre is unchanged and
  does not follow the level, so with Masking on and at base ISO process
  11 is process 10 at every level; above the floor Masking takes over.
- **Why a mask, not a scaled threshold.** Scaling the unsharp mask's
  per-pixel threshold with the noise (soft or garrote shrinkage of `ℓ −
  blur`) was tried first: a one-stop lens-blurred edge's detail peaks at
  about 0.09 stops, two noise deviations at ISO 1600, so holding noise to
  ×1.1 that way kept only 64–72 % of a one-stop edge's acutance and
  76–94 % of a two- to three-stop edge's at ISO 1600–3200 (numpy
  prototype). The edge mask looks at the local contrast over a window,
  where a one-stop edge stands about four noise deviations clear, so the
  same ×1.1 keeps nearly all of it. The factor 2 is Texture's gate's;
  1.5 also met ×1.1 (about ×1.09) with no margin.
- **No new pass.** The masked pipelines (plain, rich and presence, rolled
  and unrolled) already existed and are parity-tested; process 11 only
  chooses them above base ISO. Thresholds are constant per level, so tiles,
  regions and binned levels stay exact. The mask preview (Option-drag on
  Masking, View ▸ Show Sharpening Mask) shows the automatic mask at high
  ISO even at Masking 0.
- **Measured** (`raw-loader`'s `sharpening_noise_probe`: flat-patch noise
  as the deviation of `ℓ` about its 7 × 7 mean on the flattest mid-tone
  16 × 16 blocks, edge contrast as `ℓ`'s gradient along the unsharpened
  capture's on the 5 % with the most structure, both against Amount 0;
  ISOs above the file's simulated by adding the model's extra noise in
  `ℓ`): on the K10D and GFX 50R fixtures (ISO 100), noise ×1.19/1.19 →
  ×1.01/1.03 at ISO 400, ×1.50/1.49 → ×1.005/1.01 at 1600 and ×1.62/1.61
  → ×1.005/1.008 at 3200, keeping 99–100 % of the edges' sharpening. On
  Thomas's photos at their own ISOs (GFX 50R 100–640, X-Pro2 400, XF10
  200) process 11 lifts noise ×1.00–1.06 where process 10 lifts it
  ×1.01–1.18, edges keep 99–100 %. Fine, low-contrast detail near the
  noise is the trade: at a simulated ISO 3200 two GFX photos whose
  strongest structure is soft keep 55–62 % of process 10's (small) edge
  gain. Two cases stay above ×1.1, both at low ISO where the floor is
  small: the X-Pro2 fixture's painted texture (×1.17 at ISO 500, ×1.20
  in process 10) is texture, not noise, and the XF10's ISO 200 shadows
  (×1.15, ×1.16 before) are noisier in `ℓ` than the model's single
  number. The model's noise does not yet depend on brightness.
- **Cost.** Above base ISO the default sharpening runs the masked passes:
  on the Mac Studio, 48 tiles of 544² at ISO 1600 take 8.05 ms of GPU
  against 7.33 ms (`spatial_bench`, medians of 41), and with Texture and
  Clarity on the masked presence pass costs about the same as before
  (10.1–10.7 ms against 10.1 ms).
- **Look stability.** Pre-alpha, so process 11 may change how existing
  photos look (#199): it does so only above base ISO, only by sharpening
  flat areas less, and only for photos moved to it with **Update to
  Current Process**; new photos get it.

### Hue-preserving highlight reconstruction, process 13 (#213)

On Thomas's DSCF1753 (GFX 50R) lowering Exposure and Highlights turned a
band of bright blue sky cyan, globally and with masks alike. Bisected by
stage on the 1:1 render (Exposure 0/−1/−2 × Highlights 0/−50/−100, hue as
the saturation-weighted mean over the band and over the clear sky above):

| Stage | Band | Clear sky |
|---|---|---|
| Scaled camera RGB (white level 1) | r 0.38, **g 1.00 (clipped)**, b 0.94 | r 0.31, g 0.85, b 0.79 |
| White balance (as shot 1.75, 1, 1.64) | 0.66, 1.00, 1.54 → 220° | 212° |
| Highlight reconstruction, process 2 | **0.66, 1.54, 1.54 → 172°** | unchanged |
| Camera matrix to linear sRGB (rows sum to 1), DR baseline (DR 100 %: none) | hue kept | hue kept |
| Exposure, Highlights (gains on the pixel), base curve (hue-preserving max/min map) | 172–177° | 211–217° |

So the cause is process 2's reconstruction (#54), before the camera
matrix: it blends every channel in the roll-off (0.9–0.99 of the white
level) towards the pixel's brightest white-balanced channel, which is right
when all three clip (neutral, not magenta) but here lifts a clipped green
all the way to an *unclipped* blue: camera cyan. The base curve's shoulder
desaturates the near-white band at Exposure 0, which is why it showed only
when Exposure or Highlights pulled it down the curve. Nothing later
(matrix gamut, DR roll-off, tone step, base curve, output transform)
turns the hue.

Process 13 adds `HighlightMode::ReconstructHue`:

- **Floor.** A channel `c` in its roll-off (weight `w_c`, the same
  smoothstep from 0.9 to 0.99) moves towards a floor the pixel's other
  channels imply. Green lies between red and blue in wavelength, and for the
  smooth spectra of daylight, skies, clouds and most surfaces its response
  is close to the geometric mean of theirs (on DSCF1753's unclipped sky
  `√(r·b)` is 0.843 where green measures 0.849), so green's floor is
  `max(g, √(r·b))`. Red and blue are the ends of the spectrum, so theirs is
  `max(c, min(others))`. A clipped channel therefore never ends below both
  others (no magenta), and a neutral highlight stays neutral.
- **On to neutral as the others clip.** The target moves from the floor
  to the brightest channel by the smaller of the other two channels' own
  roll-off weights: `target = floor + min(w_a, w_b) · (max − floor)`, `out =
  c + w_c · (target − c)`. A fully clipped pixel is still neutral at the
  brightest channel, and every term is continuous and non-decreasing in the
  scaled values, so brightening a colour through the clip never jumps or
  darkens a channel.
- **Why the geometric mean.** The first version floored green at
  `min(r, b)` too. It fixed the band (212.8°) but left lavender fringes
  (about 240°) where the demosaic interpolates a clipped green to 0.93–0.97
  (inside the roll-off): white-balanced red then exceeds green, and camera
  `R ≥ G` with high blue is purple in sRGB. Flooring at the mean of red and
  blue undershot (206–209°). The geometric mean lands within about 1–2° of
  the clear sky everywhere: 97 % of DSCF1753's saturated near-clip pixels
  fall in 210–220°, against 7 047 at 240–250° with the next-best floor.
- **Measured** (DSCF1753, process 11 → 13, before #167 landed; see the private quality page
  `p213`): the band 172–177° → 211.3–218.6° at all nine settings, with the
  clear sky 211–217° (unchanged); the lower sky near the clouds 175° →
  212–216°; #198's edit (Exposure −0.8, Highlights −50, Saturation +25)
  177.6° → 211.1°. DSCF8407's overcast sky behind leaves loses a cyan cast
  too (193.6° → 213.3°). Synthetic regression tests replay the band with
  DSCF1753's multipliers and matrix (`a_blue_sky_whose_green_clips_stays_blue`:
  process 2's rule shifts the hue −47°, process 13's at most −1.7° up to
  1.4× past the clip) and the low-green demosaic case
  (`a_sky_green_read_inside_the_rolloff_stays_blue`).
- **Trade-off.** A light whose red *and* green clip while blue does not
  (a lamp, a sunlit gold surface) was lifted to `R = G` (yellow-green) by
  process 2; process 13 keeps both at their clip levels until blue clips
  too, so below Exposure 0 it reads orange rather than yellow-green. The
  true red-to-green ratio is lost either way; neighbourhood-based colour
  propagation remains the long-term answer (technology register).
- **Exactness.** The rule is per pixel and runs where process 2's did, in
  `WorkingCalibration::apply`, which the whole-frame develop, regions,
  binned levels (on block-averaged camera RGB, as before) and X-Trans all
  share, so regions, tiles and binned levels are exact and the develop has
  no GPU twin to keep in step. Pixels with no channel at 0.9 of the white
  level return the white-balanced value bit for bit, so photos without
  near-clip highlights render process 12's bytes. Processes 1–12 and every
  pinned hash are unchanged.
- **Look stability.** Pre-alpha, so process 13 may change how existing
  photos look (#199): only pixels with a channel near clip, only by keeping
  their hue, and only for photos moved to it with **Update to Current
  Process**; new photos get it. It builds on process 12 (#167, lateral
  chromatic aberration), which it keeps.

### DNG rendering, process 14 (#284)

Apple ProRAW records how Apple renders it: a `ProfileGainTableMap` (a
local tone map, DNG 1.6, or `ProfileGainTableMap2` in IFD0, DNG 1.7) and
an embedded camera profile with a `ProfileToneCurve`. #279 developed the
linear frame without either, so ProRAWs came out flat and bright against
Apple's own preview.

- **Gain map** (`raw_loader::gain_map`). Written from the DNG
  specification and the DNG SDK's order of operations. Per pixel, a weight
  from its linear ProPhoto RGB (`MapInputWeights` over r, g, b, min, max)
  is scaled by `2^BaselineExposure`, then clamped to 0..1, then raised to
  the map's gamma; it picks a gain in the table, interpolated over the table and
  bilinearly over the grid at the pixel's centre relative to the active
  area. It applies after the lens vignetting gain and before the baseline,
  in the whole-frame develop and regions (bit-identical, pinned) and binned
  levels (gain at the block's centre).
- **Baseline under a map.** The SDK's exposure ramp is linear. With #279's
  roll-off on top of the map, Thomas's 13 Pro files (BaselineExposure
  +2.3 to +4.5 EV) had their highlights compressed twice and sat low
  against Apple's preview; with a plain gain the 95th percentiles land
  within 0.03 of it on 8 of 9. Without a map the roll-off stays.
- **Embedded profile** (`camera_profiles::parse_dng`,
  `CameraMetadata::embedded_profile_stage`). Parsed from IFD0 like a DCP,
  interned once per content, and bound when the photo has no profile of
  its own; a chosen profile replaces it. Three-channel frames with a tone
  curve only. Its `BaselineExposureOffset` is not applied again (the
  file's baseline already includes it), and a profile with forward
  matrices is skipped when the file's `AnalogBalance` is not unity (the
  forward matrices assume the unbalanced camera space).
- **Reference.** Core Image's `CIRAWFilter` with local tone mapping on
  matches the embedded previews (correlation 0.98–0.999) and uses the map
  (a constant-1 map renders as local tone mapping off). With a constant-1
  map our base develop equals Core Image's on the iPhone 12 Pro. Against
  the embedded previews, at 1024 px, luminance cube-root correlation and
  mean ratio:

  | File | Process 13 | Process 14 |
  |---|---|---|
  | CC0 iPhone 12 Pro (corpus) | 0.950, +0.01 EV | 0.996, +0.01 EV |
  | Thomas's iPhone 13 Pro, 8 of 9 | 0.915–0.988, +0.30 to +0.66 EV | 0.993–0.998, −0.07 to +0.09 EV |
  | Thomas's iPhone 13 Pro, the 9th | 0.945, +0.22 EV | 0.980, −0.44 EV (Core Image: −0.45 EV) |

- **Not covered.** Under process 14 a JPEG XL-compressed ProRAW is
  decoded tone-mapped by rawler/jxl-oxide, so neither stage binds for it
  (`dng::jpeg_xl_compressed`): on the CC0 iPhone 15 Pro the map on top of
  that tone map rendered +1.29 EV, against −0.18 EV without it. Process
  15 decodes it scene-linear and lifts the exclusion (#290, below). Auto
  tone still measures through the base curve.
- **Profile choice (#293).** While the embedded profile can bind, the
  Profile menu starts "Embedded (<name>)", then "None", then the camera's
  profiles. Without a choice the embedded profile renders, and the menu
  and the collapsed summary show "Embedded (<name>)", so every existing
  edit renders as before (its stored settings and render key unchanged).
  Choosing *Embedded* stores `{"embedded":true}`: the same render, now
  pinned, so it survives a sync or preset onto another photo. *None*
  stores `{"embedded":false}`: PWL's own colour, without the embedded
  profile. It drops the profile only: the ProfileGainTableMap is Apple's
  local tone, not colour, and stays (a named profile keeps it too), so
  *None* under process 14 is not process 13's render. A named profile
  clears either. Without an embedded profile the menu's "None" still
  clears the choice, as before. `develop.profile.set` takes "embedded"
  and "none"; a null `name` clears the choice. `pwl --profile embedded`
  chooses it, and `--profile off` (or `none`) is now the explicit *None*.
  Develop settings schema 24 adds the field; older documents have none
  and render as before. Lightroom's "Embedded" profile imports as
  *Embedded*, approximated, since PWL renders one only for a LinearRaw
  DNG under process 14 and later.
- **Look stability.** Process 13's develop of the CC0 fixture is pinned
  unchanged; CFA files render the same bytes under 14. Existing edits
  keep their process until **Update to Current Process**.

### Scene-linear JPEG XL, process 15 (#290)

ProRAW from the iPhone 14 Pro on may store its LinearRaw frame as JPEG XL
tiles. rawler 0.7.2 decodes them with jxl-oxide 0.12 into the header's
encoding (linear, Rec. 2100 primaries, D65), and for an XYB frame whose intensity target
is above 255 nits (Apple: 1000) jxl-color first tone maps it, Rec. 2408
from the target to 255 nits, then gamut maps it. The samples PWL
develops were therefore a display rendering: mid-tones about 2 EV
bright and highlights compressed, with the gain map and profile left off
under process 14 because they would apply on top.

- **Decode** (`raw_loader::jxl`). From process 15 the tiles are decoded
  again, asking jxl-oxide for the XYB samples, and inverted exactly as
  jxl-color inverts them (cube-root bias, cube, inverse opsin matrix),
  scaled by `255 / intensity_target`, then one 3×3 matrix (f64, D65)
  from sRGB to the header's primaries. Only frames whose header says
  linear RGB, D65, are taken this way; any other keeps rawler's decode,
  without the map and profile, under every process. A lossless (non-XYB)
  frame with such a header is scene-linear as rawler decodes it
  (jxl-oxide's transform to its own header is a no-op): it is not decoded
  again and keeps no tile bytes, and from 15 takes the map and profile. A
  fork or patch of rawler was not needed: the tiles are re-read from the
  raw IFD, decoded on every core, and the result replaces rawler's
  samples. This first cost +0.49 s and about +145 MB transient on the CC0
  iPhone 15 Pro; #296 removed it (below).
- **One decode (#296).** When the process is known
  (`RawDecoder::decode_as`: render-core, the Develop view, the preview
  worker), a process 15 open has rawler read a proxy of the file: the raw
  IFD's `Compression` set to 1 and every tile pointed at one appended
  block of zeros, so rawler reads every tag as from the file (geometry is
  exact, unlike #285's 1×1 proxy) and allocates the frame without
  decoding a codestream; `jxl.rs` fills it scene-linear, in bands of 64
  rows a tile. The fingerprint, which is catalog identity and the grain
  seed, keeps rawler's tone-mapped samples: each of its 4,096 is
  tone-mapped beside the linear decode through jxl-color's transform on
  its 8-aligned block of 8 pixels, which jxl-color's SIMD steps (chunks
  of 8 and 4 from a plane's start, a scalar tail) take exactly as within
  the tile. A tone-mapped open stays rawler's, which is faster at it
  (0.47 s against 0.65 s here), so process 14 and earlier run main's code.
  `inspect` reads the proxy too. Strips, non-`LONG` tables and frames
  with a linearization table or interleave factors (which rawler applies
  after decoding) are not proxied. Such an XYB frame is no longer taken
  as a JPEG XL frame at all (#290's decode would have misplaced it); a
  lossless one still is, never decoded again, and keeps process 15's gain
  map and embedded profile. A codestream that does not fill its tile
  exactly (only the last strip may be short) fails the decode, as
  rawler's does, rather than leaving the proxy's zeros or writing over a
  neighbour's rows. On the 15 Pro: a scene-linear open 1.05 →
  0.48 s and about 690 → 585 MB peak; a 256–2048 px render 1.33–1.43 →
  0.78–0.88 s and 876–890 → 732–772 MB; the Develop view's first draft
  1.17–1.19 → 0.63 s and 979–984 → 880–899 MB; `inspect` 0.48 →
  0.05 s. Every develop is the same bytes (corpus pins at 14 and 15, and
  the corpus also decodes for each pinned process and requires the same
  checksum and fingerprint).
- **Precision.** u16, as the file: the step is 0.29 codes rms against
  2–7 codes of local noise in the darkest blocks. Negatives (lossy
  out-of-gamut) clamp to 0 and values above white to white; nothing
  wraps. The 15 Pro has neither.
- **Caching.** The decoding is part of `DevelopOptions`, so
  `MosaicSource::develops_as` fails across it and a tone-mapped frame
  never serves a process 15 render or the reverse (tested). The
  compressed tiles (about 8 MB for 48 MP) stay with an XYB frame, so a reused frame
  switches decoding in place; back to tone-mapped is rawler's bytes
  exactly. `CameraMetadata`'s gain map and embedded profile follow the
  decoding, so every caller that binds them from the source's metadata
  gets them only for a linear frame.
- **Accuracy.** At 1024 px, cube-root luminance correlation and mean
  ratio on the CC0 iPhone 15 Pro, the only JPEG XL ProRAW available
  (Thomas has none):

  | Reference | Process 14 | Process 15 |
  |---|---|---|
  | Core Image (`CIRAWFilter`, local tone mapping on) | 0.970, −0.06 EV | 0.9995, +0.00 EV |
  | Apple's embedded preview | 0.966, −0.18 EV | 0.9987, −0.12 EV |

  Core Image against the preview is 0.9991, −0.12 EV.
- **Tests.** A synthetic JPEG XL LinearRaw DNG (four cjxl tiles of a
  known log ramp and colour bands, lossy and lossless, plus a lossless
  sRGB tile, `crates/raw-loader/fixtures/jpeg-xl`)
  checks the decode against the source values, the gain map and profile
  binding under 15 only, the region against the whole frame, and reuse
  across processes; the corpus pins the 15 Pro's develop at 14 and 15.
- **Look stability.** Process 14's develop of the 15 Pro is pinned and
  unchanged; existing edits keep their process until **Update to Current
  Process**.

### CRW ISO, process 16 (#288)

rawler gives a Canon CRW no EXIF, so its `CameraMetadata::iso` was `None`
and the spatial stage denoised every CRW as base ISO: chroma noise
reduction at its ISO 100 radius, Texture's noise gate and sharpening's
Masking at base ISO's noise and, from process 11, no automatic edge mask,
whatever the capture's ISO. Info already showed the CIFF ISO
(`crw::exposure`, `ShotInfo`'s `BaseISO` × `AutoISO`, ExifTool's
composite), but the develop did not use it, since that would change the
look of every edited CRW.

- **The ISO.** The decoder keeps the CIFF ISO apart, in
  `CameraMetadata::maker_note_iso`, set only when EXIF records no ISO
  (so only for CRWs); `iso` stays the EXIF value. `raw_loader::MakerNoteIso`
  decides whether it stands in: `Ignored` for process 15 and earlier,
  `Fallback` from process 16 (`ProcessVersion::denoises_by_maker_note_iso`).
- **Where it binds.** The choice rides in `DevelopOptions::maker_note_iso`
  (not a develop choice: the raw develop is unchanged) so a `MosaicSource`
  opened for a process sets its camera's `iso` before anything reads it.
  Both readers of the ISO, render-core's final renders and the preview
  session's spatial stage, take it from the source's metadata, so the
  viewport, thumbnails, offline previews and exports agree. A process
  change already reopens the source under a new `SourceId`, and
  `MosaicSource::develops_as` keeps a process 15 CRW source from serving a
  process 16 render or the reverse (`RenderError::SourceProcess`, tested);
  for a file with an EXIF ISO the choice changes nothing and is ignored.
- **The effect.** Only the spatial stage's ISO changes: chroma noise
  reduction widens 0.75 px a stop above ISO 100 (σ 1.75 px at ISO 200,
  the 4 px cap from ISO 1600), process 11's edge mask turns on
  (`0.015 · √(2^stops − 1)` stops), and the noise the spatial stage
  expects, `0.015 · 2^(stops/2)` stops, rises: Texture's gate (#172) then
  passes less of a high-ISO CRW's fine band, and a Masking the user set
  holds sharpening off more of its flat areas. A CRW at ISO 100 or with no
  `ShotInfo` ISO renders process 15's bytes exactly, as does every other
  file. Measured on full-size default renders, flat areas: the CC0 10D
  CRW at ISO 200 loses 22 % of its 9×9 chroma noise and keeps its
  luminance; four of Thomas's 10D CRWs lose 21 % (ISO 200), 32–43 % (ISO
  800) and 62 % (ISO 1600) of it, with the sharpened luminance noise down
  12–16 % at ISO 800 and 23 % at ISO 1600; the corpus's ISO 100 CRW is
  byte-identical. The wider chroma kernel costs what it costs any camera
  at that ISO: a full 6 MP render took 0.40 s at ISO 200 and 0.5–0.6 s at
  ISO 800–1600, against 0.3 s before (M2, release).
- **Look stability.** The 10D CRW's develop pin (`0xdf1f_a24b_00b0_9dbb`)
  is unchanged; edited CRWs keep their process until **Update to Current
  Process**.

### Floating-point and very large LinearRaw DNGs (#285)

#279 left two kinds of LinearRaw DNG unsupported: float samples (HDR
merges) and frames over rawler 0.7's allocation limits (500 million
samples, 50,000 a side). The second is the case that matters: about 200 of
Thomas's Epson V700 and LS-50 film scans are LinearRaw DNGs, and the
largest V700 ones, 13920×14095 RGB 16-bit, are 588 million samples
(1.2 GB uncompressed, no embedded preview).

- **Float.** `linear.rs` reads `f32` samples beside `u16`: white 1.0 and
  black 0 as in the DNG SDK, never clipped (values past white are scene
  highlights) and so never reconstructed: process 13's hue-keeping
  reconstruction, which starts at 0.9 of white, would neutralise them (the
  demo's synthetic merge showed hard edges where a channel crossed white).
  A sample that is not finite reads as black. Integer frames
  are read exactly as before (the same arithmetic, the same clip
  thresholds); every pinned develop is unchanged.
- **Reduced decoding** (`raw_loader::large`). rawler cannot decode part of
  a frame, and maps the whole file, so a frame over its limits is read
  around it. rawler reads the metadata from a proxy (the file's bytes
  except the raw strips, which stay zero and unallocated, with the raw
  IFD's size patched to 1×1 and its crop tags hidden), and the frame is
  read from the file in 4 MiB runs of rows into k×k block means, the
  active area and default crop scaled by k. k is the smallest from 2 that
  fits rawler's limits and 400 MB of decoded samples. The catalog and the
  develop both see the reduced size, so edits, crops and exports are of
  that frame; `CameraMetadata::decode_reduction` records k. Tiling the
  develop over the full-resolution frame would keep every pixel, but
  rawler would still need to read the frame, and the export of a
  13920×14095 frame alone is 2.4 GB of working RGB; a film scan at half
  its scanned resolution (6960×7048, 49 MP for the V700) keeps more than
  the film resolves at that scale.
- **What is read reduced.** LinearRaw, one or three samples a pixel,
  uncompressed chunky strips of 8- or 16-bit integers or 32-bit floats,
  one black level per channel, no linearization table: what film scanners
  write. Every `.dng` is probed (its header and IFDs only; other formats
  are never read reduced), since a frame can be over 50,000 samples a row
  in a file under 500 MB. Any other frame over the limits stays
  unsupported, with the reason in the message. The probe and the reduced
  read run inside the decoder's panic containment, like rawler.
- **Measured** (release, M-series laptop, a copy of Thomas's largest V700
  scan): inspect 0.28 s and 40 MB peak (it decoded the whole frame
  before, and panicked); `pwl render` at full size 3.7 s and 0.94 GB peak,
  at 2048 px 1.4 s and 0.54 GB. His smaller V700 and LS-50 DNGs, under the
  limits, take the old path.
- **Re-read.** `library_index::SUPPORT_VERSION` 3 reads every photo indexed
  as Unsupported again once, so these open without a rescan by hand.

### The exposure vignette and the reusable mask (#197)

Thomas, on #189's vignette: "It looks to just be a dark/white overlaid
mask? That might work for darkening an image, but for brightening it I'd
like vignetting to actually raise the exposure level (preferably in a
clever way) of the parts exposed by the mask." The Effects vignette's
default style is now an exposure change under its mask.

- **Where.** In the final pass, on the exposed scene-linear values (after
  `2^EV` exposure and process 10's lens vignetting), before black & white,
  the tone controls, the tone curve and the LUT. Like exposure, it is a
  per-pixel gain that keeps hue (every channel is scaled alike), so the
  tone controls, the curve and an F-Log LUT see an exposure-shifted scene
  rather than a painted picture. The shape and placement are the Paint
  style's (`RadialMask` over the cropped frame), so nothing about the
  shape sliders changed.
- **Offset.** `e = 2 EV · amount/100 · mask`. The gain is measured on the
  pixel's largest channel `u` as a fraction of white (`LOCAL_WHITE`, 1.0
  in exposed scene-linear, where the raw clips and the base curve shows
  about 98 %).
- **Brightening with highlight protection.** With `g = 2^e` and a knee
  `p = 2^(1 − highlights/100)`: `gain = g / (1 + (gᵖ − 1)·uᵖ)^(1/p)` below
  white, 1 at or above it. It is a family of soft-clip
  curves that map 0…1 onto 0…1: deep shadows gain the full offset, mid
  grey about 1.7 EV of +2 EV (1.4 EV with Highlights 100, the softer
  knee), and nothing below white is pushed past it, so brightened corners
  roll off through the curve and add no clipping. Pixels already at or
  over white are left alone. It is monotonic in `u`, so no inversion.
- **Darkening keeps the Highlights control's intent.** `gain =
  2^(e · (1 − highlights/100 · S(log₂ u)))`, where `S` is a smoothstep
  from mid grey (log₂ 0.18) to white: at Highlights 0 the whole edge goes
  down by the full offset (exactly ¼ at −100 in the corners); at 100 a
  bright sky in the corner keeps its exposure while the shadows and mid
  tones darken. Also monotonic.
- **Amount 0** is no field at all, so it is an exact no-op under every
  process in both styles (`tiled_gpu.rs`'s off case, render-core's
  process-10-at-zero test).
- **No process gate (decision).** The vignette is an Effect, outside the
  develop process (it applies under every process, like the LUT). Schema
  15 adds the style and migrates every schema 14 document with a non-zero
  vignette to Paint, which is #189's code path unchanged, so no existing
  photo changes ([Look stability](#look-stability-199): "no silent
  changes" for effects outside the process); new vignettes, and
  schema 14 documents at Amount 0, get Exposure. A process bump would
  instead have kept two meanings of the same setting alive. The render key
  changes only for migrated documents (they gain `"vignette_style":
  "paint"`), which just re-renders their cached previews once.
- **Reusable piece for #198.** `image_domain::mask` holds the radial shape
  (`RadialShape`), the mask (`RadialMask`: a shape plus its smoothstep
  transition), the local exposure (`LocalExposure`: stops plus highlight
  protection) and the two together (`MaskedExposure`). The post-crop
  vignette is a `MaskedExposure` whose mask is resolved over the crop;
  local masks (#198) can place the same piece anywhere and add brushes or
  gradients as other mask kinds. `viewport-renderer/src/mask.wgsl` is the
  WGSL twin (`radial_mask`, `local_exposure_gain`), prepended to the
  tiled shader, and takes the pieces' `uniform()` values directly.
- **Measured** (`pwl render --size 1200`, corner patches against the
  centre in linear light, and the share of pixels with a channel at 255 in
  the outer ring, d > 0.75; private before/after in
  `~/Desktop/pwl-quality-check/p197`): at +50, #189's vignette moved the
  corners +2.3…+5.4 EV (it blends towards white, so it reads as fog), the
  exposure vignette +0.9…+1.05 EV; at +100, 4.8–6.0 % of the outer ring
  clipped with Paint and 0.00 % with Exposure (the GFX 50R DSCF1753, with a
  bright sky, kept its 0.05 % unchanged). At −50 both darken about 1 EV
  (Exposure −1.0…−1.1, Paint −0.98); at −100 Paint crushes the corners
  (−6 to −7 EV, near black) and Exposure is the stated −2 EV (−2.0…−2.2).
  Paint renders byte for byte as main's vignette on all five test photos
  at ±50 and ±100.
- **Cost.** The CPU final pass (one core, 2000×1500, base curve) is
  93 ns a pixel without a vignette, 117 ns darkening, 142 ns brightening
  (its `powf`s) and 122 ns darkening with Highlights, against 159 ns for
  Paint (its sRGB decode and re-encode): the exposure style is cheaper
  than the vignette it replaces. On the GPU it is a handful of ALU
  operations in a pass that is bandwidth-bound.

### Vignetting range, Lens groups and the scroll gutter (#204)

Thomas, after #197: the vignetting amounts should go beyond 100, the Lens
section should read more clearly, the lens correction and the post-crop
vignette should be told apart, and the scroll bar covered controls in the
side panels.

- **Range.** Lens ▸ Vignetting Correction and Effects ▸ Post-Crop Vignette
  run −200…200. The scale is the same line extended, not a new curve: the
  lens gain stays `2^(amount/100 · 2 · f(d))` (±4 EV at the corners at
  ±200) and the Exposure style's offset `2 EV · amount/100 · mask` (±4 EV
  at the full mask), so a value within ±100 renders byte for byte as
  before (the pinned hashes and the GPU/CPU comparisons are unchanged) and
  needs no process bump. The Exposure style keeps its highlight
  protection at any amount (nothing below white is pushed past it). Paint
  is already black or white at the full mask at ±100; beyond it the same
  formula passes black or white sooner and the encoding clamps it, so the
  black or white reaches further into the picture. No shader changed:
  `tiled.wgsl`, `mask.wgsl` and render-core's twin take the amount as a
  number. Settings schema 16 records the range (see the schema table).
- **Lens groups.** No control sits in the Lens heading's row any more. The
  section shows three groups one under the other: **Profile corrections**
  (its own row, the checkbox), **Distortion**, and **Vignetting
  Correction**, a sub-heading (`edits::GROUPS`) that opens and closes its
  six controls (still `develop.section.lens_vignetting`, so layouts and
  scripts keep working) and, closed, names its amount when set (or "Needs
  process 10"). Beneath it the rows are named for themselves (Amount,
  Midpoint, …); their accessible labels stay full ("Vignetting Correction
  Midpoint"). Lens now starts collapsed, like Transform and Effects, and a
  collapsed Lens heading names what is changed ("Profile off · Distortion
  -12 · Vignetting +60"). The crop panel shows Profile corrections on its
  own row above Distortion too.
- **Two vignettes, two names.** The lens correction is **Vignetting
  Correction** (under Lens: it fixes the lens, over the whole uncropped
  frame, before exposure, in sensor coordinates, so a crop does not move
  it); the creative one is **Post-Crop Vignette** (under Effects: it
  follows the crop). Each group's sub-heading carries a hover hint and an
  accessible description that says so; the registry labels, undo labels,
  hover hints, `pwl render` help, the user guide and this document use
  the same names. The Post-Crop Vignette's sub-heading carries its
  **Detail** toggle, so Effects costs the panel the sub-heading's row.
- **Scroll gutter.** Slint's fluent `ScrollView` draws its bar over the
  content's right 14 px, which covered values and checkboxes in panels
  with 12 px padding. `primitives.slint`'s `PanelScrollView` (the Develop,
  Crop, Masks and Info panels) is this project's own: a non-interactive
  `Flickable` (the wheel scrolls it; a drag over the controls is the
  sliders') beside a `Metrics.scroll-gutter` (8 px) gutter that holds a
  slim thumb (4 px, 6 px while hovered or dragged, `Palette.scroll-thumb`).
  The thumb drags; a click in the gutter beside it brings that part into
  view; the wheel scrolls over the gutter too. The content's right padding
  is `space-xs`, so the controls are exactly as wide as before. The gutter
  stays while everything fits, so nothing moves when a section opens.
- **13" fit.** Opening Lens costs a row for Profile corrections and one
  for the Vignetting Correction sub-heading; collapsing Lens by default
  pays for them. With the histogram collapsed at 1440×891 the panel ends
  62 px above the filmstrip (was 38 px); with Lens open it fits exactly
  (0 px), down to the Vignetting Correction sub-heading and the Effects
  heading, which the fit test checks both ways.

### Film grain (#265)

Film grain is the tool Thomas's presets use most (2685 of 3074 in the #175
inventory), and Fujifilm recipes name it (Grain Weak/Strong, Small/Large).
Effects ▸ **Grain** has Lightroom's three sliders: **Amount** (0…100, 0 is
off), **Size** (0…100, default 25) and **Roughness** (0…100, default 50).

- **Where.** In the final pass, after the Tone Curve, the profile's look
  table, the LUT, Colour Grading (#267) and the painted post-crop vignette, on the display-encoded
  (sRGB) values, before the Masks overlay tint and the 8-bit encode. Grain
  is texture on the finished picture: placed earlier, Contrast, the Tone
  Curve or a LUT would reshape it, and a preset's grain would look different
  on every photo. (The #188 design sketched it in scene-linear before the
  base curve; perceptual values keep its strength per slider value the same
  on every photo and tone, which is what a preset needs.) It is the same
  offset on R, G and B (luminance grain, no colour noise), scaled by
  `sqrt(4Y(1 − Y))` of the pixel's Rec. 709 luma `Y`, so it is strongest in
  the mid-tones and fades to nothing at black and white as film's does,
  and the result is clamped to 0…1. The falloff and vignette previews show
  no grain.
- **The noise.** Value noise on a square lattice, anchored in the stored
  (full-resolution, developed) frame's pixels: each lattice node holds a
  hashed value, uniform in −1…1 (MurmurHash3's 32-bit finaliser over the
  node's coordinates, the seed and the lattice; the top 24 bits, so the
  value is exact in `f32` on both the CPU and the GPU), interpolated with
  the quadratic B-spline (C¹, so no lattice-aligned creases) and divided by
  the interpolation's own standard deviation at that sub-node position, so
  the grain has the same strength everywhere rather than pulsing at the
  lattice's period. **Size** sets the lattice pitch, `2^(size/40)` stored
  pixels: 1 px at 0, about 1.5 px at the default 25, 2.4 px at 50 and
  5.7 px at 100. **Roughness** adds a second lattice at twice the pitch,
  weighted `roughness/100`, the sum renormalised to the same strength:
  smooth, even grain at 0, clumpier, blotchier grain at 100. Amount scales
  it linearly; Amount 100 is an RMS of 0.07 (about 18 levels in 8 bits) on
  mid-grey, a project choice not yet measured against Lightroom.
- **Deterministic.** The seed is the RAW's content fingerprint (FNV-1a over
  its make, model, dimensions and 4096 of its mosaic samples, computed at
  decode), so the same photo always gets the same grain, a copy of the file
  the same grain, and two photos different grain. No randomness at render
  time.
- **Resolution-aware.** The pattern lives in stored pixels, so the preview
  at 1:1, a 1:1 crop of it and a full-size export show the same grain pixel
  for pixel (render-core's and the viewport's twins are equal at a
  footprint of 1). Below 1:1, each screen or output pixel covers a
  footprint of `f` stored pixels; the grain is the field as it would look
  averaged over that footprint: the lattice coarsens by octaves (the pitch
  times `2^k` while the footprint exceeds it, blended between the two
  nearest octaves like a mip chain) and the strength falls by
  `(1 + (f/(1.7·pitch))^1.8)^(−1/1.8)`, a fit of the RMS of box-averaged
  value noise. So Fit, thumbnails and a reduced export show a finer, softer
  version of the same grain rather than full-strength noise at screen
  pixels, and panning or zooming never makes it swim: it is anchored in the
  photo, not the screen. The footprint is each pixel's own: the local
  scale `√|det J|` of its screen (or output) to stored map at its centre.
  Under an affine map (zoom, rotation, straighten, crop) that is one
  number, passed to the shader in the uniform; through a lens or keystone
  warp (#121) it changes across the frame, and both the shader and the
  CPU twins measure it per pixel by central differences half a pixel
  either side (`SourceMap::scale_at`; the shader calls `stored_at` four
  times, since `dpdx`/`dpdy` give one value per 2×2 quad and need uniform
  control flow, and the fragment has already discarded by then) and plan
  the octaves from it (`GrainPlans`, `grain_noise` in `tiled.wgsl`). A
  frame-wide footprint, such as the densest over the visible part, would
  redraw the grain on every pan of a keystoned photo and make a warped
  export differ from its 1:1 view; per pixel, the grain at a stored point
  depends only on the map there, so panning keeps it and a 1:1 view of a
  warped photo shows the full-size export's grain (`warped_grain_*` tests
  in viewport-renderer and render-core). The cost is within the noise of
  a loaded machine: a 2560×1600 warped compose and a warped 10 MP export
  take as long as before.
- **Exactly off at 0.** At Amount 0 no field exists and the pass is the
  same code path as before: every pinned hash is unchanged and no process
  bump is needed. Settings schema 22 records the controls (see the schema
  table).
- **GPU and CPU.** `image_domain::grain` holds the algorithm and the CPU
  twin (`GrainPlan::apply`); `tiled.wgsl` ports it (`grain()` in the
  fragment shader, a 20-float uniform from `GrainPlan::uniform`), and
  `viewport-renderer`'s reference and render-core use the CPU twin. A GPU
  test compares the two in every view of the compositor tests (minified,
  1:1, magnified across tile seams, rotated, mirrored, straightened,
  keystoned and lens-corrected) for four grains, two seeds, with and without a painted vignette,
  within one 8-bit code.
- **UI.** Effects gains a **Grain** sub-heading (`edits::GROUPS`, like
  Post-Crop Vignette) whose rows open and close as the `effects_grain`
  disclosure (closed by default, so the 13" fit is unchanged); closed, it
  names its Amount. A collapsed Effects heading names both ("Post-Crop
  Vignette −30 (Paint) · Grain 35"). The rows are named Amount, Size,
  Roughness; their accessible labels are full ("Grain Amount").
- **Presets.** Lightroom's `GrainAmount` and `GrainSize` map onto Amount and
  Size, same scale; `GrainFrequency` is the slider Lightroom shows as
  Roughness, and maps onto Roughness as is (an approximation in the import
  report until checked: if Lightroom stores it inverted, it is a one-line
  change in `preset-import`'s table). Grain is an Effects control, so it
  copies, syncs and saves with Effects, and a preset's Amount fades its
  grain: Amount blends; Size and Roughness blend too, except that against
  a photo without grain they come from the side that has it, so a preset's
  grain fades in with its own character.
- **CLI.** `pwl render --grain AMOUNT[,SIZE[,ROUGHNESS]]`, or
  `--set effects.grain_amount=…`.
- **Measured** (single thread, release build, on a loaded laptop): the CPU
  twin costs about 40 ns per pixel (a 51 MP full-resolution export about
  2 s of CPU, spread over the workers); on the GPU it is part of the final
  pass. At 1:1, Amount 100 on mid-grey is 17.9 levels RMS at every Size and
  Roughness (17.5 at Size 100, Roughness 0); its correlation length (the
  lag where the autocorrelation falls below 0.5) grows with Size, 1.0 px at
  Size 0, 1.5 at 25, 2.3 at 50, 3.6 at 75 and 5.5 at 100 (Roughness 50),
  and with Roughness, 1.4 → 1.8 px at Size 25 from Roughness 0 to 100.
  Reduced, Amount 100, Size 25 is 15.4 levels RMS at a footprint of 2,
  11.2 at 4 and 6.9 at 8.
- **Fujifilm recipes.** A suggested mapping, not yet calibrated against
  camera JPEGs: Grain **Weak** is Amount 25 and **Strong** Amount 50;
  **Small** is Size 25 and **Large** Size 50; Roughness stays 50. The
  recipe parser keeps the fields; the mapping is applied once it is
  measured (see [the presets design](design/presets.md)).
- **Not yet.** Calibrating Amount and Size against Lightroom's exports
  (the private comparison asks for them) and against Fujifilm's camera
  JPEGs; colour grain.

### Masked local adjustments (#198)

Step 1 of [the local adjustments design](design/local-adjustments.md): the
engine and the schema, without the Masks tool (step 2). A mask is a weight
from 0 to 1 at every point plus five edits that apply in proportion to it.
Masks are made by command (`develop.mask.add/set/shape/remove`), pasted with
Copy Photo ▸ Masks, and render everywhere: the Develop view, its CPU
fallback, `pwl render`, exports and developed thumbnails.

- **Shapes.** `image_domain::mask` generalises #197's radial mask:
  `MaskShape::Radial` takes a 2×2 matrix (a turned ellipse, `d =
  ‖M·(p − c)‖ₙ`) and `MaskShape::Linear` a signed distance along the
  gradient (0 at `start`, 1 at `end`). The vignette's matrix is
  `diag(sx, sy)` and keeps its own branch on the GPU, so its bytes and the
  pinned hashes are unchanged. A radial's weight falls over the outer
  `feather` share of its radius; `roundness` 100 is the ellipse and lower
  values raise the norm's exponent (`2·4^(1 − r)`) towards a rounded
  rectangle. Invert flips the weight.
- **The as-shot frame.** Points are fractions of the stored frame under its
  EXIF orientation, radii fractions of its long side. `FinalParams`
  resolves them into the stored frame by the orientation's affine
  (`LocalMasks::fields`), and the final pass evaluates each pixel's stored
  point, so crop, straighten, quarter turns, flip, perspective and
  distortion all carry a mask with the content, exactly, in every region,
  tile and binned level.
- **Edits, summed and clamped.** At each pixel `wᵢ` is evaluated once per
  mask. Exposure is `Σ wᵢ·EVᵢ`, clamped to ±4 EV, and applied as #197's
  `LocalExposure` (highlight protection at 0, so brightening rolls off below
  white) after the photo's exposure and before the post-crop vignette.
  Contrast, Highlights, Shadows and Saturation add `Σ wᵢ·pᵢ` to the global
  control (in control units, sent with the masks), clamped to ±100, and run
  the tone step's own formulas, so a mask at weight 1 matches the same global
  edit. Amount scales every edit when the settings are converted.
- **No masks is an exact no-op.** `LocalMasks` is a fixed-capacity list of
  16, so `EditParameters` stays `Copy`; a mask without edits is left out of
  it. With none, the final pass takes today's code path byte for byte (the
  pinned hashes are unchanged), so there is no process bump. A pixel every
  mask leaves at weight 0 renders as without masks.
- **GPU and CPU.** The masks ride in `Vignettes`, the bundle of
  position-dependent final-pass steps, so every path that applies the
  vignettes applies the masks. On the GPU they are part of the frame uniform
  (`MASK_UNIFORM_LEN`: a count, the global tone and six `vec4`s per mask;
  the uniform grew from 400 to 1568 bytes), not a storage buffer as the
  design proposed: no new binding, and 16 masks fit the uniform limits of
  every backend. `mask.wgsl`'s `local_mask` and `MaskField::weight` evaluate
  the same values in the same order; `tiled_gpu.rs` compares them within one
  code for both kinds, invert, rotation and stacking.
- **Culling.** A radial carries its outer box (plus one pixel of margin);
  outside it the weight is the constant 0 (or 1 inverted) without
  evaluating the shape. The test is per pixel, not per tile or strip as the
  design suggested: the box test is a few comparisons, and per-tile lists
  would need a key per tile for no measured gain.
- **Settings, schema 17.** `develop_settings::Mask` (see the schema table).
  `render_key()` keeps only the masks that render (visible, Amount above 0,
  some edit), without names, so naming or hiding an inert mask changes no
  key. The mask controls (`mask.exposure`, `mask.contrast`, …, `mask.amount`)
  are their own registry (`MASK_CONTROLS`) with labels, ranges and
  precision, for step 2's panel.
- **Copy, paste and sync.** `Section::Masks`, unticked by default like Crop
  & Rotate and Spot Removal; ticked, it replaces the target's masks. Reset
  All clears them.
- **Commands.** `develop.mask.add {kind, …shape, …edits}`, `develop.mask.set
  {index, exposure, contrast, highlights, shadows, saturation, amount,
  invert, visible, name}`, `develop.mask.shape {index, …shape}` and
  `develop.mask.remove {index}`; `index` defaults to the Masks tool's
  selected mask, else the last. Each is one undo step ("Add Linear Mask",
  "Mask Exposure", "Move Mask", "Delete Mask", …). Values outside a range
  are clamped; a shape parameter of the other kind is an error.
  `pwl render` and `pwl export` take `--mask linear,X0,Y0,X1,Y1,…` or
  `--mask radial,CX,CY,RX,RY,…` with `KEY=VALUE` edits and options.
  `ui.inspect` reports `masks` in order, each with its name, kind, shape,
  visibility, Amount, Invert, whether it renders, and edits. The control demo's masks step adds
  a linear mask by command and checks that the top band of the photo
  changed and the bottom did not.
- **Cost.** `stage_bench` on the K10D, Mac Studio (M2 Ultra), three
  interleaved runs of main and this branch:
  - **Drag tick** (`mask_drag_frame`: the first of 16 masks dragged, final
    pass only, no source, linear or spatial run): 0.50–0.61 ms of CPU per
    tick (median of runs; one outlier at 1.3 ms), against the vignette
    drag's 0.31–0.50 ms in the same runs and the design's 0.33–0.38 ms
    reference. The wall time per tick is 1.82–1.94 ms with 16 masks, 1.74–2.10
    with one, against 1.71–1.93 ms plain. Other ticks (pan, spot, zoom,
    histogram) are unchanged within the noise.
  - **Export** (`export_full`, `export_masks_1`, `export_masks_16`; JPEG,
    whole frame): without masks it is unchanged (358 ms wall, the same
    bytes as main). One linear mask over the top 30 % with Exposure and
    three tone edits costs 545 ms wall (+0.76 s of summed CPU); 16 masks
    over the frame 607 ms (+2.5 s of CPU).
  - **Why.** On the CPU final pass (`final_pass_at_rgb8`, one full-frame
    mask, single thread on the laptop), a mask with Exposure alone adds
    40–70 ns per pixel, as the design estimated; evaluating a mask's weight
    is about 10 ns of that. A tone edit (Contrast, Highlights, Shadows or
    Saturation) runs the tone step's formulas at each masked pixel, about
    200–300 ns more, which a global Contrast already costs over the whole
    frame today. The design's estimate did not count the tone step. A
    cheaper tone path would help global and local edits alike and is left
    for its own change.
- **Tests.** Settings: round trip, clamping, the cap, the 16 → 17
  migration, the render key. Engine: GPU against the CPU twin; no masks and
  masks without edits byte-identical; the vignette's pinned hashes.
  Render-core: a mask darkens the top of an export and nothing beyond its
  reach, a region equals the whole frame's crop, a binned level stays exact,
  a quarter turn carries the mask with the content, Reset All clears it.
  Desktop: each command is one undo step and reaches the render;
  `settings_sync` keeps Masks opt-in.

### The Masks tool (#198, step 2)

Step 2 of [the design](design/local-adjustments.md): **M** in Develop (or
Photo ▸ Masks, or the title bar's Masks button with the photo's count)
swaps the side panel for the masks' list and the selected mask's sliders,
and draws the masks over the photo. Like the crop and spot tools, the
session is one stretch of the photo's history: each change is its own step
("Add Linear Mask", "Move Mask", "Resize Mask", "Rotate Mask", "Mask
Feather", "Mask Exposure", "Invert Mask", "Hide Mask", "Rename Mask",
"Duplicate Mask", "Delete Mask", …), Done keeps them and Cancel (Esc)
undoes back to where the tool opened. The tool swaps with Crop & Straighten
and Spot Removal, and leaving Develop finishes it.

- **`develop_pyramid::MaskTool`** is the tool without Slint: the selection,
  the armed kind (L, E), the drag, hit-testing and what to draw
  (`MaskMarks`: pins, handles, solid and dashed lines, the hatching on a
  linear mask's full side). It works on `image_domain::LocalShape`s (the
  renderer's form) through `MaskFrame`, which maps the as-shot frame to
  the screen through the live framing (orientation, crop, straighten,
  perspective, distortion and the view), so lines and handles sit on the
  content at any zoom. `MaskShape::from_local` brings an edited shape back
  to the settings' form. Its tests cover drawing both kinds, every handle,
  Shift's constraints and a turned, flipped frame.
- **Drawing.** Arming lasts for one mask. A linear drag runs from full
  (the press) to none (the release); a click without a drag draws
  nothing. A radial drag is drawn from its centre, aligned with the
  screen; a click places a circle a quarter of the photo's short side
  across. Shift snaps a linear line to 45°, a turn to 15°, and a radial
  to a circle (or keeps its proportions when resizing). A press on the
  photo that hits no mask, with nothing armed, deselects; with nothing
  selected it falls through to the view (a click zooms, a drag pans).
- **The overlay.** Option held, O (kept for the app session), or dragging
  one of the selected mask's sliders for a moment tints the photo where
  the selected mask reaches (its shape weight with Invert, ignoring
  Amount, visibility and the edits) in `Palette.mask-overlay`. It is a
  display-only `MaskOverlay` in the final pass's `Vignettes`, after the
  post-crop vignette, in display values; `tiled.wgsl` and the CPU twin
  share it, and `tiled_gpu.rs` compares them. It never reaches an export,
  a thumbnail or the render key; the histogram holds and clipping pauses
  while it shows, as with the other previews.
- **Panel.** `masks.slint`: the list (five rows, then it scrolls to keep
  the selection in view; each row's eye and ⋯ menu: Rename, Duplicate,
  Invert, Reset Edits, Delete; a double-click renames), + Linear (L),
  + Radial (E), Overlay (O), the selected mask's heading (Invert, Reset,
  Delete), Amount, Light and Colour, a radial mask's Shape (Feather,
  Roundness), and the pinned Cancel / Done footer. The sliders are the
  Develop panel's `ControlLine` (moved to `control-line.slint`), so they
  preview while dragged and commit on release. It fits the 13" window
  with 16 masks.
  - The panel scrolls in a `PanelScrollView`, as the Develop panel does
    (#226). An interactive `Flickable` took a slider's drag over once the
    pointer had moved a few pixels, so only a fast pull's first move
    counted.
  - `masks.rs` updates the rows in place (`set_rows`, only the rows that
    differ): the mask list, the brush, the edit and shape sliders and the
    Components list. A new model on every change recreated the sliders, so the
    one being dragged lost the keyboard focus and arrow keys stopped
    nudging it.
  - `mask_sliders_follow_the_pointer_through_a_drag_like_develop_sliders`
    drags every slider (Amount, Light, Colour, Presence, Shape, the
    Luminance and Colour Range components', and the Brush's Size, Feather
    and Flow) in 5 px moves. Each must land where
    the pointer puts it, within 1 % of its span, as Exposure in the
    Develop panel does, with one undo step per drag; three arrow-key
    nudges after a drag move it three steps.
- **Keys.** In the tool (scope `mask`): L, E, I (invert), H (hide/show),
  O, Backspace/Delete, Return or M (done), Esc (disarm, then cancel), R and
  Q (the other tools), Z, F, Tab, Shift-Tab. Option is read as a key
  (`Key.Alt`), never needed to type anything.
- **Commands.** `develop.mask.toggle`, `.done`, `.cancel`, `.draw {kind}`,
  `.disarm`, `.select {index}`, `.invert`, `.visible`, `.duplicate`,
  `.reset_edits`, `.reset` (Photo ▸ Reset Masks) and `.overlay
  {enabled?, held?}`, beside step 1's add/set/shape/remove.
- **Inspect.** `ui.inspect`'s `mask_tool` (null while closed): `selected`,
  `mode` (the armed kind), `dragging`, `overlay {kept, held, shown}` and
  `on_screen` (each mask's pin, handles and line count in physical
  viewport pixels).
- **Tests.** `ui_check`: drawing both kinds by pointer, the pin drag, the
  sliders, I/H/O/Option, Delete, Esc undoing the session, Return keeping
  it, swapping with the other tools; the panel replacing the Develop panel
  and fitting 13" with 16 masks. The control demo's mask-tool step draws
  both kinds by pointer, checks the export darkens where the linear mask
  is, that the overlay is neither an edit nor exported, and that Cancel
  gives the export before it byte for byte.

### Local Temp and Tint (#198, step 3)

Step 3 of [the design](design/local-adjustments.md): a mask's **Temp** and
**Tint** (`mask.temperature`, `mask.tint`, −100…100, in the panel's Colour
group before Saturation) shift its white locally, for warming a sunlit face
or cooling a shadow.

- **The model.** A von Kries adaptation in the Bradford cone space, on the
  exposed scene-linear pixel in the final pass's working space (linear
  sRGB primaries, D65), just before local Exposure:
  `rgb' = LMS_TO_RGB · diag(g / Y(g)) · RGB_TO_LMS · rgb`, where
  `RGB_TO_LMS` is the Bradford matrix times IEC 61966-2-1's RGB to XYZ and
  `Y(g) = Σ WHITE_LUMINANCE·g` is white's luminance under the gains, so a
  grey keeps its luminance and only its chromaticity moves.
- **The scale.** `g = 2^(t·TEMPERATURE_LOG2 + n·TINT_LOG2)`, with `t` and
  `n` the summed controls over 100, clamped to ±1. The two vectors are the
  cone log2 gains that render D65's neutral (6504 K on Krystek's Planckian
  locus) as a white 40 mired warmer (Temp +100) or 0.01 Duv below the
  locus, towards magenta (Tint +100), each half the difference between the
  shift and its opposite so ±100 is symmetric. Positive Temp warms,
  positive Tint turns magenta, like the global sliders. By eye, ±100 is a
  strong but not garish shift and 25–50 a natural local warm-up.
- **Combining masks.** The design's `Π gᵢ^wᵢ` is `exp2(Σ wᵢ·log2 gᵢ)`, and
  since the log gains are linear in the controls it is the same as summing
  `wᵢ·Tempᵢ` and `wᵢ·Tintᵢ` in control units, clamped to ±100 like the
  other edits. The luminance normalisation is applied once, per pixel,
  after combining.
- **Constants.** `image_domain::local` holds `RGB_TO_LMS`, `LMS_TO_RGB`,
  `WHITE_LUMINANCE`, `TEMPERATURE_LOG2` and `TINT_LOG2` as `f32`;
  `tiled.wgsl` writes them out by hand. A test re-derives them in `f64`
  from their sources (the matrices, Krystek's polynomial, uv → xy, the
  locus's normal) within 1e-6, and another checks that the shader holds
  the Rust values digit for digit.
- **GPU and CPU.** Temp and Tint ride in slots 21 and 22 of each mask's
  24 floats (`masks[base + 5].yz`), which were zero, so the uniform did
  not grow. `LocalEdits::adapt` is the CPU twin, used by the CPU final
  pass, the reference and exports; `tiled_gpu.rs` compares them within one
  code with Temp and Tint alone, stacked with Exposure, and clamping.
- **Exact no-op.** With both sums 0 the step is skipped on both paths, so
  photos without masks, and masks without Temp or Tint, render byte for
  byte as before (the pinned hashes and step 1's no-op tests are
  unchanged).
- **No schema bump.** `MaskEdits.temperature` and `.tint` are omitted
  while 0 and default to 0 when absent, so schema 17 holds them and a mask
  without them writes what step 1 wrote. A build from before step 3
  ignores them on load and drops them when it saves that photo's edits.
- **Not the source white balance.** It acts after highlight reconstruction,
  so highlights reconstructed for the global neutral stay as they are; the
  user guide says so.
- **Commands and CLI.** `develop.mask.set {temperature?, tint?}` ("Mask
  Temp", "Mask Tint"), `ui.inspect`'s mask edits, and `pwl render`/`pwl
  export --mask …,temperature=…,tint=…` come from the mask registry.
- **Cost.** Frames without masks are unchanged (0.17 ms for the final pass at
  2560×1600 on the M2 Ultra, 300 composes, `wait_idle`). With sixteen
  masks the pass goes from 0.823 ms to 0.869 ms without Temp and 0.886 ms
  with it on every mask. The 46 µs comes from the adaptation block being
  in the shader at all: a body that does nothing under the same condition
  costs the same, and neither a uniform flag nor gating the sum inside
  the loop helps, so it is register pressure rather than the maths. A
  separate pipeline for Temp/Tint would win it back; at under 5% of a
  worst-case frame it was not worth the second permutation. On the CPU
  (export, single thread) a masked pixel with Exposure costs 42 ns, with
  Exposure, Temp and Tint 65 ns; exports with masks are within the
  Studio's run-to-run noise.
- **Tests.** Engine: identity at 0, a grey keeps its luminance, the signs,
  linearity, the sums and clamps, the uniform slots, the constants'
  derivation; GPU against the CPU twin. Settings: written only while set,
  step 1's JSON loads as 0, Amount scales them, clamping. Desktop: the
  panel's Temp and Tint rows (13" fit), `develop.mask.set` labels and
  ranges. `pwl render`: a Temp mask warms the top and leaves the bottom
  byte for byte. The control demo's masks step sets Temp 80 on its mask
  and checks the export's top gains red against blue and the bottom does
  not change.

### Local Texture and Clarity (#198, step 4)

Step 4 of [the design](design/local-adjustments.md): a mask's **Texture**
and **Clarity** (`mask.texture`, `mask.clarity`, −100…100, in the panel's
Presence group between Colour and the radial shape) for softening skin in a
radial or adding clarity to a foreground.

- **Where.** In the spatial stage (#128, #172), with the global presence,
  not in the final pass: the detail bands only exist there. Each plane
  carries an `image_domain::LocalDetail`: the masks with Texture or Clarity
  that reach it (`MaskFields::restricted` to the rectangle of its pixel
  centres, resolved in the developed frame as the final pass resolves
  them), the global controls, and where its pixels are in that frame
  (`first + (x, y)·step`).
- **The amount.** At a pixel the masks' weighted sum `s` (in control
  units) gives `gain · clamp(global + s, ±100) / 100`, the global
  formula on the sum. Where `s` is 0 the kernel's own amount is used, so a
  pixel outside every mask is computed exactly as without masks, and at
  full weight a mask equals the global slider (a render with a radial
  Texture 60 / Clarity 30 is byte-identical at its centre to one with the
  global sliders at 60/30).
- **The local kernel.** `SpatialLook::with_local(LocalTerms)` turns on a
  band the global look would skip (Texture or Clarity at 0 globally), so
  the bands are computed only on planes a mask reaches. Clarity's base is
  read whenever the photo or any mask has Clarity (`has_clarity`).
  `apply_local` and `finish_row_local` are the CPU paths; `apply` and
  `finish_row` call them with no detail.
- **The key.** `SpatialKey.masks` is `MaskFields::detail_key` of the masks
  that reach the plane: their shape, box, Texture and Clarity only, so a
  mask's Exposure or Temp never re-runs the stage, and a plane no mask
  reaches keeps exactly main's key, kernel and pipeline. A drag re-runs the
  planes under the mask's old and new support and no others.
- **GPU.** Two more column-pass modules, `spatial_local.wgsl` (the rich
  kernel, #128) and `spatial_presence_local.wgsl` (process 9's bands and
  cells, #152), with `columns_*_local_main` entry points, two more
  `SpatialKind`s (`RichLocal`, `PresenceLocal`) and a uniform at binding 6
  (`LocalDetail::uniform`: three vec4s and five per mask, 1 328 bytes).
  They are copies of the global columns with the amount taken per pixel;
  `unroll.rs`'s `local_columns_mirror_the_global_ones` checks that each
  differs from its global twin only by those substitutions, so a later
  change to one cannot silently miss the other. Keeping them separate
  leaves the global pipelines' code, and so their output and cost, as on
  main.
- **Process.** No new process: no stored setting renders differently.
  Local Texture and Clarity follow the global controls' minimum, process
  6: below it the look has no presence and the masks' values do nothing
  (`pwl render --process 5` is byte-identical with or without them), and
  the panel's Presence rows are disabled with "Needs process 6", like the
  global ones. From process 9 they use process 9's bands and cells, with
  the photo's Threshold and Size (no local Threshold or Size).
- **Export.** `render-core` resolves one plane for the whole frame, so an
  export with any detail mask runs the local kernel everywhere; on the CPU
  that is exact outside the masks. The axis-aligned path maps each output
  row's pixels to the developed frame by the clarity step it already
  used; the rotated path passes each developed point.
- **Exact no-op.** Masks without Texture or Clarity are filtered out of
  the spatial stage (`LocalEdits::changes_detail`), so photos without
  them keep main's keys, pipelines and bytes; the pinned hashes and steps
  1–3's no-op tests are unchanged.
- **No schema bump.** `MaskEdits.texture` and `.clarity` are omitted
  while 0 and default to 0 when absent (schema 17), as step 3's fields.
- **Commands and CLI.** `develop.mask.set {texture?, clarity?}` ("Mask
  Texture", "Mask Clarity"), `ui.inspect`'s mask edits and `pwl
  render`/`pwl export --mask …,texture=…,clarity=…` come from the mask
  registry.
- **Cost** (`stage_bench` on the M2 Ultra, an X-Pro2 RAF, 2560×1600
  viewport at 1:2, medians of 30 ticks). `mask_presence_drag_frame`, a
  radial mask with Texture 60 and Clarity 40 moving each tick: 4.3 ms,
  re-running 9 spatial planes a tick, against 12.0 ms for a global Presence
  tick (`presence_drag_frame`, 24 planes) and 4.2 ms for `mask_drag_frame`
  (16 final-pass masks). Every other bench is as on main within noise
  (`drag_frame` 1.69/1.70 ms, `mask_drag_frame` 4.16/4.18 ms). Exports at
  6000×4000 (median of 3): plain 1 122 ms, one mask 1 660 ms and 16 masks
  1 863 ms as on main (and the same JPEG sizes), and with Texture and Clarity
  on them 1 912 ms and 2 205 ms (+13 and +14 ns per pixel of develop),
  the cost of a global Presence edit.
- **Region exactness.** The develop view's regions, tiles and binned
  levels match the CPU twin as before. `render-core`'s crops are, as on
  main, not bit-exact against the full render for global Clarity (rarely
  one code) or process 9's presence (its cells follow the crop); the
  export test checks local Texture exactly and Texture with Clarity within
  one code on a crop's interior, under process 6.
- **Tests.** Engine: the amount rule, outside-mask exactness, the key
  ignoring non-detail edits, `restricted`. GPU (`tiled_gpu.rs`): the local
  columns against `apply_local` for processes 6 and 9, three mask sets,
  four plane placements; outside the masks equal to the global run.
  Develop view: only the planes under a mask re-run, the frame matches the
  CPU twin, nothing changes far from the mask, a mask's Exposure re-runs
  nothing. Export: Texture and Clarity reach full, cropped, binned and
  straightened renders and nothing below the mask changes. Desktop: the
  Presence rows (13" fit), their process gate, `develop.mask.set` labels
  and ranges. The control demo's masks step sets Texture 80 and Clarity 60
  on its mask and checks the export's top changes and the bottom does not.

### Brush masks (#198, step 5)

Step 5 of [the design](design/local-adjustments.md): a third mask kind,
**Brush**, painted by hand (**K** in the Masks tool), with the same edits as
the gradients.

- **Strokes as data.** `MaskShape::Brush { strokes }` holds
  `image_domain::BrushStrokes`: each stroke's points on a 1/65535 grid of
  the as-shot frame (at most 4 096), its radius (0.001…0.5 of the long
  side), feather and flow (0…100) and whether it erases; at most 2 048
  strokes per mask. The list is interned (`brush.rs`): each stroke is stored
  once, linked to the strokes before it, and never freed, so the handle is
  `Copy` and `EditParameters` stays `Copy`; equal lists are one pointer.
  Memory grows with the distinct strokes painted in a session
  (`interned_bytes`), not with the undo states sharing them.
- **Coverage.** Within a stroke a texel's coverage is the largest dab
  falloff over its segments (1 within `radius·(1 − feather)` of the
  polyline, a smoothstep to 0 at `radius`) times the flow, so a stroke does
  not build up over itself. Across strokes painting is `w + c − w·c` and
  erasing `w·(1 − c)`, in order.
- **The raster.** Strokes are rasterised into an 8-bit raster over the
  as-shot frame, 2 048 texels on the long side (2.8 MB at 3:2), accumulated
  in `f32` and quantised once. A global LRU cache of 192 MB holds rasters
  by the strokes' hash and size. The CPU (`BrushField::sample`) and
  `mask.wgsl` sample it bilinearly with texel centres at .5 and clamped
  edges, through the same as-shot → developed-frame affine the gradients
  use; so a brush follows the photo through crop, straighten, turns and
  flips, and regions, tiles, binned levels and exports sample one fixed
  function of position and stay exact.
- **Painting.** `BrushPainter` keeps the committed strokes' accumulator and
  the new stroke's coverage and updates only the texels the new segment
  reaches; each step is published under a live handle
  (`LiveStroke`, written as `{"live":[id, step]}` in the render key and
  skipped on load), and finishing yields the interned strokes with the
  raster already cached, bit for bit what rasterising afresh gives (tested).
  Each drag is one undo step ("Brush Stroke", "Erase Stroke").
- **GPU.** A brush mask occupies a gradient's slot in the final pass's
  uniform with its affine and a layer index into one R8
  `texture_2d_array` (`brush_layers.rs`), at most 34 layers (every mask of
  a frame, the overlay, and as many kept for later frames), reused LRU by
  `RasterKey`. Uploads are recorded in the compositor's pending encoder, so
  they reach the GPU in order with the runs around them; a live tick
  replaces its previous tick's layer (one 2.8 MB upload a tick). The local
  detail columns (step 4) bind the same array.
- **Support culling.** A brush's support is its painting strokes' box
  grown by their radius (`BrushStrokes::bounds`); a brush that paints
  nothing renders nothing unless inverted (`Mask::renders`), so it leaves
  the render key and the bytes as without it.
- **Exact no-op and no schema bump.** Photos without brush masks keep
  main's keys, pipelines and bytes; the pinned hashes and steps 1–4's no-op
  tests are unchanged. The schema is not bumped (18 is Defringe's, #173):
  a brush mask is `"kind": "brush"` with a `strokes` list (`{"radius", "feather", "flow",
  "erase"?, "points": [x, y, …]}`), which an older build rejects as an
  unknown kind, as it would a newer schema.
- **The tool.** **K** (or **+ Brush**) arms the brush, which stays armed
  until K or Esc: a drag paints on the selected brush mask, or adds one
  ("Brush N") when none is selected. **X** (**Erase**) toggles erasing,
  **-** and **+**/**=** scale the size by 0.8 and 1.25 (no `[`/`]`, which
  need Alt on a Danish keyboard). The panel's BRUSH rows (Size, Feather,
  Flow) are the tool's settings for the next strokes, not a mask's; the
  pointer's ring shows the full-effect radius and the feather's end, red
  while erasing. Brush masks are selected by their pin (the first point)
  and are not moved. The 13" fit test covers the panel with the brush
  rows.
- **Commands and CLI.** `develop.mask.stroke {index?, points, radius?,
  feather?, flow?, erase?}` (points `"x,y x,y …"` in the as-shot frame),
  `develop.mask.brush {radius?, feather?, flow?, erase?, factor?}`,
  `develop.mask.erase`, `develop.mask.add {kind: "brush"}`; `ui.inspect`
  reports each brush mask's stroke count and the tool's brush. `pwl
  render`/`pwl export --mask brush,X0,Y0,X1,Y1,…` paints one stroke
  (`radius=`, `feather=`, `flow=` and the usual edits); repeat `--mask` for
  more.
- **Cost.** `stage_bench` on the M2 Ultra (an X-Pro2 RAF, 2560×1600
  viewport at 1:2, medians of 30 ticks; the Studio was shared, load 9–15).
  *Stroke tick* (`brush_stroke_frame`, a stroke growing by a segment each
  tick on the last of 16 brush masks): 3.96 ms, of which the painter's
  incremental update is 0.20 ms; 2.44 ms with one brush mask, against a
  plain tick of 2.02 ms and 4.2–4.7 ms for 16 gradients moving
  (`mask_drag_frame`, the same on main and the branch when run
  interleaved). With Texture and Clarity on the brush
  (`brush_presence_stroke_frame`) 4.82 ms, re-running 7.6 spatial planes a
  tick (step 4's radial drag: 4.64 ms, 9 planes). *Memory per photo*: a
  brush mask's raster is 2.8 MB (2048×1365 bytes), so 16 brush masks
  cache 44.7 MB and hold as much again in GPU layers while shown; the
  painter holds 25.2 MB (two `f32` planes and the raster) only while a
  stroke is drawn; 16 one-stroke masks intern 2 964 bytes of strokes; the
  shared cache stops at 192 MB (64 such rasters). *Export* at 6000×4000
  (median of 3): plain 1 110 ms (main 1 120 ms), one brush mask 1 300 ms
  (+7.7 ns per pixel of develop) and 16 brush masks 1 664 ms (+21 ns),
  cheaper than 16 gradients (1 830 ms); rasterising cold takes 1.5 ms for
  one mask and 12.1 ms for 16. Every other stage is as on main within
  noise, and the exports without brush masks have main's byte sizes.
- **Tests.** Engine: stroke sanitising and grid, coverage and erase rules,
  the painter equal to a fresh raster, cache keys, the field's sampling,
  culling, empty brushes. GPU (`tiled_gpu.rs`): brush masks against the
  CPU twin in the final pass and the detail columns, layers reused and
  replaced. Develop view: live ticks match the CPU twin, Texture under a
  brush re-runs only its planes, an erased-away brush is byte-identical to
  none. Export: brush masks reach full, cropped and binned renders
  exactly, and erasing a brush away changes no byte. Settings: the stroke list round trip, a live stroke not
  written, the shared fixture with a brush (presets, copy and sync).
  Desktop: the tool's K/drag/X/- keys and undo labels, the commands, the
  13" fit. The control demo's masks step paints a band with the brush,
  checks the export changes under it only, then erases it and checks the
  export is byte-identical to before.

### Range masks and components (#198, step 6)

Step 6 of [the design](design/local-adjustments.md): masks that select by
**brightness** or **colour**, and masks built from several **components**
that add, subtract or intersect.

- **Ranges.** Two more kinds of `MaskShape` (`image_domain::range`):
  - A **luminance range** selects CIE L\* (of linear sRGB's luminance)
    from `low` to `high` (0…100), each edge softened by a smoothstep over
    0.5 + 30·feather L\* units.
  - A **colour range** works on OKLab's chroma divided by its lightness
    (`a/L`, `b/L`, with L floored at 0.05), so the same colour selects
    the same in shade and in sun. It selects within `range`·0.3 of the
    point at `hue` (degrees) and `saturation` (1 is a ratio of 0.5),
    softened over 0.01 + 0.15·feather. Lightness below 0.02 selects
    nothing, fading in up to 0.12, so noise in the blacks has no colour.
  - A range is never culled: it can reach any pixel.
- **Components.** A mask is its first component plus up to four more
  (`MAX_PARTS`), each with a `MaskMode`, combined in order:
  - add is `max(w, c)`;
  - subtract is `w·(1 − c)`, like a brush's erase;
  - intersect is `w·c`.

  A narrowing mode is skipped where the weight is already 0. The invert
  applies to the result. A single component still carries its own invert,
  which is the path of steps 1–5 unchanged. A mask has at most one brush.
  Support culling follows the modes: a plane is left out where the first
  component and every added one are zero, or where any intersected one
  is. A subtracted component never culls, and neither does an inverted
  combined mask.
- **Where ranges sample.** The final pass reads a range on the *exposed
  scene-linear* pixel: after demosaic, the camera matrix, the stale-WB
  correction, lens falloff and global Exposure, and before the masks'
  own edits and the tone curve. So a mask never changes its own
  selection, and global Exposure moves what a luminance range selects
  as the photo's brightness moves.
  - The Option/O overlay evaluates the same function on the same pixel,
    so what it tints is what the edits reach.
  - Pick (colour only) takes the mean of the full-resolution source
    pixels in a 17×17 patch, in the working space under the current white
    balance, leaving out pixels at the highlight roll-off. The colour's
    gain is irrelevant to a colour range. Luminance has no pick.
- **Tiles, regions and binned levels.** The range reads the pixel it
  edits and nothing else, so a tile, a region and an export strip compute
  exactly what the whole frame does at that pixel. Tests check this at
  the latest process (below). A binned level (1:2, 1:4…) reads the
  binned pixel, so a feathered edge is as smooth as the level and a
  1-pixel speck the size of one source pixel can fall out of a range at
  fit. This is the same trade the global controls make; the 1:1 view
  and exports read full resolution.
- **The spatial stage.** A component with Texture or Clarity is
  evaluated in the spatial stage too, and it reads the same pixel
  definition as the final pass. Each plane takes its *input* pixel
  (linear, after Defringe, #173) through `image_domain::RangeScene`: the
  Lens ▸ Vignetting gain at that point, then global Exposure, the final
  pass's two steps in its order and operations.
  - `spatial_local.wgsl` carries the scene at the end of its uniform
    (`DETAIL_SCENE_AT`, 16 floats). Its lens falloff is a copy of
    `tiled.wgsl`'s, which stays untouched.
  - The scene is identity on a plane unless a mask that reaches it has a
    range (luminance or colour: the colour range's L floor and dark fade
    are not gain-invariant). Only then do Exposure and Lens ▸ Vignetting
    join that plane's spatial key (`SpatialPlane::key`), so they never
    rerun the stage otherwise. With such a mask, which reaches every
    plane (below), an Exposure or Lens ▸ Vignetting drag reruns the
    stage everywhere, at the cost of a range drag
    (`range_presence_drag_frame`).
  - Three differences remain:
    - The final pass reads the stage's *output*: after sharpening, noise
      reduction and the plane's own Texture/Clarity. The stage cannot
      read its own output. The difference is at texture scale; at
      Texture ±100 on a strongly textured plane, a 4 L\* wide range's
      weight moves by 0.03 on average and 0.31 at worst
      (`the_stage_s_own_output_is_the_one_difference_in_a_range_s_sample`
      pins the bounds). So the Option overlay, which the final pass
      draws, can differ that much from where Texture/Clarity apply.
    - During a white-balance drag the final pass applies the stale-WB
      correction to planes not yet redeveloped. The stage does not, and
      it is not keyed on it, so a drag does not rerun the stage per
      tick. The planes are redeveloped when it settles.
    - The final pass resamples the plane at screen pixels (supersampled
      across warps); the stage reads plane pixel centres.
  - Because a range is never culled, a detail mask with a range reaches
    every plane, and a drag of its range reruns all of them
    (`range_presence_drag_frame`). A plain gradient drag still reruns
    only the planes under it.
- **GPU.** Each mask's `local_mask` slots in `tiled.wgsl` take kind 4
  (luminance) or 5 (colour), with the parameters in the first vec4.
  - The further components sit after the 16 masks in the final pass's
    uniform: four slots of 20 floats per mask. That makes the uniform
    1 672 floats, and the detail columns' (`spatial_local.wgsl`) take the
    same.
  - `mask.wgsl` evaluates ranges with the CPU twin's constants. GPU and
    CPU agree within one 8-bit code (tests).
  - A mask without components skips the parts loop. A frame without
    ranges keeps main's pipelines, keys and bytes.
- **Settings (no schema bump).**
  - A range on its own is `{"kind": "luminance", "low", "high",
    "feather"}` or `{"kind": "colour", "hue", "saturation", "range",
    "feather"}`.
  - A mask with components is `{"kind": "combined", "components":
    [first, {"mode": "add"|"subtract"|"intersect", …shape}…]}`, the
    first without a mode.
  - An older build rejects these as an unknown kind, as it would a newer
    schema. Masks without ranges or components write and hash exactly as
    before, so the pinned hashes are unchanged, and schema 18 (Defringe)
    stays current.
- **The tool.**
  - The panel's COMPONENTS list shows each row's mode button (+, −, ∩;
    a click turns it), its kind and a delete button. Selecting a row
    selects that component, its handles on the canvas and its sliders:
    LUMINANCE RANGE has Low, High and Feather; COLOUR RANGE has Hue,
    Saturation, Range, Feather and **Pick**.
  - **+** adds a Luminance Range, a Colour Range, a Linear, a Radial or
    (if the mask has none) a Brush. A new range intersects and a new
    shape adds.
  - Deleting the first component makes the next one the first, so a
    range alone is a whole-photo mask.
  - The undo labels are "Add Luminance Component", "Component Mode",
    "Delete Mask Component", "Luminance Range", "Colour Range" and
    "Pick Mask Colour".
  - The 13" fit test covers the panel with its Components section and
    add button; the UI check `range_masks_and_components` covers a mask of
    three components, the mode buttons and Pick.
- **Commands and CLI.**
  - The commands are `develop.mask.component.add {index?, kind, mode?}`,
    `develop.mask.component.set {index?, component?, mode?, …shape}`,
    `develop.mask.component.remove {index?, component?}` and
    `develop.mask.pick {index?, component?, x, y}` (or `{armed}`).
  - `develop.mask.add` and `.shape` take `kind: "luminance"|"colour"`
    and their parameters, and `ui.inspect` lists each combined mask's
    components with their modes.
  - `pwl render`/`pwl export --mask luminance,LOW,HIGH,…` or
    `--mask colour,HUE,SAT,RANGE,…` add a range mask, with `feather=` and
    the usual edits.
  - `--mask-component MODE,KIND,…` (a shape, or a range without edits)
    appends a component to the `--mask` before it.
- **Cost.** `stage_bench` on the M2 Ultra uses an X-Pro2 RAF and a
  2560×1600 viewport at 1:2, with medians of 30 ticks. Branch and main
  were run five times interleaved on a shared Studio (load 4–32), three
  before the CPU fix below and two after.
  - *Range drag tick* (`range_mask_drag_frame`, the Low of a luminance
    range intersected with each of 16 gradients moving): 5.6 ms (3.3–6.0
    over five runs), and 1.96 ms with one mask, against 1.73 ms for a
    plain tick and 3.89 ms for 16 gradients moving (main 3.78 ms). The
    extra is one L\* per mask per pixel on the GPU.
  - With Texture and Clarity on a range-only mask
    (`range_presence_drag_frame`): 12.4 ms. It reruns all 720 planes,
    as the global Texture drag does (`presence_drag_frame`, 12.1 ms).
  - *Export* at 6000×4000 (medians of 3):
    - one range mask: 1 444 ms (plain 1 130 ms);
    - 16 range-intersected gradients: 2 443 ms;
    - the same with Texture/Clarity: 3 177 ms;
    - against 16 plain gradients: 1 849 ms (main 1 833 ms).

    That is 1.5 ns per pixel per mask more than plain gradients:
    one L\* (a cube root) per mask per pixel.
  - The first runs showed 16-mask CPU exports 6–10 % slower than main:
    a branch per mask on its components spoiled the loop's code
    generation. `MaskFields` now records whether any mask has
    components, and keeps steps 1–5's loop when none does. The CPU
    micro-benchmark (`MaskFields::apply`, 16 gradients over 24 Mpx) went
    from +27 % to +5 % of main. The exports are now as on main within
    noise:
    - 16 gradients: 1 837–1 861 ms against 1 816–1 844 ms;
    - with Texture/Clarity: 2 185–2 196 ms against 2 152–2 200 ms;
    - 16 brushes: 1 653–1 668 ms against 1 600–1 701 ms.
  - Every stage without ranges is as on main within noise, and every
    export without ranges has main's byte size.
- **Exactness note.** Global Clarity at processes 9+ can differ by one
  code between a region export and the whole frame, with or without
  masks. This was so before step 6: the process 9+ cells do not follow
  the region, and Clarity's base sampling rounds. So the export test
  holds ranges in the final pass exact at the latest process, and
  Texture and Clarity under ranges exact and ±1 at process 6, as step
  4's test does.
- **Tests.**
  - Engine: L\* and OKLab against published values; the range ramps and
    their non-finite fallbacks; the modes and their order; skipping a
    narrowing mode at 0; culling with modes; the uniform layout (a mask
    without parts writes what step 5 wrote); the detail key following
    parts, ranges and the range scene; a range in the stage reading the
    plane under its scene; the bound on the stage's own output (above).
  - Keys (`develop-pyramid`): Exposure and Lens ▸ Vignetting key the
    stage only through a detail mask's range; the stage's weight of a
    plane pixel under its scene equals, bit for bit, the final pass's
    weight of that pixel after its lens gain and Exposure (a rotated
    frame, an off-centre lens, luminance and colour components).
  - GPU (`tiled_gpu.rs`): ranges, inverted ranges, every mode and 16
    masks of five components against the CPU twin, in the final pass and
    the detail columns (those under a scene with Lens ▸ Vignetting and
    Exposure).
  - Develop view: ranges and components at fit and 1:1 against the CPU
    twin, across tiles; a range with Texture/Clarity rerunning the
    spatial stage; the cached plain frame.
  - Export (`render_core.rs`): ranges reach full, cropped and binned
    renders exactly; disjoint ranges intersected (selecting nothing) are
    byte-identical to no mask.
  - Settings: the round trips, clamping, unknown kinds and modes, the
    shared fixture with a combined mask (presets, copy and sync).
  - Desktop: the components panel and commands, pick, undo labels and
    the 13" fit.
  - CLI: `--mask luminance/colour` and `--mask-component`.
  - The control demo intersects the gradient with a luminance range
    (and checks the export narrows), picks a colour by clicking the
    photo, adds a luminance-only mask, and screenshots each with the
    overlay on.

### Histogram and clipping (#144)

The Develop panel opens with a **Histogram** section (heading id
`histogram`, collapsible like the others): red, green and blue drawn
additively with the luminance as a line, and two clipping triangles, shadows
at the left and highlights at the right. **J** (develop scope), **View ▸
Show Clipping** and a click on a triangle turn on a clipping overlay in the
viewport.

- **What is counted.** The composed, output-referred viewport frame after
  every stage and the final pass: the display codes the screen shows, never
  scene-linear values. 256 bins per channel, one per 8-bit code, plus a
  luminance bin from Rec. 709 weights on the codes
  (`(54 R + 183 G + 19 B + 128) >> 8`). Only pixels that show the photo
  count: the letterbox and anything outside the crop do not (the same
  screen-to-developed mapping, crop rectangle and warp as `tiled.wgsl`).
  The histogram therefore describes what is on screen: the whole photo at
  Fit, the visible part when zoomed in. That is a deliberate,
  cheap choice; a whole-photo histogram at 100 % would need a separate
  render.
- **GPU path.** `histogram.wgsl` is a compute pass over the composed
  frame: a 16×16 workgroup bins a 64×64 block into workgroup-local atomic
  counters and adds the non-zero ones to 4 × 256 global `u32`s, which are
  copied to a mapped buffer. Like a compose, it is one queue submit that
  takes along any stage runs still recorded (#138). The readback is 4 KiB
  and asynchronous
  (`TiledCompositor::histogram` returns a `PendingHistogram`;
  `DevelopView::poll_histogram` collects finished ones, at most four in
  flight, newest wins), so a drag tick never waits for it. It counts only
  frames that passed the presentation gate, and never during a sharpening
  mask/detail preview (the histogram keeps the photo's last one). The CPU
  fallback (#25) counts its own composed frame with
  `histogram::histogram_reference`, the GPU pass's reference;
  `tiled_gpu.rs` checks they agree up to the pixels on the photo's edge
  (a sub-pixel rounding difference there), and that the GPU overlay
  equals the CPU one byte for byte.
- **No reruns.** The pass reads the frame the compositor already drew, so a
  slider tick costs one more small compute dispatch and no source, linear or
  spatial run; frame readbacks stay zero (histogram readbacks are counted
  apart, `stats().histogram_readbacks`). `develop_view.rs`, the ui_check
  exposure drag to +3, the control demo and the `histogram_frame` bench
  check this.
- **Clipping.** A channel clips at display code 255 (highlights) or 0
  (shadows). The triangles light up when any photo pixel clips on that
  side, in the colour of the clipped channels (white when all three); their
  labels give the share per channel ("Highlight clipping: red 5.00 %, …").
- **Colours and sizes.** They are design tokens in `theme.slint` (#150):
  Palette's `histogram-*` and `clipping-*` colours, which Rust reads to
  draw the histogram image and light the triangles, and Metrics'
  `histogram-height` and `clipping-*` sizes. The overlay shader's pure
  red, green and blue match `clipping-red`, `clipping-green` and
  `clipping-blue`.
- **Overlay.** `clipping.wgsl` draws the composed frame into a second
  pooled frame with the clipped pixels marked: solid red where every
  channel is at 255, solid blue where every channel is at 0, and where only
  some channels clip, diagonal stripes in the colour of the clipped
  channels (highlights `/`, shadows `\`) with the photo showing between
  them. The histogram reads the clean frame, so the overlay never changes
  it. It is a viewport display mode like `view.detail_preview`: render-core
  never sees it, so exports are always the photo.
- **Commands.** `view.clipping` (`{"shown": bool?, "side": "both" |
  "highlights" | "shadows"?}`): with no `shown` it toggles (J: off if any
  side shows, otherwise both), and a triangle click toggles its own side.
  Hovering a triangle shows that side while the pointer is there. The
  setting stays on across photos until turned off. `ui.inspect` reports
  `histogram` (pixels, means, per-side counts and clipped channels, and a
  16-bin summary) and `clipping` (what clips and what the overlay shows).
- **Panel.** The histogram image is 256×64, drawn on the CPU from the
  counts (cheap: 1024 numbers) and scaled to the largest interior bin, so a
  clipped spike at 0 or 255 does not flatten the rest. It sits above the
  panel's scroll view, so it stays in view while the controls scroll. On a
  13" screen (1440×891) the section takes about 90 px, so the last
  sections (Transform, Lens) scroll beneath it; collapsed, every control
  fits above the filmstrip again (#106) and nothing is counted.

### Stepping between photos (#52)

In Develop, Left and Right step to the previous and next developable photo
of the Library's current sequence (the grid order, later the filtered
order; offline and unsupported photos are skipped). Each step shows the
photo at once: its stand-in, which stays until the developed photo is
complete at Fit and then fades into it (#196).

- **Stand-ins.** `preview-service::standin` reads a RAW's embedded preview
  through `RawDecoder::inspect` (metadata and preview only, no mosaic),
  box-reduces it to at most 2048 px on the long edge, applies the EXIF
  orientation and frames it with the photo's crop and rotation (see [Crop
  and rotate](#crop-and-rotate-61)). One `develop-standin` thread decodes them for the open photo
  and its five nearest neighbours in stepping order, and the desktop keeps
  that window as Slint images. The Library's decoded 512 px grid thumbnail
  stands in until the embedded preview is ready (a GFX preview is
  4000x3000 and takes 0.1–0.2 s to decode). A stand-in is never edited. A
  photo with develop edits uses its developed grid thumbnail instead of the
  embedded preview, which would show it unedited (see [Developed
  thumbnails](#developed-thumbnails-108)).
- **Hand-over (#196).** At Fit the stand-in is the same picture in the same
  place, so the photo's developed frames wait under it until one is
  complete (`holds_under_standin`: not a draft, every visible tile of the
  target level resident). Showing the first frame at once, as before,
  showed the binned draft upscaled 2–4× wherever Fit needs 1:2 or 1:1
  tiles (the X-Pro2 and K10D on a laptop, the GFX on a larger screen),
  then the tiles filling in from the centre over 0.3–0.9 s, and during
  fast stepping a glimpse of that before the next step: the "blocky,
  expanding" photo change. The complete frame then fades in over the
  stand-in for `Metrics.photo-crossfade` (120 ms, a cut under Reduce
  Motion), an opacity on one image, and the stand-in is hidden after it.
  Zoomed in, or in the crop tool's whole-frame view, the stand-in does
  not match the view and frames show at once. The compare candidate holds
  its stand-in the same way and cuts. `ui.inspect`'s `render.handover`
  reports the frames held and whether the one shown was complete;
  `PHOTO_WORKFLOW_DEVELOP_TRACE=frames` prints a line per frame and
  stand-in.
- **Prefetch.** `preview-service::develop::DevelopPool` owns the open
  photo's `DevelopView` plus parked views of its two nearest neighbours,
  the direction of travel first. A parked view keeps its retained mosaic,
  its binned draft plane and, once warmed, the visible tiles of its Fit
  view on the GPU, and drops its CPU tile cache. Stepping to it re-activates
  it at Fit under the photo's own edits, so its draft (usually its settled
  frame) is composed in the same event-loop turn. Views are keyed by file
  and process version, so edits, undo history and process versions stay
  per photo and a view developed under another process is never reused.
  Views that are no longer neighbours are dropped; parked mosaics are
  bounded to 640 MiB.
- **Decode policy.** RAW decode is whole-mosaic and cannot be cancelled,
  so the pool decides on the UI thread (on the 16 ms Develop timer, never
  blocking it) when decodes start. The open photo's decode starts first and
  may run beside one other decode; prefetch starts only when no decode is
  running and the open photo has its draft, one job at a time (decode a
  neighbour, then warm its Fit tiles), and pauses while the open photo
  still has tiles to develop. While the user steps rapidly (steps less than
  250 ms apart, a held arrow key), the open photo's decode waits until it
  has stayed selected for 150 ms, so a held key does not queue a decode per
  photo. A view abandoned mid-decode is told to stop and counts as running
  until its decode thread ends.
- **Failed decodes.** A photo that cannot be decoded keeps its stand-in
  behind an "Unavailable: <reason>" banner. The reason is a few words
  derived from the error (`RawDecodeError::reason`,
  `DevelopServiceError::reason`: "file truncated", "unsupported format",
  "unsupported camera", "file corrupt", ...), while the full error stays
  in the status label and in `ui.inspect`'s `render.error`, with the
  reason in `render.reason` (#109). The decoder's own panics on malformed
  input (a truncated PEF exhausts rawler's bit pump) are caught and
  reported as malformed files.

Measured with `cargo run --release --locked -p preview-service --example
step_bench -- [--mode steps|cold|rapid] <raw>...` at a 2560x1600 viewport
(release, M2, 16 GB): stepping to a prefetched photo composes its draft in
6–35 ms and settles it in 6–87 ms on the fixtures and ten private Fujifilm
RAFs. Prefetched stand-ins are ready at the step (0–14 ms). Cold steps (no
prefetch) take 66–724 ms to the draft and up to about 1.55 s to settle on
X-Trans, where Fit at this viewport needs 1:2 tiles. Holding the key through
the ten RAFs at one step per 50 ms peaks at 712 MiB RSS (1.03 GiB through
the three fixtures, including the 50-megapixel GFX); the last photo settles
0.35–0.57 s after the key is released. The desktop prints the same
milestones per step with `PHOTO_WORKFLOW_DEVELOP_TRACE=1`, and the
diagnostics overlay shows the pool (parked views, running and abandoned
decodes, retained bytes, hits and wasted prefetches).

### Comparing two photos side by side (#57, #106)

C compares two photos of the Library's sequence side by side, in the
Library's Compare view (as Lightroom's Library Compare): the two selected
in the grid, or the selected (or open) photo and the next developable one.
Develop has no compare of its own; its before/after is Y. The left photo
(the *select*) is open in the develop pipeline but nothing edits it while
comparing (no side panel, editing commands disabled); the right one (the
*candidate*) is shown under its stored edits and process version. Both
show their stored edits.

- **A view of the stage, not of the grid.** Compare reuses Develop's stage
  (the develop pool, the two panes and the filmstrip), so
  `LibraryState.active` (the grid shows) is false while comparing and
  `CompareState.active` marks the view; `layout::View::of` reads the two.
  The header's mode buttons show Library, its title the two file names, and
  its tool buttons (`compare.swap`, `compare.link`, `compare.pick`,
  `compare.develop`, `compare.done`) run the same commands as the keys.
- **Leaving.** D (`compare.develop`) opens the active side in Develop (the
  candidate swaps to the left first, without a decode). Esc, G or C
  (`compare.end`) ends in the grid with both photos selected and the
  select current. C in Develop (`library.compare`) compares the open photo
  with the next.

- **One pool, two visible views.** The candidate is the
  `DevelopPool`'s *companion*: a second visible `DevelopView` beside the
  open photo, with its own develop source, draft, tile cache and GPU
  planes, composed into its own pane texture by the same
  `TiledCompositor`. While comparing, the pool's parked neighbours are the
  next candidates either way (the open photo is already decoded), so
  Left/Right bring in a prefetched candidate. Swapping (S) exchanges the
  two views without decoding; a filmstrip click on the candidate swaps
  too, and on another photo opens it beside the same candidate.
- **Decode policy.** The open photo's decode still goes first; the
  companion's decode may run beside it (the pool's limit of two decodes);
  prefetch starts only when both have their draft and no decode is
  running, one job at a time. A held arrow key's dwell also delays the
  companion.
- **Synced zoom and pan.** `ViewState::follow` brings one side to the
  other: Fit follows Fit; any other zoom is copied as screen pixels per
  image pixel (so 100 % compares pixel for pixel even when the two photos
  differ in size), centred on the same fraction of the image and clamped.
  Input goes to the pane under the pointer (or the active pane for keys and
  the zoom bar), and the other pane follows on the same event while linked
  (L unlinks; linking again brings the other pane to the active one). The
  follower develops interactively while the leader is moving, so both
  settle together, and glides with the leader's animated zooms (#71).
- **Keys and culling.** Shift+Left and Shift+Right choose the active side
  (accent border; Tab switches, and a click on a pane makes it active),
  culling keys cull it without auto-advance, Return picks it (flags it
  Picked through the catalog culling setters), keeps it on the left and
  brings in the next candidate after both photos. Culling and the filter
  apply as usual: candidates come from the filtered sequence, and a pair a
  filter hides stays on screen until it is replaced.

Measured with `cargo run --release --locked -p preview-service --example
compare_bench -- <a> <b> <c>` (two 1280x1600 panes, release, M2, 16 GB,
with other builds running): the two cold decodes run in parallel and both
sides draw their first frame after 0.4 s (X-Trans, PEF) to 0.8–1.1 s
(GFX). Both sides settle at 100 % in 0.3–0.7 s, and 0.14 s after a drag.
A synced 120-frame drag at 100 % takes 0.3–1.0 ms (p50) and at most 13 ms
of UI-thread time per frame; including the GPU, p50 3.3–4.3 ms with no
frame over 16 ms, except 1–3 frames (19–22 ms) on X-Trans when the third
photo's prefetch decode overlaps the drag. Swapping takes 0–2 ms and
advancing to a prefetched candidate draws it in 0–8 ms, settled in
0.1–0.35 s. The pool's GPU planes peak at 205 MiB and its mosaics at 327
MiB; peak RSS is 0.79–0.92 GiB (peak footprint up to 1.08 GiB) for two
GFX views plus a prefetched third, within the 1.5 GiB budget.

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
  thread with its own catalog connection; the latest request wins, and a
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

### Survey: N-up (#132)

N (`library.survey`, View ▸ Survey) shows the photos selected in the grid
side by side, tiled to fit the stage, for culling a burst (Lightroom's
Survey view). It is the N-up companion to Compare, but a different
machine: Compare keeps two live `DevelopView`s, and N of them (each with
its develop source, tile cache and GPU planes) would not fit the 1.5 GiB
budget, so Survey shows previews of the stored edits instead and nothing
of Develop runs. It is Fit only: no zoom or pan.

- **A Library view.** `LibraryState.active` stays true (so `layout::View`
  is Library and the header is the only panel; Shift+Tab hides it) and
  `SurveyState.active` marks the view; the grid and filter bar hide and
  `SurveyView` (`ui/survey.slint`) fills the Library stage, whatever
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

### Collections and the Library sidebar (#228, step 1)

Collections, collection sets and the Quick Collection follow
[Collections and keywords](design/collections-and-keywords.md); the
Library sidebar is the shell of
[Folders and volumes](design/folders-and-volumes.md) with CATALOG and
COLLECTIONS only.

- **Catalog.** `library` v8 adds `collections` (a tree through
  `parent_id`, `ON DELETE CASCADE`; sibling names unique by an NFC,
  lower-cased `name_key`; `AUTOINCREMENT` ids, so undo puts a deleted
  collection back under its id and nothing else can have taken it) and
  `collection_photos`, plus the keyword tables, created empty so the
  version is not split across #228's steps. `catalog_sqlite::Library` reads
  the tree with counts in one query (a set counts the distinct photos
  below it), lists a collection's photos (a set's: every photo below it,
  once) and All Photos in path order with the grid's filter, and changes
  memberships in one transaction that reports what changed, for undo.
  v8 applies on top of #227's v7; until v7 lands there is no v7 entry.
- **Sources.** `library::collections::Source` is what the grid shows: a
  folder (scanned by the indexer as before), All Photos, or a collection.
  Catalog sources are read synchronously when shown and again when their
  members change (a current photo that left steps to the one in its
  place); the filter is kept per source. A folder's scan keeps running
  when another source is shown; #227's FOLDERS lists the folder (this step
  kept a CATALOG row for the folder last opened until then).
- **Sidebar.** `Sidebar` keeps the collection list, the target collection
  and its members (for ●), and flattens the open levels of the tree into
  `CollectionState.rows`, one Slint list item per visible row, so
  #227's FOLDERS and the KEYWORDS section are more sections of the same
  list. It is the grid's side panel in `layout` (Tab, the splitter, Shift+Tab);
  its own width (`LayoutState.library-side-width`) and shown state
  (`LibraryState.sidebar-shown`) are the grid's, not the current view's,
  so the grid behind the Loupe and Develop never reflows. The layout file
  gains a `layout=2` line; older files show the sidebar. Closed levels and
  the target are kept there too (`library.sidebar_closed`,
  `library.target`).
- **B.** `library.collection.toggle` applies to what culling applies to:
  the grid selection, the Loupe's and Develop's photo, Compare's active
  side, Survey's active photo. It adds unless every photo is in the target
  already, then removes; `advance` (Shift-B) moves on as the culling keys
  do. Outside the grid it reports with a toast. The tools take every key,
  so B does nothing in the crop, spot and mask tools.
- **Undo.** Every change is one `LibraryStep::Collection` on the Library's
  undo stack, holding what changed (`CollectionOp`: the photos added, the
  memberships removed with their times, a created, renamed, moved or
  deleted subtree), so undo and redo replay exactly that. Choosing the
  target is a preference, not a step.
- **Control.** `library.source`, `library.sidebar` and
  `library.collection.{new,rename,move,delete,add,remove,toggle,target,pick,clear}`;
  `ui.inspect`'s `library` gains `source`, `sidebar` (shown, width,
  sections, rows), `target_collection`, `collections` (the tree with
  counts), `collection_dialog` and `in_target`; `info` gains
  `collections`; Survey's tiles `in_target`.
- **Cost.** Measured on an M-series laptop under heavy load (release):
  migrating a copy of a real 102-photo v6 catalog to v8 took 11 ms
  (with the backup). With 50,000 synthetic photos in 20 collections of
  2,000 under one set: All Photos read 102 ms, a 2,000-photo collection
  5 ms, the set (11,500 distinct photos) 34 ms, the collection tree with
  counts 15 ms, B on one photo 0.08 ms and a photo's collections 0.02 ms.
  All Photos is read synchronously for now; past ~100k photos it should
  move to the indexing thread.

### The keyword tree (#228, step 2)

Keywords follow [Collections and keywords](design/collections-and-keywords.md):
one tree, a photo given a keyword implicitly has every keyword above it.

- **Catalog.** `library` v9 moves every photo's effective keywords (the
  descriptive edit's list if there is one, else the file's) into
  `keywords` (a tree through `parent_id`; sibling names unique by the NFC,
  lower-cased `name_key`, so `ÆRØ` and `ærø` clash and `Æ` never folds to
  `AE`; synonyms and the three export flags) and `photo_keywords` (the
  assigned keywords only; ancestors are implied). A name is placed at the
  path of the file's `|`-separated hierarchical keyword ending in it, else
  on the one keyword of that name, else at the top level. The keyword list
  leaves `photo_descriptive_edits`, so the tree is the only copy.
  `keywords_name` indexes names anywhere in the tree.
- **Ownership.** `photos.keywords_origin` is `file` until the keywords are
  changed here (assign, remove, merge, delete), then `catalog`. Indexing
  a file-owned photo replaces its assignments with what the file says,
  placed as above; a catalog-owned photo's are never touched by a scan.
  Renaming, moving and editing keywords keep the origin: the photo's
  keywords are the same keywords. Lightroom's import (step 4) places whole
  paths; see below.
- **Reading.** `LibraryPhoto.keywords` (`PhotoKeywords`) holds the
  assigned ids (read with the row by one `group_concat`), their scope
  (with every ancestor, for the filter, the chips and the checkboxes) and
  the lower-cased search text (names, ancestors, synonyms).
  `effective_descriptive` lists the assigned names, sorted. A keyword
  filter or source is SQL: `photo_id IN (… keyword_id IN <recursive
  subtree>)`. Counts (photos per keyword with its subtree, each photo once)
  walk `photo_keywords` once in Rust, stamping each ancestor per photo.
- **Changes.** `Library::{create,assign,edit,merge,delete}_keyword(s)` and
  `purge_unused_keywords` each run in one transaction and return a
  `KeywordChange` (the subtree's rows before and after, assignments added
  and removed, origins changed), which `undo_keywords`/`redo_keywords`
  replay exactly; ids are `AUTOINCREMENT`, so undo puts a deleted keyword
  back under its id. In the desktop each change is one
  `LibraryStep::Keywords`.
- **Desktop.** `library::keywords` keeps the tree, counts and which levels
  are open (`library.sidebar_opened`, shared with FOLDERS; keyword levels
  start closed), and adds KEYWORDS rows to the sidebar's one list, after
  FOLDERS and COLLECTIONS and independent of them. Checkboxes come from the edit targets'
  scopes in memory. Typed keywords go through `KeywordTree::resolve`: a
  name, a `>` path or a pasted `|` path; a bare name in several places is
  an error naming a path. The Info field's names resolve against the
  photo's own keywords first.
- **Control.** `library.keyword.{assign,new,edit,merge,delete,purge,filter}`,
  `library.source {kind: keyword}`, `library.sidebar {section: keywords}`
  and `library.filter`'s `keyword` (a name, a path or `#id`, filtering the
  subtree); `ui.inspect`'s `library` gains `keywords` (`count`,
  `targets`, the `tree` with each keyword's `path`, `photos`, `selected`,
  synonyms and export flags, the sidebar `filter` and the `dialog`),
  sidebar rows gain `check`, `dimmed` and `locked`, and `info` gains
  `keywords` (paths).
- **Cost.** Measured on an M-series laptop (release) with
  `the_keyword_tree_at_scale` (ignored; `cargo test --release -p
  catalog-sqlite --test keywords -- --ignored --nocapture at_scale`):
  100,000 photos with three of 2,000 leaves each (2,220 keywords, 300,000
  assignments). Counts 28 ms, the tree 2 ms, checkboxes for 1,000 selected
  0.2 ms; a keyword as the source 6 ms for 150 photos, 33 ms for 1,400 and
  256 ms for 14,150, of which the subtree query is 18 ms and the rest
  reading the rows (All Photos takes 2.1 s with or without keywords, about
  half of it decoding the descriptive JSON). Assigning a new path to 5,000
  photos takes 230 ms (undo 204 ms), deleting a keyword with 110 below it
  and 14,150 photos 324 ms (undo 311 ms), a rename 0.1 ms. The writes are
  I/O-bound: photo ids are random UUIDs, so 5,000 photos touch most pages
  of `photo_keywords` and `photos`, and the commit runs a WAL checkpoint
  (without it, assigning takes 119 ms). Indexing adopts a file's keywords
  for 0.23 ms per photo. Migrating to v9: a copy of a real 102-photo v6
  catalog 28 ms (v7, v8 and v9 with the backup), 100,000 synthetic photos
  from v8 4.0 s.

### Exporting keywords with their hierarchy (#228, step 3)

Export writes keywords per [the design](design/collections-and-keywords.md#export).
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
  `|`-separated paths. Without catalog keywords (the CLI, or a photo with
  no catalog record) the file's own keywords are used, its paths kept with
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
  (catalog), the writer's unit tests (namespace, shortening order, IIM
  fitting), `keyword_choices_are_embedded_and_read_back` (render-core;
  read back by raw-loader, by an IPTC-only reader and by exiftool when it
  is installed) and the desktop's
  `export_writes_keywords_with_their_hierarchy_or_leaves_only`, which
  exports Lightroom's `Places › Denmark › Copenhagen` with Denmark
  excluded and København a synonym from the dialog both ways.

### Lightroom keywords and collections, and the backfill (#228, step 4)

The Lightroom import brings Lightroom's keyword tree and its collections,
per [the design](design/collections-and-keywords.md#lightroom-import). No
schema change: `lightroom_items` (created empty in v8) and the links'
existing JSON columns carry it.

- **Reading.** `Catalog::read` (and `Catalog::read_trees`, which skips
  images, for the backfill) reads every keyword with its parent, synonyms
  and the three export flags, and every set, collection, smart collection
  and the Quick Collection with its parent; a smart collection's first
  rule comes from its Lua table in `AgLibraryCollectionContent`
  (`smart_rules`). Applied keywords are those on any Lightroom image, plus
  their ancestors; the rest are "unused", imported only when asked.
- **Placing.** `lightroom-import` hands `catalog-sqlite` a `LightroomTree`
  (parents before children) and per photo the keywords to assign and the
  collections to join. `lightroom_tree::place_tree` finds each item first
  through `lightroom_items` (`catalog_path`, `kind`, Lightroom `id_local`,
  local id: wherever it was moved or however renamed since), then by name
  under the same parent (case-insensitive `name_key`, so collections merge
  by path), else creates it; a set or collection whose name a sibling of
  the other kind has becomes "Name (Lightroom)". Collections go at the
  top level; Lightroom's Quick Collection is the top-level collection
  "Quick Collection (Lightroom)". Keyword names with this app's separators
  (`, ; > › |`, line breaks) get `-` and are listed. Synonyms are merged;
  export flags are set on keywords created or found through
  `lightroom_items`, and a keyword of this catalog's own found by name
  keeps its own.
- **Keywords per photo.** The policy decides as for the other fields
  (`plan::decide`); keywords compare as paths. `same_keywords` treats a
  photo whose keywords are Lightroom's paths, or their levels as flat
  top-level keywords, as equal, so those are tidied under every policy;
  flat top-level keywords the change leaves unused and childless, and
  named like a level of the tree, are deleted (`delete_flat_copies`).
  Memberships are added under every policy.
- **Links.** `keyword_paths_json` and `collections_json` hold
  `[{"path": [...], "id": n}]` (`LinkedPath`): the levels as Lightroom
  names them and its `id_local`. The first form (strings joined with `|`
  and `/`) is still read.
- **Undo.** Everything placed is recorded in a `TreeChange` (created rows,
  changed keywords, assignments, memberships, `lightroom_items` and link
  rows before and after, deleted flat copies). `undo_tree` takes it back
  and deletes what it created unless it has been used since (a photo
  added or assigned by hand, or a child), returning `TreeUndone` for the
  undo step's label; `redo_tree` recreates rows under their ids. The
  import's `restore_lightroom_import` does it in the same transaction as
  the culling and edits.
- **Backfill.** `Backfill::plan` reads links still in the first form,
  grouped by catalog. When the `.lrcat` is at its recorded path it is read
  (`immutable`, read-only, as for the import) to resolve each stored
  string to Lightroom's item, telling names containing `/` or `|` from
  nesting and bringing synonyms and flags; otherwise strings are split and
  the split collection paths listed. `Backfill::run` applies it in one
  transaction (`Library::backfill_lightroom`), or rolls it back for the
  dry run. Each stored keyword the photo still has, flat or at a path,
  moves to its path; flat levels are taken off; one taken off on purpose
  since is not added back. Links are rewritten to the new form, so a
  second run finds nothing. Links of undone imports are skipped. Empty and
  smart collections were never stored, so the backfill does not create
  them.
- **Desktop.** The dialog's COLLECTIONS AND KEYWORDS section, the
  "Also import unused keywords (N)" checkbox beside the policy and a
  details disclosure; the backfill reuses the dialog (Library ▸ Apply
  Lightroom Collections and Keywords…) and is one `LibraryStep::Backfill`.
  Control: `lightroom.unused {include}` and `lightroom.backfill {apply?}`;
  `ui.inspect`'s `lightroom` gains `backfill`, `tree`, `unused_label`,
  `include_unused` and `details`.
- **Cost.** On a copy of Thomas's 1.3 GB catalog (laptop, release):
  reading 2.6 s as before, the plan 0.1 s; the import with 482 keywords,
  226 sets and 439 collections 12 ms, undo 13 ms, a re-import 4 ms. The
  backfill reads the tree in 18 ms.

### Smart collections (#228, step 5)

A smart collection's photos are whatever its rules match now, per
[the design](design/collections-and-keywords.md#smart-collections). No
schema change: v8's `collections.rules_json` holds the rules and
`kind = 'smart'` marks the row; smart collections have no membership rows.

- **Rules.** `catalog_sqlite::CollectionRules` (`smart.rs`) parses and
  writes `{"version": 1, "match", "rules"}` with groups one level deep.
  Unknown versions, fields and operators are refused, not dropped, so a
  newer catalog's rules are never silently narrowed. References are ids
  (keywords, collections, volumes; folders as `{"volume", "path"}`), so
  renames and moves keep them; a keyword given as a path is resolved to its
  id when saved.
- **SQL.** A `Compiler` turns the rules into one `Condition` (SQL text,
  bound values, and whether it reads the folder or volume) over the photo,
  its metadata and its descriptive edits. Text rules compare
  `pwl_fold(...)`, a Rust function registered on every connection (NFC,
  case-folded, accents removed, as the Library search). Keyword rules use
  the keyword tree, so a keyword matches its subtree; collection rules read
  memberships, or expand a smart collection's own rules (a circle of smart
  collections is refused when saved). Capture dates compare local-calendar
  days; relative ranges ("in the last 12 months") are
  `date('now', 'localtime', ...)`, so they move with the clock. The folder and volume joins are added only when
  a rule reads them: with them SQLite visits photos in folder order with a
  lookup each, several times slower for metadata rules at 100,000 photos.
  For the same reason the grid's row query (`Condition::rows_sql`) selects
  the matching ids in a subquery and joins the rest by id.
- **Library API.** `create_smart_collection`, `smart_rules`,
  `set_smart_rules`, `check_rules`, `count_rules`, `smart_counts` (every
  smart collection, and every set with one below it, in one pass),
  `collection_photo_ids` and `rules_photos`. Adding photos to a smart
  collection is refused with a reason; the Add to Collection picker and the
  target never offer one.
- **Counts off the UI thread.** `apps/desktop/src/library/smart.rs` runs a
  `Counter` thread with its own read connection. It recounts after a change
  (the UI's writes bump `Library::change_counter` and say so at once;
  others' commits show in `PRAGMA data_version`, polled every 250 ms), at
  least 500 ms apart, and then lists the photos of the smart source on
  screen so the grid follows its rules. The editor's rules are counted
  150 ms after the last change; a newer request replaces an older one, and
  an incomplete rule is left out of the count. Answers come back on a
  channel the UI drains on its update tick (`drain_smart`); an editor count
  for rules changed since is dropped, and the grid reloads only when the
  smart source's members differ from the rows shown.
- **Editor.** `ui/smart.slint` (`SmartState`): one row per rule with field,
  operator and value controls shaped by the field (dropdown, text, number,
  date, range), groups one level deep, match any/all, and the live count.
  What is typed stays a `DraftRule` until counted or saved, when names and
  paths are looked up; errors name the rule and block Save.
- **Undo.** Creating is a `CollectionOp::Created` step as for collections;
  editing rules is `CollectionOp::Rules { before, after }` ("Edit rules of
  Name"); delete and restore carry `rules_json` with the row.
- **Control.** `library.collection.new {kind: "smart", name, rules}`
  (without `name` it opens the editor) and
  `library.collection.rules {collection, rules?}` (without `rules` it opens
  the editor); both take a folder rule's value as the folder's absolute
  path too (`rules_from_value`). `ui.inspect`'s collections are `"kind": "smart"` with their
  current count in `photos`, and `library.smart_editor` shows the open
  editor's rows, count, `count_ms` and error.
- **Lightroom.** `lightroom-import/src/smart.rs` reads the stored Lua table
  as data (a small parser for tables, strings, numbers and booleans, never
  evaluated) into a `SmartGroup` and maps it with `map_smart`. Any rule
  with no counterpart here keeps the collection skipped, and the dry run
  lists it with that rule and why. Imported smart collections are placed
  like collections (`lightroom_items`, merge by name); a re-import keeps an
  existing one, and the import's undo keeps one whose rules were edited
  since. On a copy of Thomas's catalog 11 of 15 smart collections import;
  the rest use *File type is Video*, *Has GPS data* and *Edit date*.
- **Cost.** `smart_collections_at_scale` (ignored test in
  `crates/catalog-sqlite/tests/smart.rs`) on 100,000 synthetic photos,
  laptop, release, load average 30–60: counts 5–150 ms (rating 42 ms,
  keyword subtree 69 ms, last 12 months 91 ms, camera contains 111 ms,
  title and ISO 153 ms, folder 5 ms); every one of 11 counts 0.5–0.75 s on
  the worker; a smart source's grid load 16–930 ms against All Photos'
  2.0 s. Before the join change, date and camera counts took 400–800 ms.

### Open files (#180)

macOS starts processes from Terminal, SSH and Finder with a soft limit of
256 descriptors (`launchctl limit maxfiles`). `open_files::raise_limit`,
first thing in `main` and once in the UI checks' harness, raises the soft
`RLIMIT_NOFILE` towards the hard limit, at most to 10 240 (`OPEN_MAX`, the
most macOS's `setrlimit` accepts), and never lowers it. `ui.inspect`
reports `open_files` (the count from `/dev/fd`, the soft and hard limits
and the budget).

The app's own use is small and bounded: each catalog connection holds the
database, its WAL and its shared-memory file; the indexer's workers (at
most six) and the developed-thumbnail renderer's two threads each hold the
RAW they are reading; thumbnails and caches are written and closed. The
budget, `open_files::BUDGET`, is 128, half the launch limit, so even one
descriptor leaked per photo of a 120-photo session exceeds it. Two checks
hold the app to it: `ui_check::a_long_library_session_stays_within_the_open_file_budget`
runs a session in a process of its own (120 photos indexed, scrolled to
the end, every tenth opened in Develop and back, an edit pasted onto all
of them, a dozen in a debug build, so every thumbnail is developed and
the cache trimmed) and checks the peak count and that shutdown returns to
the starting count; control demo step 7 checks the real app's count and
raised limit while surveying.
Measured (release, M2, load about 60): 4 descriptors at the start, 15 at
most while indexing, 17 at most in the whole session, 4 after shutdown.

The UI checks used to leak instead: a shown Slint window keeps its
component alive until hidden, and with it the `Rc<Editor>` and
`Rc<LibraryController>` its callbacks hold and their catalog connections.
The harness never hid its window, so each check left about ten
descriptors open, about 250 by the end of a run; at macOS's 256 the
parallel checks then failed with "Too many open files" and "unable to
open database file". `Harness` now hides its window on drop, and a run
returns to the same handful of descriptors between checks.

### Quitting (#234)

Quitting used to join every background thread, so it waited for whatever
decode or render was in flight: about 2.5 s with a photo just opened in
Develop and up to 3.3 s while developed thumbnails rendered (release,
load 40–60). It is now prompt whatever is in flight, with a 300 ms budget
in release, in two phases (`apps/desktop/src/quit.rs`):

1. **Stop.** Each owner of threads has `stop_threads`, which signals its
   threads (cancel flags, closed queues, stop commands) and hands over
   their `JoinHandle`s without waiting: the Library (indexer and its
   background synchronisations, thumbnail loader, developed-thumbnail
   renderer, Survey, offline previews, Lightroom thumbnails, volume
   monitor), export and the Develop pools. `shutdown` is `stop_threads`
   plus joining, for tests and `--commands`.
2. **Wait, then leave.** The app waits one shared grace (`quit::GRACE`,
   120 ms) for all of them together, logs the names of those still
   running (`quit: left 1 running: develop-open`) and exits without them.
   Then it closes the write gate (below) and logs each step's time
   (`quit: shut down in 121 ms (ui 0, stop 0, wait 120, writes 0)`) and
   the total once everything is dropped (`quit: released in 122 ms`).

Cancellation reaches into the long work so most threads finish inside the
grace: `RawDecoder::decode_with` checks its flag before reading the file
and between rawler's stages, `MosaicSource::with_options_cancellable`
before developing and in the lateral chromatic aberration loop (its
slowest part: 1.4 s of a GFX 50R's 2.4 s), and render-core's
`develop_source` between the decode and the develop and after the clarity
base. A read stuck in the kernel (a stalled volume) cannot be interrupted;
it is simply left.

Leaving a thread is safe because of what it can be doing:

- **Reading or decoding** (the thumbnail loader, which only reads cached
  JPEGs; the Develop pools, which write nothing): nothing to lose. The
  thumbnail loader also checks its closed queue after each read, so a
  stopped worker sends nothing more.
- **Writing a file**: every write of the thumbnail store
  (`write_atomically`: thumbnails, previews, developed thumbnails) and of
  exports (`export::write::place`) enters `render_core::writes::WRITES`
  and writes a temporary file renamed into place. Quitting closes the
  gate (`WriteGate::close`), waiting up to 2 s for writes already under
  way; a write that has not started is refused (`Interrupted`, or
  `ExportError::Cancelled`). A file is therefore whole or absent, never
  half written; a write still going after those 2 s (a stalled volume)
  can at worst leave its hidden temporary file, never a final name.
- **A catalog transaction** (the indexer, offline previews, Lightroom
  thumbnails): SQLite rolls back a transaction that never committed when
  the catalog is next opened. A thumbnail written but not yet recorded is
  an orphan file the next scan overwrites under the same key, as after a
  crash or a cancelled scan.
- **Moving thumbnails between the cache and the durable store** (the
  offline pass, when a volume's thumbnail keeping changes): the files and
  the catalog rows naming their storage must change together, or a row
  would name a folder without its file. Each batch holds one write of the
  gate from its first move to the transaction recording it, so quitting
  waits for both or neither. A batch is small (`MOVE_BATCH`, 32 files)
  and stops moving after 250 ms, on cancel, or when a copy across disks
  is refused, and records what it moved, so it fits well inside the 2 s
  the gate waits.
  Lookups are tolerant as well, for a crash or a write past those 2 s:
  `ThumbnailStore::load`, `contains` and `entry_path` look for an
  embedded or Lightroom thumbnail in the other storage when it is missing
  from its own (one extra look, only on a miss), and `load` moves a file
  found there back to where its row says, so the next pass, which goes by
  the rows, keeps it where the volume's keeping wants it.
  `offline_quit.rs` closes the gate as the first files move and checks
  that every row names a folder holding its file.

A Lightroom import under way is still waited for: the user started it and
it records its result in one go.

The loaders' `Drop` no longer joins either (the developed-thumbnail
renderer, Survey's loader, the thumbnail loader): dropping one with a
decode stuck in a read returns at once, which
`dropping_the_*_does_not_wait_for_a_stuck_*` check with a FIFO standing in
for the RAW.

The control demo times each launch's quit from `app.quit`'s 100 ms delay
to the process's exit, prints it with the app's `quit:` lines and fails
the step over budget: 300 ms for a release build, 3 s for the debug build
it runs (generous, for loaded machines).

Measured (release, M2, load 75–115; external wall time from the quit to
the process's exit; three runs each):

| In flight | Before | After |
|---|---|---|
| Nothing | 19–25 ms | 14–22 ms |
| First scan of 30 RAWs | 385–806 ms | 94–104 ms |
| A photo just opened in Develop | 2162–3147 ms | 182–196 ms |
| Survey of 30 photos | 183–328 ms | 12–22 ms |
| Developed thumbnails after a paste | 2287–3320 ms | 147–152 ms |
| Export at original size | 1004–1785 ms | 21–32 ms |

### Volumes (#227, step 1)

The catalog files every folder under a volume (see [Volumes in the durable
catalog](library-and-catalog.md#the-durable-catalog) and
[the design](design/folders-and-volumes.md)). Keeping volume state current
must never block the UI: a dead SMB share can hold a `stat` for minutes.

- **The monitor.** `library_index::VolumeMonitor` owns one thread and its
  own catalog connection. It reads the mount table with
  `getfsstat(MNT_NOWAIT)` (its own buffer, so it is thread-safe, unlike
  `getmntinfo`), which reports what the kernel already knows without
  asking any file system, every 30 s and whenever asked. Events come back
  over a channel with the Library's wake-up notifier, like the indexer's.
- **Touching only what matters (#308).** Each mount is first *described*
  without device I/O: the table entry plus what DiskArbitration already
  holds about the disk (`MountSource::describe`). That is enough to match
  every catalogued disk by its file-system UUID and every share by its
  URL. A mount the catalog has no folders on, that resembles no
  catalogued volume and that the app was not asked about is never
  identified further or probed. Only volumes that matter (catalogued
  folders, an open question, Import's source or destination, a path the
  user chose) are *identified* (`identify`, which may read `NSURL` for a
  share's remount URL) and *probed* (a `stat` and listing of the mount
  point). Descriptions and identities are cached per mount
  (`MountKey`: mount path and `f_fsid`) for the session and forgotten
  when the mount leaves the table.
- **One stuck thread per volume, at most.** Anything that may touch a
  volume runs through `library_index::touch_volume` (or `touch_path`),
  a process-wide guard keyed by `MountKey`: the work runs on its own
  thread with a deadline (3 s for the monitor's probes). Only one call
  runs on a mount at a time; once a call has run past its time the
  volume is *not responding* (`volume_not_responding`) and every further
  call returns at once, starting nothing, until the stuck call returns
  or the mount is unmounted or mounted again (`forget_mount`). The
  monitor's retries (5 s doubling to 60 s) therefore cost nothing while
  a call is stuck, and resume once it answers. Import's free-space
  check, `library.open_folder`'s folder check and reopening the last
  folder at launch (250 ms on the UI thread; a folder on a stuck disk
  falls back to All Photos, "…which is not responding") use the same
  guard. Questions that only ask the system about a disk
  (DiskArbitration's description, whether it is a memory card) go
  through `ask_system_until`: the same one-at-a-time rule and deadline,
  but a separate guard, so a disk stuck in I/O is still described and
  matched by its UUID (it shows *Not responding*, not Offline, and is
  never catalogued twice).
- **The desktop's part.** `library::volumes::DesktopMounts` describes
  disks from DiskArbitration (`DADiskCopyDescription`: file-system UUID,
  volume name, internal, removable media, device protocol), through a few raw bindings to the
  system framework; it is mach IPC to `diskarbitrationd`'s cached
  description, not I/O to the disk. `NSURL` resource values (inside an
  autorelease pool) are read only when a volume matters and is a share
  (its remount URL) or has no UUID. `volumes::Observer` registers for
  `NSWorkspace`'s mount, unmount, will-unmount, rename and wake
  notifications and `NSApplicationDidBecomeActive`; each only sends the
  monitor a refresh request. Removed on drop.
- **The mount source is injected (#309).** `LibraryController::new`
  takes its `MountSource`: the app passes `DesktopMounts`, the window
  checks a fake table (`ui_check::fake_mounts`: the startup disk from
  `getfsstat`, plus the disks and cards a check sets up), so no check
  asks the drives plugged into the machine running it. One opt-in test,
  `real_desktop_mounts_describe_the_startup_disk_only` (ignored by
  default), exercises the real source against the startup disk only.
- **Quit and the kernel.** Quit stops the monitor without waiting for
  its volume threads (a stop flag ends any wait on a volume within
  10 ms) and closes the windows and the catalog at once. A thread stuck
  in an uninterruptible kernel wait on a dead disk or share cannot be
  cancelled by anyone; there is at most one per volume, it holds no
  catalog connection, and the process exits around it. If macOS itself
  cannot finish tearing down that I/O the process may linger as a zombie
  until the device times out; nothing in user space can avoid that.
- **Scans.** `IndexService` asks the monitor which volume holds a folder
  (`VolumeHandle::volume_for`, with a timeout) and canonicalises the path
  on the scan thread under the same deadline, so opening a folder does no file
  system work on the UI thread; the scan's snapshot carries the canonical
  path back, and the Library re-keys its folder and filter to it.
  `library.open_folder` still rejects a path that is not a folder, waiting
  at most 250 ms and leaving a slower answer to the scan. After each scan
  the monitor announces the volumes again with fresh photo and missing
  counts.
- **The Library.** A `VolumeEvent::Volumes` re-derives each row's
  availability in place (volume online: online or missing as last scanned;
  otherwise offline), rewrites row and folder paths when the open folder's
  volume moved, and rescans the open folder when its volume came back. A
  `Question` opens the content-probe dialog (`ui/volumes.slint`), whose
  buttons run `library.volume.identify`.
- **Commands and inspection.** `library.volume.connect`, `.rename`,
  `.identify` and `.refresh`. `ui.inspect` reports `library.volumes` (id,
  name, label, kind, state, mount path, share URL, file-system UUID,
  aliases, photos, missing, last online), `folder_volume`,
  `volume_question`, `availability` (the folder's online, offline and
  missing counts) and `current` (the current photo's availability and
  volume).

### Folders and the Library sidebar (#227, step 2)

FOLDERS joins #228's sidebar shell between CATALOG and COLLECTIONS, as
[the design](design/folders-and-volumes.md#the-library-sidebar) lays out.
No schema change: library v8's `folders`, `library_roots` and `scans`
(with v7's `scans.folder_id`) hold everything.

- **The tree.** `library::folders::FolderTree` is built from the catalog
  only, never the file system: the volumes (the monitor's, with their
  states), the outermost catalogued folders (`library_roots` inside another
  are folded into it) and `Library::folder_counts`, every `folders` row
  with its own photo and missing counts from two grouped queries over the
  `(folder_id, file_name)` index. Folders between a catalogued folder and
  a counted one are synthesised; one backward pass sums each subtree, so
  counts include subfolders. Folders with no photos below them are left
  out unless catalogued or *missing folder*. The tree is read again at
  once after a scan, a volume event and an addition, and at most once a
  second while a scan or synchronisation reports photos.
- **Rows and keys.** FOLDERS adds rows to the same flattened
  `CollectionState.rows` list: the section, `volume.<id>` and
  `folder.<volume>:<relative path>` (with `%`, `,` and line breaks
  escaped). Volumes and catalogued folders are open unless closed
  (`library.sidebar_closed`), folders below them closed unless opened
  (`library.sidebar_opened`); both are kept with the layout. A row's
  badge says *offline*, *unresponsive*, *no access*, *N missing* or
  *missing folder*; its hint shows a nested catalogued folder's path.
  CATALOG's row for the folder opened last is gone: FOLDERS lists it.
- **Sources.** `Source::Volume` reads every photo on the volume from the
  catalog (`photos_on_volume`). A folder is opened as before (catalog rows
  first, then a scan); with Library ▸ Include Subfolders off
  (`library.source {"subfolders": false}`, for the session) it shows only
  the folder's own photos (`photos_in_folder`) and the scan's results are
  narrowed to match. The header's label names the place as FOLDERS does
  (*This Mac ▸ Rome ▸ Day 2*); a click on it runs `library.sidebar
  {"reveal": true}`.
- **Nesting.** Opening or adding a folder inside a catalogued one does not
  catalogue it again; a folder around catalogued ones becomes a new
  catalogued folder and they show inside it.
- **Scans.** A scan covers a subtree (`begin_scan_at`): photos it did not
  see become missing only inside it. `seen_scan` keeps the newest scan
  that saw a photo, so an older scan finishing last cannot mark it
  missing. Listing uses `getattrlistbulk` (names, types, sizes, times and
  inode change times in one call per batch), falling back to `read_dir`
  where a file system does not support it.
- **Background synchronisation.** `IndexService` keeps one `SyncRunner`
  thread per volume at utility QoS with two workers, queueing folders
  (`sync`, `add_folder`) and skipping one a newer completed scan already
  covers. A gate pauses every background walk while a foreground scan (a
  folder being opened) runs; walks resume rather than restart. A volume
  that comes online has its catalogued folders queued; nothing is walked
  at launch. Events: `Background {volume, folder, Started | Updated |
  Finished}`, `SyncIdle`, `Added`. The volume's row shows three dots
  stepped by a Slint `Timer` every 250 ms while it walks (still under
  Reduce Motion), so nothing animates when idle.
- **Commands and inspection.** `library.folder.add` (`path`, `show`; no
  longer on a menu since #305), `library.folder.sync` (`folder` or `volume`, else the
  source's), `library.source` (`kind: volume`, `folder` by `id`,
  `subfolders`), `library.sidebar` (`section: folders`, a row key,
  `reveal`) and `library.volume.connect` without a volume. `ui.inspect`'s
  `library` gains `folders` (`volumes` with their trees of `id`, `name`,
  `path`, `photos`, `missing`, `folder_missing`, `catalogued`, `children`;
  `subfolders`; `tree_ms`) and `scans` (`volume`, `folder`, `state`
  walking, paused or queued, `foreground`); `library.volumes` stays #232's
  report. Sidebar rows add `badge`, `dimmed` and `busy`.
- **Deferred.** Volume Info…, Add Folder Inside…, the rows' ⋯ button and
  the sidebar's filter field come with later steps; the rows' right-click
  menu has Connect, Show in Finder, Synchronize, Include Subfolders and
  Rename…, and step 4 adds Find Missing Folder… and Remove from Catalog….
- **Cost.** Measured on an M-series laptop under heavy load from other
  builds (release), with 100,000 synthetic photos in 5,000 folders under
  one catalogued folder: `folder_counts` 7.7 ms (147 ms with one grouped
  query that also counted missing photos), building the tree 3.4 ms, the
  volumes and catalogued folders 0.03 ms; a year's 5,000 photos with
  subfolders 13 ms and the volume's 100,000 photos 248 ms as sources.
  Listing 20,000 photos in 211 folders: `getattrlistbulk` 0.033 s against
  0.074 s for `read_dir` with a `metadata` per photo on the internal SSD,
  0.149 s against 0.215 s on a freshly attached APFS disk image. On an
  SMB share each `metadata` is a round trip, so the gap should be far
  wider there; `cargo run --release -p library-index --example list_bench
  -- /Volumes/<share>/<folder>` measures it (run twice, take the second).

### Offline previews (#227, step 3)

Photos on network and external volumes keep what is needed to look at
them while their volume is away, as
[the design](design/folders-and-volumes.md#previews-for-offline-photos)
lays out: the store, the policy and the background pass (#238), then
Offline Previews… and the offline UI (the bullets from *Viewing offline*
on).

- **Schema (library v10).** `volumes.preview_policy` (`none`, `viewed`,
  `selected`, `all`; `selected` by default) and `preview_rules_json`
  (`{"picked":true}` by default; `rating`, `months`, `collection`);
  `folders.offline` (`pin`, `exclude` or null); `preview_cache.store`
  (`cache` or `durable`), `last_shown_unix_ms` and `stale`, with an
  eviction index; and `library_settings` for the budget (20 GB) and where
  thumbnails go. `collections.offline` is v8's. #228 step 2 takes v9;
  the migration list skips it.
- **The durable store.** `<catalog>.previews/` beside the catalog, outside
  `~/Library/Caches`, so macOS never purges it: `thumbnails/…` for every
  photo on a network or external volume (`ThumbnailKeeping::Durable`, a
  trial; `cache` moves them back) and `previews/…`, 2048 px JPEGs at
  quality 85 (`PREVIEW_LONG_EDGE`), embedded or developed. Photos on
  This Mac keep using the purgeable cache. `ThumbnailStore` writes and
  reads both and records which store an entry is in; thumbnails already
  in the cache move over in batches.
- **What a photo needs.** `catalog_sqlite::need_for`: a collection or set
  marked Available Offline pins (and beats Not Offline on a folder); else
  the nearest marked folder decides; else the policy: *None* never,
  *As viewed* viewed, *All* pinned, *Selected* pinned when a rule matches
  (picked; rated at least N; captured in the last N months; in any
  ordinary collection, smart and Quick Collections aside) and viewed otherwise. A photo with
  settings that show (`shows_develop_edits`) wants a developed preview
  keyed by its render key; others the embedded one. A stored preview
  whose key is not the wanted one but whose file is unchanged is
  **stale**: kept, shown only while the original is offline, re-made when
  online.
- **The pass.** `library_index::OfflinePreviews` owns one thread at
  utility QoS. A *poke* (a policy, rule, mark or budget, culling, a
  collection, a settings paste or sync, a scan or synchronisation
  finishing, a volume coming or going) bumps a generation; the pass waits
  750 ms after the last poke, so a run of culling plans once, then reads
  every offline-capable volume's candidates from the catalog in one query,
  moves thumbnails, marks stale previews, evicts and makes missing pinned
  previews: the open folder's first, one at a time, two render workers
  for a developed one. It yields to any foreground scan (`ScanGate`),
  checks the generation between photos (a new choice stops the old one),
  skips a volume after five failures in a row and stops with a message
  below 10 GB free on the store's disk. Grid scrolling never asks for a
  preview.
- **Viewed previews.** `shown(path)` (Develop, the Loupe, Compare,
  Survey) records when a preview was last shown and, under a policy that
  keeps viewed ones, stores the stand-in just decoded for the screen
  (`capture`, the last eight, five minutes at most), so it costs one JPEG
  encode and no extra read; an edited photo's developed preview is
  rendered in the background instead.
- **Eviction.** Unpinned previews (viewed, or no longer qualifying) share
  the budget, least recently shown first; previews of an offline volume
  are never evicted, pinned or not. `free_space_now` (Free Space Now)
  evicts down to the budget at once, offline volumes included. Discarding
  a scope removes its previews; pinned ones come back while online.
- **Index-time previews.** Under *All* or a pinned folder a new photo's
  preview is made while it is indexed, from the embedded preview the
  thumbnail was made from: one more encode, no extra read.
- **Stand-ins from the store.** `preview_service::standin::StandinStore`
  lets the stand-in loaders (Develop's and the Loupe's, Survey's) read a
  photo's stored preview before its file, and hand back what they decoded
  from files. The desktop's `StandinSlot` (one per UI thread) holds the
  Library's pass. A stored preview is used when it shows the current
  settings, when it is the camera's preview of an unchanged file (what the
  file would give), or whatever it shows while the original cannot be
  read.
- **Commands and inspection.** `library.previews.policy` (`volume`,
  `policy`, `picked`, `rating`, `months`, `collection`),
  `library.previews.budget` (`gb`), `library.previews.offline` (`folder`,
  `volume` or `collection`; `mark` pin, exclude or inherit),
  `library.previews.discard`, `library.previews.free` and
  `library.previews.thumbnails` (`keep` durable or cache). `ui.inspect`'s
  `library.offline_previews` has the pass's `activity`, `message`,
  `settled`, `budget`, `unpinned_bytes`, `free_bytes`,
  `average_preview_bytes` and counts, and per volume its `policy`,
  `rules`, `online`, `photos`, `offline_previews`, `bytes`, `pinned`,
  `queued`, `stale`, `thumbnail_only`, `no_preview`, durable thumbnails
  and `choices`: for each policy the photos it pins, the previews missing
  (developed ones apart), the disk it takes and adds and what it reads
  from the volume (embedded previews at 1.5 MB, RAWs at their size).
- **Cost.** On an APFS disk image standing in for a share (30 RAFs from
  three Fujifilm bodies, a laptop under a load average of 30 to 48):
  durable thumbnails 53 kB each; offline previews 549 kB each from the
  embedded preview and 594 kB developed (the 800 kB estimate is replaced
  by the measured mean as soon as previews exist); 150 to 580 ms each
  for an embedded preview at utility priority (62 ms to read and decode
  plus 175 ms to resize and encode in the foreground) and 2.75 s for a
  developed one. So *All* for 100,000 photos takes about 55 GB and, on
  this machine, several hours of background time bound by the CPU, not
  the network. Switching back to *Selected* plans in under a second and
  deletes nothing. `cargo run --release -p library-index --example
  offline_previews -- /Volumes/<share>/<folder> [--edited N]` measures a
  real share (its catalog and store go to a temporary folder).
- **Viewing offline.** `develop_blocker` no longer refuses an offline
  photo (`export_blocker` still does): the sequence marks it `offline`,
  and `Surroundings.offline` opens it read-only. `EditController::
  open_catalogued` reads its settings by photo id, the develop pool parks
  the photo shown before (`DevelopPool::hide_current`) and nothing is
  decoded, prefetched or rendered; `render_report` counts it settled. It
  shows the stored preview, else the referenced Lightroom catalog's
  preview from `Previews.lrdata` (`library/reference.rs`, drawn over the
  viewport), else the durable thumbnail (`StandinOrigin::Thumbnail`,
  `OfflinePreviews::offline_thumbnail`), else *No preview*. Zoom stays at
  Fit.
- **What shows.** `library/offline_view.rs` reads `Library::preview_flags`
  (every stored preview and whether it is stale) when the pass's
  counters move, and derives `OfflineShows` per photo: `Preview { stale }`,
  `Lightroom`, `Thumbnail`, `Nothing`. It drives the Loupe's and
  Compare's chips and Develop's notice (`OfflineViewState`), Survey's
  note, the grid's badge (◌ only a thumbnail, ↻ a stale preview or
  settings changed while away, both drawn as paths) and the
  availability filter's `available_offline` (a stored preview, or a
  local, present original) and `thumbnail_only` (an offline-capable
  volume, no stored preview). When the open photo's volume comes or goes,
  it is opened again (`reopen`).
- **Offline Previews….** `ui/offline.slint`, a sheet over the window
  (`library.previews.show`, Library menu). Each row's policy comes from
  the catalog at once, its usage and costs from the pass's last summary;
  segments, rule chips and buttons run the `library.previews.*`
  commands, so the sheet has no state of its own beyond the disclosure.
  It fits the 13" window (1440×891).
- **Marks.** FOLDERS' place menu has Available Offline and Not Offline on
  network and external volumes' rows, COLLECTIONS' menu Available Offline
  on collections and sets; the row action toggles (the current mark again
  clears it). Marked rows show a badge at `Metrics.sidebar-glyph-size`.
- **Export.** `export::jobs` returns what it leaves out (`LeftOut`):
  offline photos counted per volume, for the dialog's note or *Nothing to
  export*, and the summary's *N skipped (original offline)*.
- **Inspection and the demo.** `ui.inspect`'s `library.offline_view` has
  the chip, notice, `connectable`, the grid's `badges`, the `marks` and
  marked `collections`, and the sheet as shown; `library.current` has
  `offline_shows` and `stored_preview`; `export.note` the dialog's note.
  `cargo xtask control-demo --only offline` drives the sheet, the folder
  and collection menus, the filter, the Loupe, Develop and Export with
  the disk image detached, and screenshots each.

### Missing photos and relinking (#227, step 4)

[The design's relinking](design/folders-and-volumes.md#relinking) in three
layers. Relinking repoints a photo row (folder, name, identity,
fingerprint) and keeps its id, so culling, develop settings, metadata,
keywords, collection memberships and the thumbnail cache follow without
being touched. Nothing on disk is changed.

- **Schema: library v11.** An index on `photos(file_name, byte_size)` and
  `move_candidates (missing_photo_id, found_photo_id, detected_unix_ms,
  dismissed_unix_ms)`, both cascading on photo deletion.
- **Detection, in the scan's transaction.** When a scan applies indexed
  photos, `detect_found` looks for missing photos with the same name and
  size (the index), the same fingerprint, and the same capture time when
  both are known, and records a candidate if the found photo is online
  and has no work of its own (culling, settings, metadata edits,
  keywords, collections). `detect_missing` does the same from the other
  side when a scan marks photos missing. Either order of scans finds the
  pair: the NAS first, then the local folder, or the reverse. Nothing is
  relinked: decision 3 asks every time.
- **Proposals.** `Library::move_proposals` groups the live, undismissed
  candidates by folder pair after stripping the trailing folders both
  paths share (`Pictures/2024/Rome` → `2024/Rome` is the pair `Pictures`
  → `` on the two volumes), and names each group by the common folder of
  its photos. The desktop lifts a group to the parents while they are
  named alike and wholly missing, so a moved year is one question, not
  one per trip. `dismiss_moves` stamps `dismissed_unix_ms`.
- **Several twins.** A photo can have more than one candidate, e.g. a
  stray copy in another catalogued folder, made while the original was
  still there. Each missing photo takes the twin whose folder holds the
  most of its old folder's missing photos, then the one keeping the most
  trailing folder names, then the newer row, then path order. So one
  stray copy does not split or misdirect a folder's move. The other
  twins' folders are the proposal's `alternatives` (folder and photo
  count). The banner mentions them and Review…'s To list offers them;
  choosing one re-plans to that folder. Twins that existed while the
  original was present are ranked, not excluded: a rescan of the local
  folder between the NAS scan and the Trash would otherwise hide the
  real destination.
- **The plan (`library_index::plan_relink`).** A dry run over the
  subjects (the missing folder's or the selected photos' rows) and a
  listing of the destination:
  - the same relative path, else a unique name below it;
  - then size, fingerprint (read only when the destination's row has
    none) and capture time compared;
  - giving found, found by name, differs (with why), not found, and the
    destination rows that would merge or conflict.
  A destination row with no work merges away. One with work is a
  conflict, left alone by default; the sheet's checkbox keeps the older
  photo's work instead. The plan runs on a `relink-plan` thread with its
  own `Library` connection, reports progress every 200 ms, and is
  cancelled by a newer one.
- **Applying.** `Library::relink` runs in one transaction on a
  `relink-apply` thread:
  - it deletes merge rows;
  - repoints the targets;
  - removes catalogued roots that were missing and are now empty;
  - catalogues the destination's common folder unless it is inside a
    catalogued one.
  It returns a `RelinkRecord` with every old value. `undo_relink`
  restores them, merged rows included, and `LibraryStep::Relink` holds
  the record (in an `Rc<RefCell>`, as redo produces a new one). Undo and
  redo run on the UI thread.
- **Remove from Catalog….** `removal_summary` counts what is lost;
  `remove_photos` deletes the photos and the catalogued roots at or below
  a removed folder or volume, and returns everything it deleted.
  `restore_removed` puts it back. The snapshot lives in the
  `LibraryStep::Remove` undo step for the session. The app removes with
  `remove_photos_keeping_files_out` (#316): each removed photo outside a
  removed root gets a file-level `import_excluded` row (`subtree = 0`,
  `excluded = 1`, `origin = 'removal'`, library v15), so the next sync
  does not catalogue the file again; the rows it replaced are in
  `RemovedPhotos` and undo puts them back. Adding or opening the folder
  again (`include_left_out`) lifts only `origin = 'import'` rows, and
  removing a catalogued folder keeps a removal's rows, so the files come
  back only through undo or when Import checks them (an Import listing
  them unchecked keeps the row's origin).
  `restore_removed` returns `Restored`, with the file names of photos
  that could not come back because another photo is catalogued at their
  place; undo's status line names them.
- **Delete Rejected Photos… and Move to Trash (#316).** The one place the
  app changes originals, and only by moving them to the Trash:
  - `library_index::Trash` is the seam: `SystemTrash` (macOS
    `NSFileManager trashItemAtURL:resultingItemURL:error:`; Cocoa errors
    3328 and 642 mean the volume has no Trash) in the app; `FolderTrash`, a
    folder, in ui_check and the control demo (`PHOTO_WORKFLOW_TRASH_DIR`,
    honoured only with `--control`); `NoTrash` by default under
    `cfg(test)`. Nothing ever deletes a file.
  - `photo_files` gives a photo's companions: its XMP sidecars and, for a
    RAW, a same-stem JPEG, unless another catalogued photo keeps that stem.
    `trash_photos` checks each original is still a regular file of the
    catalogued size and moves the originals first, then the companions
    (worked out again once the originals have moved, so a shared one
    stays with a photo that stays).
  - Only the photos whose originals moved leave the catalog, through
    `remove_photos`; offline, missing or Trash-less photos stay and the
    dialog then offers Remove from Catalog for them. If the catalog step
    fails, the files are put back.
  - `LibraryStep::Trash` holds the trashed URLs (with each file's size,
    mtime, device and inode) and the removal snapshot. Undo moves each
    original back (if the same file is still in the Trash and its name is
    free; the same file already back, after Finder's Put Back or an undo
    whose catalog half failed, counts as back) and restores just those
    photos with `RemovedPhotos::only`; what could not come back is in the
    status line. Redo moves them to the Trash again. Move to Trash
    removes with `remove_photos` (no exclusion: the files are gone).
  - From `BACKGROUND_FROM` (24) files, the moves and an undo's moves back
    run on a `library-trash` thread; `drain_trash` shows "k of N files"
    in the status line and, when they are done, applies the catalog
    change and records the step on the UI thread. A Move to Trash or its
    redo there is recorded (or redone) only then, so a step recorded while
    the files move (`record` truncates at the cursor) comes before it, as
    its catalog change does: undo brings the photos back first, then takes
    that step back (`now_done` records the redo anew when that step
    dropped it). An undo there moves the cursor when it starts, so a step
    recorded meanwhile drops it like any redo branch; if its catalog half
    fails, `now_done` makes the step done again. A redo whose undo brought
    nothing back (the Trash was emptied), or that moved nothing, still
    passes the cursor, with a note. `SystemTrash` wraps each call in an autorelease pool.
    Undo, redo and removals refuse while files move, and `is_idle` waits
    for them. The photos moving are not developable (`trash_blocker`, the
    sequence), and `browse::Shown` moves the Loupe off them when the job
    starts (also after an undo or redo that removed its photo).
  - Delete Rejected acts on every rejected photo of the source, before the
    filter, as Lightroom does; the dialog says how many the filter hides.
  - `library.photos.remove` (`mode`, `rejected`, `ids`, `answer`) runs it;
    `ui.inspect`'s `library.remove_photos` reports the dialog.
- **UI.** `ui/relink.slint`:
  - `RelinkSheet` (Esc cancels, Return confirms) shows From, To, the
    plan's rows, the conflict choice and the note.
  - `MoveBanner` sits above the grid.
  - `LocateLine` is in the Info panel for a missing photo.

  `Source::Missing` is CATALOG's Missing Photos (shown while any photo is
  missing). Folder rows with missing photos get Find Missing Folder…, and
  every place row gets Remove from Catalog…. The status line adds *N
  moves to review*.
- **Commands and inspection.**
  - `library.relink.folder` (`folder`, `to`, `apply`) and
    `library.relink.photos` (`to`, `apply`). Without `to`, they ask with
    a folder picker.
  - `library.relink.review` (`index`, optional `destination`, an index
    into the To list) and `library.relink.dismiss` (`index`).
  - `library.relink.confirm`, `library.relink.cancel` and
    `library.relink.conflicts` (`keep`).
  - `library.folder.remove` (`folder`, `volume`, `missing` or the
    selection; `confirm`).

  `apply: true` confirms once the plan is ready, for scripts.
  `ui.inspect`'s `library` gains:
  - `missing`;
  - `move_candidates` (`from`, `to`, `from_path`, `to_path`, `photos`,
    `alternatives`);
  - `relink` (`open`, `phase`, the plan's counts, `destinations`,
    `chosen`, `differs`,
    `keep_older`, `merges`, `confirm`, `plan_ms`, `elapsed_ms`, `error`);
  - `last_relink` (`relinked`, `merged`, `skipped`, `catalogued`, `ms`);
  - `removal` while the Remove dialog is open.

  The control demo's relink step mounts a disk image under /Volumes as the
  share. Its photos are content-unique copies, so files catalogued by
  earlier steps are not twins, plus one deliberate stray copy that must be
  offered and not proposed.
- **Cost.** Measured on an M-series laptop under heavy load (release),
  10,000 missing photos:

  | Operation | Time |
  | --- | --- |
  | Plan, fingerprints read from 10,000 files | 1,272 ms |
  | Plan, destination already catalogued | 24 ms |
  | Catalog: proposals | ~50 ms |
  | Catalog: subjects and destination rows | ~50 ms |
  | `relink` | 1.3–1.5 s |
  | `undo_relink` | ~1.0 s |

  The plan and the apply run off the UI thread. Rerun with `cargo test
  --release -p library-index --test relink_plan -- --ignored
  --nocapture` and `-p catalog-sqlite --test relink`.

### Lightroom roots and offline import (#227, step 5)

[The design's Lightroom import](design/folders-and-volumes.md#lightroom-import-of-folders-and-volumes)
with volumes. No schema change: library v11 already has what it needs.

- **Roots as catalogued folders.** Every Lightroom root with importable
  images becomes a `library_roots` row (`catalog_sqlite::place_roots`, in
  the import's transaction) unless one is already there. The volume comes
  from the path: a catalog volume whose mount path contains it, else the
  `/Volumes/<name>` it names, created as a volume of kind `unknown`. These
  rows are recorded with `last_opened_unix_ms = 0`, and `recent_roots`
  leaves them out: they were imported, not opened. `ImportOutcome.roots_added`
  counts them, and a re-import adds only what is missing, so a catalog
  imported before this step gains its roots.
- **No volume identifier in Lightroom.** Thomas's catalog (a clone, read
  by SQLite introspection) has none. `AgLibraryRootFolder` has
  `id_local`, `id_global`, `absolutePath`, `name` and
  `relativePathFromCatalog`. The `AgLibrary_volumeInfo` entry of
  `Adobe_variablesTable` (a Lua table) records a name, sizes and an
  `offline` flag per mount path, with no UUID or share URL. So nothing
  is seeded. The volume monitor binds an identity-less volume on its
  first mount at its own mount path, without asking, when there is no
  content to probe.
- **Not connected vs missing (`lightroom_import::roots`).** A root whose
  folder is not on disk is *not connected* when its volume is not
  mounted. The mount table decides; an unreadable mount table counts as
  connected, so the photos read as missing. Then `match_root` gives its
  images `Found::Offline`, and the dry run's `RootReport` carries
  `offline_volume` and `offline`. On a mounted volume, a root that is not
  on disk is missing, as before, and its photos are skipped.
  `Report.matched_offline` is the new count; `summary_json` stays at
  schema 2 and adds `matched_offline` and `offline_roots`.
- **Offline rows.** The import creates them as pending rows under the
  root's volume and folder, with no file identity (they read as offline
  because their volume is), the imported culling, metadata, keywords and
  collections, and the Lightroom link.
  The first scan after the volume mounts finds each path and indexes the
  row in place, so it keeps its id and everything imported. (The
  adoption test does it with a fake mount table, and the control demo
  with a disk image mounted at `/Volumes/<name>`.)
- **Choose… → a volume.** `Plan::remap_to_volume(root, volume)` pins a
  root to a volume that is not connected. Its photos go under the same
  path below `/Volumes/<name>`, or else under the root's name at the top
  of the volume. They are matched as offline. Only volumes that are not
  connected are offered (`roots::offline_volumes`). In the dialog,
  Choose… becomes a dropdown (*Folder…* or *This root is on …*) once
  there is one; `lightroom.remap` takes `volume`.
- **Thumbnails from Lightroom's previews
  (`lightroom_import::thumbnails`).** `Library::lightroom_thumbnail_work()`
  lists the offline photos linked to a Lightroom image that have no
  thumbnail. `Extractor` reads each catalog's `PreviewIndex` once and
  extracts each preview at 512 px. It writes a JPEG
  under `ThumbnailStore::lightroom_key`, with origin `lightroom` and the
  preview's stem as the fingerprint. The JPEG goes in the durable store
  when the volume keeps thumbnails durably. Two workers do this, and
  `set_lightroom_thumbnails` records each batch of 48. Then, one photo at
  a time, it takes the reference previews (`ensure_reference`, into the
  cache) of the photos the volume's preview policy pins. The background
  task (`LightroomThumbnails`) runs on its own thread with its own
  connection. The Library starts it at launch and wakes it after an
  import or when a volume goes offline. It hands it the visible offline
  tiles first (`prioritize`) and upserts the rows it reports. When the
  volume mounts, the indexer treats a `lightroom` thumbnail as no
  thumbnail: it writes its own from the embedded preview and makes the
  offline preview as for a new photo.
- **UI and control.** The dry run's root status reads *Photos: not
  connected; N photos will be imported as offline*, in the muted colour,
  not red. The counts gain *Imported as offline*, and a note explains the
  thumbnails. After an import, the status line says *N added (M offline),
  K new folders in FOLDERS*. `ui.inspect`'s `lightroom` gains each root's
  `offline`, `root_choices` and `thumbnails` (the task's progress: busy,
  queued, made, without_preview, failed, references, elapsed_ms,
  last_error). `cargo xtask control-demo --only lightroom-offline` runs
  the step in a launch of its own, with its own catalog and volume name.
- **Cost.** Measured on a clone of Thomas's 1.3 GB catalog, with
  `/Volumes/Photos` not mounted, release build, on a heavily loaded M
  laptop, with a local measurement example (kept out of the repository
  like the other benches) that runs `Plan`, `import` and
  `thumbnails::run` on the clone.

  | Step | Result |
  | --- | --- |
  | Dry run | read 7.6–7.8 s, match 1.9–4.2 s |
  | Importable (RAF) | 24,995: 91 on disk, 24,904 offline, 0 missing |
  | Roots | 12 with RAFs: `/Users/someone/Pictures/2026/` (91 found) and `/Volumes/Photos/2016/` … `2026/` (5,075, 3,522, 3,848, 2,184, 422, 1,464, 1,369, 1,636, 2,397, 1,452, 1,535 offline) |
  | Import | 4.7–5.1 s; 24,995 photos, 12 roots, volume *Photos* (unknown, offline) |
  | Thumbnails | 24,903 in 136.8 s with 2 workers: 182 per second, 47.5 KB each (1.1 GB durable); 1 without a preview |
  | References pinned (picked) | 6,711; 237–247 ms and 741 KB each, so about 27 min and 5.0 GB on one thread |
  | Import again | 11.2–12.0 s; 0 created, 0 roots added, 0 changed |

### Importing photos (#305)

File ▸ Import Photos… (Shift-Cmd-I) replaces File ▸ Open Folder…, Open
Recent and Add Folder to Catalog… (Cmd-O and Shift-Cmd-O are free again).
The empty state's **Import…** and FOLDERS' **+** open it too.
`library.open_folder` (the command-line path) and `library.folder.add`
stay as commands without a menu; `library.open_recent` is gone, and so
are the empty state's recent folders (`LibraryState.open-recent` is now
`open-path`).

- **Catalog (library v12).** `imports` logs each import (`mode` add or
  copy, `source_path`, `destination_path`, start and finish times) and
  `import_photos` the photos it catalogued, as they are registered. Only
  the last `IMPORTS_KEPT` (5) imports keep their photos.
  `Library::last_import` is CATALOG ▸ Previous Import (kind `import`,
  `Source::Import`), which therefore survives a relaunch;
  `recent_import_sources` is FROM's RECENT; `catalogued_paths` is the
  Add duplicate rule (a path already in the catalog).
- **Exclusions (library v13).** Add catalogues the source folder, so a
  later scan (showing the folder), sync (Synchronize Folder, the volume
  coming back) would otherwise catalogue what the import left out.
  `import_excluded` keeps, by volume and relative path, each listed photo
  left unchecked (a file row) and, without Include Subfolders, each of
  the folder's subfolders (a subtree row; one with `excluded` 0 lets a
  folder inside an excluded one in again). A file's own row decides for
  it, else the nearest subtree row above it. The listing thread finds
  the unlisted subfolders (`subfolders_of`) and passes them in the
  `ImportChoice`; `IndexService::import` records it
  (`Library::record_import_choice`) once the folder is filed and known
  reachable (an import that stops there records nothing): checked photos
  lose their rows, unchecked ones gain one; with subfolders every row
  inside the folder is replaced by this choice and the folder gets an
  included subtree row, and without, the folder gets one if a folder
  above excluded it. An unlisted subfolder is not excluded if photos
  inside it are catalogued or it is at, inside or above another
  catalogued folder. `Library::register` skips an excluded file the
  catalog does not have (a catalogued one is always kept, so nothing goes
  missing) and the scan counts it (`ScanProgress::left_out`, shown once
  as *N photos left out by an earlier import*); the import's own feed
  uses `register_chosen`, which does not. Showing a folder from FOLDERS,
  Synchronize Folder and a volume's return respect the exclusions; a
  folder named explicitly (`IndexService::scan_explicitly` for
  `library.open_folder` and the command-line folder, `add_folder` for
  `library.folder.add`) lifts them at and under it
  (`Library::include_left_out`). Remove from Catalog of a folder or
  volume deletes the rows under its catalogued folders, undoably. Since
  library v15 (#316) each row has an `origin`: `import` for these, and
  `removal` for the row Remove from Catalog leaves on a removed photo's
  file. `include_left_out` and a folder's removal leave the `removal` rows
  alone; with Include Subfolders, an import replaces only `import` rows
  and a checked photo loses its row whatever its origin.
  `import_excluded` is the sheet's *Left out before*: such a photo starts
  unchecked.
- **Listing.** `library_index::list_candidates` walks the source (with or
  without subfolders) on its own thread, in batches, with the same RAW
  test as a scan; videos (`VIDEO_EXTENSIONS`), other files and unreadable
  folders are counted, not listed (XMP sidecars apart, as `sidecars`).
  Each batch is checked against the catalog on the listing thread's own
  connection: `catalogued_paths` for Add, `import_twins` (photos with the
  same file name and size, with their capture time and fingerprint) for
  Copy. Three preview workers
  read each candidate's capture time and a 160 px embedded-preview
  thumbnail (`candidate_preview`), visible cells first (a priority queue
  the grid's viewport reorders). At most 1,200 thumbnails are kept: the
  furthest from the view are dropped and read again when they come back.
  A new source, or Include Subfolders, cancels the listing by generation.
- **The grid.** Rust lays the candidates out (sorted by capture time,
  else modification time, unknown dates last; a heading per day) and
  publishes only the cells and headings near the view as
  `ImportState.tiles` and `headings`, so a card of thousands stays cheap.
- **Places.** FROM's volumes come from `DesktopMounts` (user volumes only:
  not the startup disk) on a thread; a volume is a card when
  DiskArbitration says its medium is removable (a card reader's medium,
  a camera) or its device protocol is Secure Digital (a built-in SD
  slot); anything else, an ejectable USB or Thunderbolt disk or a disk
  image, is a disk, and only a card is chosen by itself. Deciding reads
  nothing from the volume (#308): no `DCIM` is looked for, so opening
  Import never touches an unrelated drive. A camera that presents itself
  as a fixed disk is offered as a disk; choosing it still lists its
  `DCIM`. Each is asked with a 2 s deadline (a volume whose description
  does not arrive in time is offered as a disk). The
  window looks at the mount table every 2 s (a `Timer` in app-window,
  `ImportState.poll-volumes`): with the sheet open it asks again when the
  table changes; otherwise a volume mounted since that is a card is
  offered in the import bar (`card_offer`, `library.import.offer`). A
  card becomes the source if none was chosen yet. The mode follows the
  kind of the place holding the source (Copy for a card, Add otherwise,
  then the last one used per kind) until the user picks one.
- **Adding.** `IndexService::import` catalogues the checked paths, fed in
  batches of 100, at foreground priority: the source becomes a catalogued
  folder (or nests under one) and each photo is logged with the import
  as it is registered, then indexed. The import's scan is recorded as
  cancelled, so it marks nothing missing and claims no coverage. Events:
  `IndexEvent::Import {import, folder, Started | Updated | Finished}`;
  the Library upserts Previous Import's rows as they arrive and shows a
  bar with the progress. Cancel stops the feed: what was fed is still
  catalogued.
- **Copying.** `library_index::copy_verified` copies one photo on the
  `import-copy` thread (`library/import/copy.rs`), following
  [failure-safe transfers](library-and-catalog.md#failure-safe-transfers):
  it writes a hidden `.pwl-import-<pid>-<n>.part` beside the target
  (`create_new`, then `F_NOCACHE` on that descriptor before the first
  write), hashing SHA-256 as it reads, sets the source's modification
  time, `sync_all`s (`F_FULLFSYNC` on macOS), reads the file back through
  a new `F_NOCACHE` descriptor and compares the hash, then gives it its
  name with `renamex_np(RENAME_EXCL)`. What the read-back guarantees:
  the bytes the file system returns for the file, after a full flush and
  without the unified buffer cache holding the copy's pages, are the
  source's. `F_NOCACHE` is advisory and a drive's own cache is out of
  reach, so it is not a proof of what is on the medium; it catches what
  goes wrong between the app and the file system (a short or failed
  write, an unplugged drive, a full disk). Volumes without an exclusive
  rename (ExFAT, FAT, some SMB) get a hard link where they have them
  (which never replaces), else `place_by_reservation`: `create_new` on
  the name as a reservation, then the `rename` over it only if the name
  still holds that empty file (same `dev`/`ino`, length 0). A file seen
  there instead at that check is not touched and the copy moves on (after
  three such names the photo fails); the check and the `rename` are not
  atomic, so a rival that swaps the name in between them could still be
  replaced, which is as close as these file systems allow. If the name
  cannot be looked at, the photo fails. A marker
  `.pwl-import-<pid>-<n>.reserve` holding the name, `dev` and `ino` is
  written before the reservation and removed once the copy has the name
  (or no reservation is left); an error that leaves the reservation's
  state unknown keeps the marker. `remove_leftovers` then removes the
  reservation a crash or error left if it is still a regular empty file
  with that `ino` (not `dev`, which changes when a drive is connected
  again), and the marker; a file system that renumbers its files at each
  mount leaves the empty file be. A name taken
  by a different file, or a sidecar's name taken, moves on to `NAME-1`,
  `NAME-2`…; a byte-identical file already there (same size, same hash)
  is kept (`Placement::Existing`) and catalogued under the name its
  folder lists (on a case-insensitive volume `img_0001.cr3` finds
  `IMG_0001.CR3`: `on_disk_name` matches by `dev`/`ino`), its sidecars
  named after it. Sidecars (`NAME.xmp`, `NAME.EXT.xmp`) are copied the
  same way under the photo's final name, never numbered. Any failure or
  cancel (checked before each chunk written or read back) removes the
  temporary file; `remove_leftovers` removes ones (and reservation
  markers) an interrupted import left, once per folder: ours, or a dead
  process's that is untouched
  (modification and status change) for `LEFTOVER_AGE`, an hour, since on
  a shared destination the pid may be another computer's. Before the run
  reports done (and before Eject), the thread flushes each folder it
  wrote in, and those above it up to the destination's own, with
  `sync_folder`; a failure is reported and keeps the card. Sources are
  opened read-only and never changed.
- **Copy's names.** `ImportNaming` turns Organise (a template of the
  export's tokens, `BY_DATE` = `{YYYY}/{YYYY}-{MM}-{DD}` at first; one
  folder; or `KeepFolders`) and Rename (`{original}` or a template) into
  a relative path through `NamingProfile::relative_path_keeping_extension`
  (the export's template engine; the source's extension, sanitised, is
  kept). Capture time and camera come from the sheet's preview read, or
  are read by the copy thread when the names need them. The choices and
  the mode per kind of source live in `CATALOG_PATH.import-settings`
  (`key=value` lines); Eject after import is not remembered.
- **Running a copy.** `start_copy` checks the names, that the destination
  is not inside the source, and on a thread with a 5 s deadline makes the
  destination and reads its free space (`free_space_for` against the
  checked photos' bytes), then begins a `copy`
  import of the source with the destination and starts
  `IndexService::import` on the destination, which the copy thread feeds
  each verified copy. The destination therefore becomes the catalogued
  folder. Cancel sets the copy's flag only (the feed must deliver what is
  verified); the thread sends `Finished` before it drops the feed, and
  the import's `Finished` drains the copy's messages before it builds the
  outcome. The bar shows *Importing 37 of 214 from EOS_DIGITAL…* with
  progress by bytes, then `CopyRun::label` (*Copied 212 photos from
  EOS_DIGITAL to ~/Pictures, 2 failed: …*). If Eject after import was on
  and every photo and sidecar verified and every folder flushed
  (`CopyRun::unverified` is `None`), `volumes::eject` (`NSWorkspace
  unmountAndEjectDeviceAtURL:error:`) runs on a thread.
- **Copy's duplicate rule.** A candidate with twins is read first, with
  its head-and-tail fingerprint (`library_index::fingerprint`);
  `suspected_duplicate` then compares capture times and fingerprints
  where both are known. Until it is read it shows *Checking…* and is
  unchecked; a suspected duplicate shows *Already imported*, starts
  unchecked (Check All leaves it so) and can still be checked. A photo's
  own catalogue entry is not its twin.
- **Commands and inspection.** `library.import.open` (`path`), `.source`
  (`index` or `path`), `.choose`, `.subfolders` (`on`), `.check`
  (`index` and `checked`, or `all`), `.mode` (`add` or `copy`),
  `.destination` (`path`, or the picker), `.organise` (`preset` date,
  folder or keep, `text`), `.rename` (`preset` original or template,
  `text`), `.eject` (`on`), `.start`, `.cancel`, `.stop`, `.dismiss` and
  `.offer` (`action` import or dismiss).
  `ui.inspect`'s `library.import` has `sheet` (source, resolved path,
  subfolders, mode, listing and `listed_ms`, `sources`, counts (with
  `left_out_before`), `skipped`, `summary`, `days` and every candidate
  with `index`, `name`, `path`, `bytes`, `checked`, `catalogued`,
  `left_out_before`, `twins`, `duplicate`, `note`, `read`, `thumbnail`,
  `time`; and Copy's `copy` block: destination, organise, rename,
  `example`, `problem`; `card`, `eject`, `duplicates`), `running` and
  `last` (with `copy`: processed, copied, existing, failed, sidecars,
  bytes, cancelled, eject), `status`, `previous_import` and
  `card_offer`. The control demo's `import` step
  (`cargo xtask control-demo --only import`) lists a card-like folder,
  imports eight of its nine photos (the folder's three smallest, plus
  renamed copies with their capture time moved on, so one day holds five)
  and lists it again; then it attaches a 192 MB ExFAT disk image named
  EOS_DIGITAL (`DCIM/100CANON`, the same nine photos made content-unique,
  a sidecar and a clip) at a mount point under the demo folder, takes the bar's offer, copies by date into a temporary
  destination with Eject after import, checks each copy byte for byte,
  attaches the image again read-only to check the card is unchanged, and
  removes the destination from the catalog.

### Crop and rotate (#61)

`adjustments.geometry` (`image_domain::Geometry`) frames the developed photo
without touching a pixel of the develop: an optional crop
(`image_domain::CropRect`), a straighten angle within ±45° (positive turns
the image clockwise on screen), clockwise quarter turns and a horizontal
flip. `develop_pyramid::Framing` resolves it against one photo and is the
single source of the coordinate maps every consumer uses. All spaces are
continuous, with the origin at the top-left corner of the top-left pixel:

- **stored**: the developed frame as decoded (raw-loader's output frame
  after its RAF crop framing), `W_s × H_s`. Tiles, levels and the in-camera
  aspect crop live here.
- **oriented**: the stored frame under the EXIF orientation, *then* the
  user's quarter turns, *then* the flip
  (`Orientation::with_user_transform`), `W × H`. The crop is normalised to
  this frame: `x`, `width` are fractions of `W` and `y`, `height` of `H`,
  and its pixel edges are `round(x·W)` and `round((x + w)·W)` (likewise
  vertically), at least one pixel. Because it is normalised *after* the
  EXIF orientation and user turns, a turn rotates the stored crop with the
  frame (`Geometry::rotate_clockwise`), and the crop survives a change of
  developed resolution.
- **output**: the cropped, straightened image, `w_c × h_c` (the crop's pixel
  size). Output point `q` shows oriented point `c + Rᵀ(q − q_c)`, where `c`
  is the crop centre, `q_c` the output centre and `R` the clockwise rotation
  by the angle. The crop is kept inside the rotated image; a crop that is
  not (only possible from hand-written settings) is shrunk about its centre.
- **tool**: the crop tool's `D × D` square, `D = ⌈√(W² + H²)⌉`, with the
  oriented frame rotated about the square's centre, so straightening never
  moves the view.

*Default crop.* `crop: None` means "the default": a RAF shot at an in-camera
aspect (`raw_loader::MosaicSource::in_camera_aspect_crop`, for example 1:1
on a GFX) opens cropped to it, anything else uses the full frame. The crop
tool's Reset stores an explicit full frame (`Some(CropRect::FULL)`, level),
so the user can undo the in-camera crop, and Reset All returns to `None`.
The default is resolved at render time and not written into the settings,
so it follows a future fix to the in-camera crop decoding.

*Develop view.* `DevelopView` composes the output frame (Fit fits the crop)
through `Framing::output_to_stored`, an affine the compositor folds into
its one global screen-to-source map, so straightening rotates tiles on the
GPU without re-developing anything. The planner takes that affine and
plans only tiles whose stored footprint meets the visible part of the crop,
and the compositor clips to the crop's screen rectangle. Zoom, click-to-zoom
and pan work in output pixels; compare's `ViewState::follow` is unchanged.
In the crop tool (R) the view switches to the tool space
(`FrameMode::CropTool`) with every tile of the frame, and the desktop draws the overlay
(dimmed outside, a composition overlay, handles) from `develop_pyramid::CropTool`,
which owns hit testing, handle and move drags, aspect presets and the
landscape/portrait swap, straighten by dragging outside the crop and the
auto-constraint that keeps the crop inside the rotated frame.
*Crop & Straighten panel (#177).* While the tool is open the side panel is
the tool's, as in other raw developers, and nothing sits under the photo
(the viewport keeps Develop's size). `DevelopPanel` (`ui/adjustments.slint`)
hides, rather than drops, its Develop content, so it comes back scrolled and
collapsed as it was, and shows `CropSection` (`ui/crop.slint`) above the
Transform rows (Vertical, Horizontal and the guided status) and the Lens
row (the profile checkbox in its heading, Distortion), with `CropFooter`'s
Cancel (Esc) and Done (Enter) pinned below the scrolling content. The Crop
section, top to bottom: Reset Crop and Reset Geometry in its heading; the
Aspect list (`ui/dropdown.slint`, a themed `PopupWindow` list: the
built-in presets, As Shot (the in-camera crop's ratio, else the frame's),
the saved ratios each with a remove button, and Custom…, which opens the
typed ratio field and Save), the orientation button (X) and the lock; the
Angle slider with Ruler (L) and Guided (G); the quarter turns and flip;
and the Overlay list (thirds, grid, golden ratio, diagonals or none; O
cycles; kept for the app session, not per photo). The lock is the preset:
unlocking makes it Free, and locking (`CropTool::lock`) keeps the crop and
holds its ratio as the built-in or saved preset it matches, else as a
typed ratio to hundredths. Every control runs a registered command
(`crop.preset`, `crop.swap`, `crop.lock {locked?}`, `crop.overlay
{overlay?}`, `crop.straighten`, `crop.ruler`, `crop.guided`, `crop.rotate`,
`crop.flip`, `crop.reset`, `develop.reset_geometry`, `crop.cancel`,
`crop.done`), so a script and a click take one path; the list's choices
are widgets of their own while it is open (`ui.widgets` visits open
popups, offset to window coordinates). Tab and Shift+Tab hide the panels
in the tool as in Develop; the tool's keys keep working without the
panel. `ui.inspect`'s `crop` adds `portrait`, `locked`, `overlay` and
`custom_open`.
*Crop view fit, zoom and pan (#142).* The tool space is the `D × D` square,
but the view does not fit it: `ViewState` takes fit `bounds` (and a screen
margin, 16 logical px for the handles) that Fit frames and pan clamps to.
`CropTool::view_bounds` is the bounding box of the frame outline as turned
and warped (32 samples per edge when warped) together with the crop, and the
desktop's crop session unions it over the session (reset by a quarter turn
or Reset), so the view fits the largest angle reached and does not breathe.
It refits only when no drag or straighten is in progress (`is_dragging`,
`is_straightening`: the slider between changed and released, guides
moving), so the view holds still under the pointer and fits on release,
eased over 160 ms (`BoundsEase`, a smoothstep between bounds, stepped by
compose at draft quality). Zoom and pan are Develop's (#123): pinch and
scroll pass through the ruler and guides overlays (their TouchAreas ignore
pinch and reject scroll) to the viewport; Z and F are bound in the crop key
scope and Cmd-0/1/2 are the menu's. There is no click-to-zoom in the tool.
The overlays are drawn in screen pixels from the current view, so handles,
the ruler and guide ends keep their size and hit reach at any zoom, and are
clipped to the viewport. The ruler's line and the guides
(`ui/overlay-line.slint`, #205) are 1 logical px (`Metrics.guide-line-width`)
in a slightly translucent `Palette.guide-line` (or `guide-active`), with a
faint dark `guide-edge` 0.5 px wide along either side rather than a casing
under the line, so the edge being followed shows through it on light and
dark photos; their ends are hollow rings. Only the drawing is thin: an end's
hit reach is Rust's and unchanged.
*Straighten ruler (#120).* In the crop tool, L or the Ruler button turns on
a ruler (`apps/desktop/src/ruler.rs`, overlay `ui/ruler.slint`): a drag
draws a line in tool pixels, and on release the straighten angle changes
by the turn that lays the line along the closer axis (within ±45°, so level
or plumb), clamped to ±45° overall, as one angle interaction of the tool,
and the ruler goes off. Tool space is the oriented frame (EXIF orientation,
quarter turns, flip) turned by the angle, exactly what the screen shows,
and the angle is clockwise in that space, so the same turn is right under
any quarter turn or flip. A click draws nothing; Esc
(`crop.ruler_cancel`, ahead of `crop.cancel`) leaves the ruler and keeps
the tool. `ruler::LineDrawing` and `ruler::Line` know nothing about
straightening, and the overlay draws whatever line Rust publishes, so
guided perspective collects its guides with them.
*Guided perspective (#129).* G or the Guided button (`crop.guided`) turns
on guided mode (`apps/desktop/src/guides.rs`, overlay `ui/guides.slint`;
it and the ruler take turns). A drag draws a guide, classed vertical or
horizontal by the axis it is closer to on screen (`Line::levelling`),
clipped to the photo and kept in *oriented* pixels so it stays on the
photo's content as the correction under it changes; at most two of each
axis (a third is refused with a hint). After each change
`image_domain::solve_guides` solves Vertical, Horizontal and the straighten
angle (see [Perspective and lens distortion](#perspective-and-lens-distortion-121))
and the tool applies them as one angle interaction
(`CropTool::set_perspective`, which refits the crop from where the
interaction began, like the straighten slider). A guide's ends drag (the
press grabs the nearest end within 10 logical px, the pointer maps back
through `CropTool::tool_to_oriented`) and re-solve live; an end dragged off
the photo shows the guide red, solves without it and deletes it on
release; Backspace or Delete (`crop.guide_delete`) deletes the selected
guide (the last drawn or grabbed). With no guides left the values return
to what they were before the first. A failed solve (guides on one line,
too short) keeps the previous values and says why; guides that cannot
all be exact (two and two, when the photo's field of view differs from
the model's) are solved in the least-squares sense and the hint says by
how much they disagree; values at the slider limits are flagged. Esc
(`crop.guided_cancel`, after `crop.ruler_cancel` and ahead of
`crop.cancel`) leaves guided mode and keeps the correction. Like every
crop tool change the result is a preview that Done commits with the crop
as one "Crop" step; the values it writes are the existing
`perspective_vertical`, `perspective_horizontal` and `straighten`
settings, so render, export, thumbnails and copy/paste follow them.

*Guides kept with the edit (#136).* Since schema 9 the guides are kept
too, as `DevelopSettings::guides` (`develop_settings::PerspectiveGuides`),
beside the adjustments rather than in them: they never render, are not in
`render_key()` or `EditParameters`, and a change to them alone re-runs no
develop stage (the frame session sees equal parameters; control-demo checks
the stage counters) and refreshes no thumbnail (`Looks::set_settings`
ignores them). They are stored in the *as-shot* frame: the developed frame
with the EXIF orientation only, before the user's quarter turns and flip,
any warp and the crop, normalised to 0…1, with each guide's axis as shot.
`Framing::as_shot_to_oriented` / `oriented_to_as_shot` (and the crop
tool's copies) map them through the user's turns and flip
(`Orientation::with_user_transform`), and the axis turns with an odd
number of quarter turns, so turning or flipping the photo, in the tool or
outside it, keeps them on its content with nothing rewritten; the
correction turns with it (`Geometry::rotate_clockwise`, `flip`). The
values before the first guide are kept as `base`, also as shot
(`GuideBase::of` / `applied_to`), so deleting every guide in a later
session returns to them as it does in the first. The crop tool restores
the guides when it opens (`GuideSession::restore`) and shows them without
solving ("Guides kept with the edit · drag one to solve again", also after
a turn or flip in the tool); moving, adding or deleting one solves again.
Done previews the guides with the framing (`EditDocument::preview_guides`)
and commits both as one "Crop" step, so undo and redo cover guide changes
with the values they solved; Cancel drops them. Setting Vertical,
Horizontal or the angle by slider afterwards keeps the guides (they then
show off their axes, also while the crop tool is open, #170); the crop
tool's Reset Crop and Reset Geometry, Reset Geometry (#169), the Crop &
Rotate section reset and Reset All drop them, and a paste drops them when it changes the
values they were solved into (see
[Copying, pasting and syncing settings](#copying-pasting-and-syncing-settings-58)).
Guides do not make a photo *look* edited: a photo whose only change is
guides that solved nothing develops exactly like a never-edited one (its
thumbnail stays the embedded preview). `ui.inspect` reports the open
photo's committed guides as `guides` (as shot, with the base), and the
crop tool's as `crop.guided.guides` (oriented pixels, axes as shown),
`crop.guided.as_shot` and `crop.guided.kept`.
Typed ratios (#93) are `CustomAspect`s: `W:H` (or `W x H`, `W/H`, a lone
`W` for `W:1`) with sides up to 1000 in hundredths and at most 10:1. They
keep their typed label but compare by proportion in either orientation,
since every preset applies in the crop's own orientation and X turns it. A
typed ratio equal to a built-in one is that built-in. Saved ratios are an
app preference, not a develop setting: the desktop keeps up to 12, one
label per line, in `<catalog>.crop-presets` next to the catalog. When the
tool opens on a crop that matches no built-in, the first saved ratio it has
becomes the shown preset. Stored crops stay normalised rectangles, so the
settings schema is unchanged. The panel's ratio field (Aspect ▸ Custom…) and the commands
`crop.set_aspect {width, height, save}` and `crop.remove_aspect {ratio}`
share one Rust function each, and `crop.preset`'s choices list the saved
ratios after the built-in ones.

*Renders* (`render-core`, so `pwl render` and export) resolve the same
`Framing` from the stored settings and the RAF's in-camera crop. Level
framings (any crop, quarter turns and flips) develop exactly the crop's
stored rectangle and area-average it as before. A straightened render
develops the crop's stored bounding box in strips and averages, per output
pixel, bilinear samples at `Framing::output_to_stored` of a sub-pixel grid
(about one sample per source pixel when downsizing, at most 16×16). Each
sample belongs to the strip holding its upper tap, so the strips partition
the samples and the pixels never depend on the worker count. A test pins
the straightened render to an independent resampling of one developed
region through the same map.

*Thumbnails and stand-ins (#87)* are drawn from the camera's embedded
preview, which covers the whole developed frame at a smaller size (a GFX
shot at 1:1 still embeds the full 4:3 frame), so they apply the geometry
themselves. `develop_pyramid::frame_preview` builds a `Framing` on the
display-oriented preview with the in-camera aspect, from the catalog's
`photo_metadata` (or the inspection, for stand-ins), as the default crop,
and samples it bilinearly through `output_to_stored`; it returns `None` when
nothing changes. Because the crop is normalised, the preview and the
developed frame select the same region; only the camera's own few pixels of
framing difference remain. The thumbnail cache keeps the whole frame, so an
edit never rewrites it. The Library frames each decoded grid thumbnail on its
decode thread and keys the decoded image by the cache key plus the framing,
so a re-framed photo is decoded anew while its previous image stays on
screen. It learns a photo's committed geometry from the catalog
(`EditCatalog::committed_settings`) for edited photos when rows load, after
its own paste, sync, undo and redo, and from Develop on each committed step
of the open photo (crop, rotate, paste, undo, redo, reload). Develop's
stand-in requests carry the photo's committed geometry; a stand-in framed
under another geometry is dropped and decoded again. Once a photo has
develop edits beyond its geometry, its thumbnail is rendered instead (see
[Developed thumbnails](#developed-thumbnails-108)).

### Perspective and lens distortion (#121)

Vertical and Horizontal (keystone) perspective and a manual Distortion
(barrel/pincushion) slider extend the geometry above from an affine map to
one *inverse* map, output → source, that every consumer samples through:

```text
output/screen ─affine─▶ canvas ─P⁻¹ (homography)─▶ lens-corrected ─radial─▶ oriented ─orientation─▶ stored
               crop + straighten                   (perspective)           (distortion, #92)
```

- **Spaces.** A new *canvas* space sits between output and oriented: the
  corrected frame, the oriented frame's size. The crop and straighten angle
  are now defined on the canvas (identical to the old oriented frame when
  there is no correction), and the tool square shows the canvas.
- **The map.** `image_domain::Warp` holds the chain as
  `out(radial(project(H · p)))`: a 3×3 homography `H`, the radial
  polynomial and a 2D affine `out`, so an affine before it (output or
  screen pixels → canvas) folds into `H` and one after it (oriented →
  stored) into `out`. `image_domain::SourceMap` is either a plain affine or a
  `Warp`; `Framing::output_to_stored`, `tool_to_stored` and
  `canvas_to_stored` return it. With every slider at 0 `Geometry::warp`
  returns `None`, the map stays `SourceMap::Affine`, and every consumer runs
  its old code path unchanged, so default output is byte-identical.
- **Perspective.** Coordinates are normalised about the frame centre by the
  half-diagonal `s`, and the camera is a pinhole of focal length `s`.
  Correcting converging lines is a virtual rotation of the camera about its
  centre of projection, the textbook rotation-induced homography `K R K⁻¹`
  (`K = I` in these units): `P = T · R(ω)`, `R` by Rodrigues' formula from
  `ω = (ω_x, ω_y, 0)` (Vertical tilts about the horizontal axis,
  Horizontal about the vertical), `T` re-centres the image of the frame
  centre and keeps the local scale there. `P⁻¹ = Rᵀ · T⁻¹`. Points with
  `w ≤ 0` (behind the virtual camera) have no source. Sliders are linear
  in angle, ±100 = ±40°. Signs follow Lightroom: Vertical below 0 widens
  the top (fixes a camera tilted up), Horizontal above 0 widens the right.
  Because `ω` lies in the image plane, quarter turns and the flip turn or
  mirror it exactly: `Geometry::rotate_clockwise` maps `(V, H) → (H, −V)`
  and the flip negates H, so turning a corrected photo turns its
  correction with it.
- **Radial distortion.** The lens-corrected point `n` is recorded at
  `n · (1 + k₁r² + k₂r⁴ + k₃r⁶)` (the Brown–Conrady radial polynomial,
  centred on the frame). Distortion sets `k₁ = −D/100 · 0.25`: positive
  corrects barrel distortion (the corners are drawn from nearer the
  centre). Past the first radius where `r(1 + …)` stops increasing the
  polynomial folds back, so points there have no source.
- **How #92 plugs in.** The RAF's embedded distortion profile is another
  radial term in the same slot (see
  [Lens profile corrections](#lens-profile-corrections-92)): its fitted
  `k₁…k₃` are added to the manual `k₁` and its fill scale goes into `out`,
  so the shader, the CPU twin, render-core and the planner need no new
  stage. Chromatic aberration would be a per-channel scale of the same
  radius.
  Guided perspective (#129, drawn lines) solves for a `Tilt` and writes the
  sliders through `Tilt::to_sliders`.
- **Guided perspective (#129).** `image_domain::solve_guides` takes guides
  (segments of the oriented frame tagged vertical or horizontal) and the
  current geometry, and returns the Vertical, Horizontal and straighten
  values that make them plumb and level. Each guide is mapped through the
  current radial correction (`undistort`, the inverse of the radial
  polynomial up to its fold) and normalised; under `P = T · R(ω)`, `T`
  keeps directions, so a guide from `a` to `b` points along
  `Rot(θ) · (π(R(ω)b) − π(R(ω)a))` in the result (`π` the perspective
  division). The residual of a guide is its angle from its axis there; a
  Levenberg–Marquardt fit of `(ω_x, ω_y, θ)` with a numerical Jacobian,
  every step clamped to ±40° of tilt and ±45° of straighten, is started
  from the current values and from no tilt, and keeps the better fit. In
  vanishing-point terms two guides of an axis fix that axis' vanishing
  point and the result has them along the axis exactly when the corrected
  rotation maps it there, two conditions. So one guide straightens only (a
  line cannot tell a tilt from a turn; the turn is the smaller change), two
  verticals solve Vertical and straighten, two horizontals Horizontal and
  straighten, two and one all three exactly, and two and two all three in
  the least-squares sense (the model's focal length is the half-diagonal,
  so two vanishing directions are orthogonal only when the photo's field
  of view matches). One vertical and one horizontal straighten only. What
  is not solved is kept. Guides on one line or shorter than 1 % of the
  half-diagonal are errors; a residual over 0.5° is reported as
  inconsistent. `Warp::to_canvas`, the exact inverse of `to_source`
  (inverse of the affine, then the radial polynomial by bisection, then
  `H⁻¹`), maps guides back to the screen for drawing. Tests project lines
  through a known keystone (and distortion) and recover it, check quarter
  turns and the flip, and the degenerate cases.
- **Constrain crop.** Always on. `Framing::new` shrinks the crop about its
  centre, keeping its aspect, until its outline (64 samples per edge, a
  `2·10⁻⁴`-of-half-diagonal margin, so the result does not depend on the
  resolution) shows only the oriented frame. A crop whose centre the
  correction pulled to an edge (less than half of the scale it would get at
  the canvas centre) first moves the least distance towards the centre.
  The stored crop is never rewritten, so returning the sliders to 0
  restores the framing exactly, and a slider change re-fits immediately.
  The crop tool's drags, presets and straighten use the same outline test.
  Not done this round: Lightroom's extra Rotate, Aspect, Scale and X/Y
  offset sliders and an unconstrained mode, and the crop is not the
  maximal inscribed rectangle.
- **Stages.** Geometry is not part of the source, linear or spatial stage
  keys, so a slider tick only re-frames: the GPU recomposes resident tiles
  through the new map and the planner requests just the newly visible
  tiles. The spatial stage (sharpening, noise reduction) keeps running in
  source orientation before the resample, like straighten.
- **GPU viewport.** `ComposeView::screen_to_stored` is a `SourceMap`. The
  frame uniform (now 192 bytes) carries the affine rows plus the
  homography, `k₁…k₃`, the fold radius and an enable flag; `tiled.wgsl`'s
  `stored_at` ports `Warp::to_source` (f32 on the GPU, f64 in the CPU twin,
  within one code). Points without a source map to `OUTSIDE`, far from
  every core, so they letterbox; supersamples without a source are skipped
  (on both twins) so a pixel at the edge cannot pick up whichever tile's
  clamped edge texel. Supersampling uses the largest local scale on a 5×5
  grid. A draw's scissor comes from a 48×48 grid of screen cells, each with
  the padded stored bounds of its corners; cells with a corner without a
  source can reach any tile.
- **Tile planner.** `plan_view_within` cuts the visible rectangle into
  16×16 cells and maps a 33×33 grid of it (each cell's corners, edge
  midpoints and centre). A cell's stored box is the bounds of its nine
  points grown by twice the largest midpoint sag plus a pixel (how far the
  curve can bow between samples), or by the cell's size when a point has no
  source; the footprint is their union, and only tiles under some cell's
  box (plus the sampling reach) are planned. The cells are built once per
  rectangle and shared by the bounds and the tile filter, and the plan
  carries the settled level (`ViewPlan::settled_target`) so a draft compose
  does not plan twice: a warped plan pair at 100 % costs about 1.5 ms in a
  debug build (it was about 40 ms with the earlier 64×64 grid, which a
  profile-corrected photo now pays on every pan, #92).
- **Renders.** render-core's warped path develops the crop's stored bounds
  (`develop_pyramid::map_bounds`, 256 samples per edge) and averages a
  sub-pixel grid sized by the largest local scale over the frame. Strips
  own samples exactly as for straighten (by the upper tap), and an 8-column
  cell index tells each strip which columns can reach it, so the pixels
  stay independent of the worker count. Export dimensions are the
  constrained crop's size.
- **Thumbnails and stand-ins** use `frame_preview`, which builds the same
  `Framing` on the embedded preview, so they show the same corrected crop.
- **Controls.** Three registry controls in `Section::Geometry`, each
  −100…100 in whole steps, default 0: `geometry.perspective_vertical`
  ("Vertical") and `geometry.perspective_horizontal` ("Horizontal") under
  a Transform heading, and `geometry.distortion` ("Distortion") under
  Lens, at the end of the Develop panel (sliders
  `slider.geometry.perspective_vertical`, ...). They are ordinary
  registry rows: a drag previews live and its release commits one undo
  step ("Undo Vertical"), double-clicking the label resets, `develop.set`
  and `develop.reset` and `pwl render --set
  geometry.perspective_vertical=-40` (or `distortion=40`) take them.
  Vertical and Horizontal travel with the Crop & Rotate section on
  copy/paste and reset; Distortion travels with the Lens section (#92),
  with the lens profile switch. They are not crop tool
  settings, but while the crop tool is open (#170) the panel's Vertical,
  Horizontal and Distortion (drag, double-click reset, `develop.set` and
  `develop.reset` with only these ids) and Profile corrections
  (checkbox, Photo menu, `develop.lens.profile`) change the tool's
  session instead of closing it (`CropTool::set_perspective`,
  `set_lens_corrections`): the crop view, overlay, ruler and guides
  follow the new warp, the crop refits inside it by the straighten
  constraint on the combined warp (a crop shrunk during one drag grows
  back if the drag returns; after the release it stays, as with
  straighten), Done commits them with the crop as one "Crop" step and
  Esc takes them back. Every other Develop control (tone, colour,
  detail, white balance, black & white, LUT, paste, the resets, Update
  Process, undo and redo) still commits the crop session and closes the
  tool before its own step, since Esc could not take a tone change back
  without mixing undo steps; the white balance menu and
  `develop.white_balance` used to drop the crop preview while leaving the
  tool open, and now close it the same way. The edit summary lists them
  only when non-zero.
- **Checks.** `ui.inspect` reports `framing` in Develop: the output size,
  the stored crop, its centre, the three sliders, `warped`, and
  `outline_outside`, how many of the output outline's samples (64 per
  edge) map outside the photo (0 means no empty corners).
  `export.start` takes an optional `size` (`original` or a long edge).
  `cargo xtask control-demo` sets Vertical −60 and Distortion +40 on the
  GFX fixture and checks that the stage runs do not change, the fitted
  crop shrinks with its aspect kept and shows no empty corners, an
  original-size export has the fitted size and differs from the
  uncorrected one, and that back at 0 the framing and the export are
  identical to before.

The maths is derived from first principles and textbook projective
geometry; see the technology register.

### Lens profile corrections (#92)

Fujifilm RAFs record the lens's geometric distortion next to its vignetting
profile (`GeometricDistortionParams`, parsed by #84's bounded FujiIFD
reader). Process 7 corrects it as a geometry warp, in the *corrected* frame
of the design note above: between the stored frame and the oriented one,
inside the same `image_domain::Warp` as perspective and the Distortion
slider, so the Develop view (tile planner, GPU compose and its CPU twin,
overlays), render-core's strip resampler, `pwl render`, export and
developed thumbnails all sample through one map.

- **Meaning of the values (clean-room).** Nothing about the values was
  taken from other software. They were read by aligning our uncorrected
  render with the camera's own corrected JPEG (embedded in the RAF) on the
  X-Pro2 (XF50) and GFX 50R (GF45) fixtures: a local block-matching
  displacement field between the two, fitted against candidate readings.
  The values are the radial displacement in percent: the corrected point at
  normalised radius `r` was recorded at `r · (1 + v(r)/100)`, `v` evaluated
  at the *corrected* radius, with radius 1 at the profile's reference
  radius, which on every reviewed file is the frame's half-diagonal (as for
  vignetting). Positive values correct pincushion (X-Pro2 XF50, +0.98 % at
  the corner), negative ones barrel (GFX GF45, −3.3 %). The field between
  our render and the camera JPEG is `α · v(r)` plus a uniform scale (the
  camera's fill), `α` 0.96–0.97 on the GFX; we apply the profile as
  recorded (`α = 1`).
- **Model.** `raw_loader::DistortionCorrection::Embedded` interpolates `v`
  linearly in `r²` from 0 at the centre (held beyond the last sample),
  rescales the radius to the developed frame's half-diagonal, and fits
  `f(r) = 1 + k₁r² + k₂r⁴ + k₃r⁶` to `1 + v/100` (within 0.2 px of the
  table at full resolution on the X-Pro2 fixture, 0.6 px on the GFX).
  Profiles that are all zero (manual lenses, some fixed lenses), exceed
  ±15 % or whose reference radius is not within 1.25× of the half-diagonal
  are not applied. The result is an `image_domain::LensDistortion`: the
  three terms plus a *fill scale* `σ_L = (1 − margin) / max f` over the
  canvas edge, so the corrected image just fills the canvas as the camera's
  JPEG does (barrel scales up, bound at the middle of the long edges;
  pincushion scales down, bound at the corners). The margin is 10⁻⁵
  half-diagonals (0.04 px on 50 MP); 5·10⁻⁴ magnified visibly past the
  camera JPEG.
- **In the warp.** The profile's terms are added to the manual `k₁`
  (Distortion slider), so the slider remains a manual amount on top of the
  profile, and `σ_L` goes into `out`. The terms are centred on the frame and
  measured in half-diagonals, so they commute with quarter turns and the
  flip (tested): the canvas keeps the oriented frame's size, and the output
  size, the crop's normalised coordinates and the export size are
  unchanged by the profile. Every canvas point shows the frame by
  construction, so a profile alone never constrains the crop
  (`Framing::fit_warp` is `None`), and a crop keeps its place in the
  picture while the content under it moves by the correction (which is why
  it is a process version). With a manual warp on top, the crop is
  constrained against the whole warp exactly as in #121, with the same
  largest-centred-rectangle fit and outline test that straighten uses.
- **Process 7.** `ProcessVersion::LATEST` became V7 (V8 since #174): new imports and full resets
  get it, existing photos keep their process until **Update to Current
  Process** (one undo step), as for #84's process 5. Only framing reads it:
  `DistortionCorrection::for_process` is `Embedded` from V7 and `Off`
  before, and the develop is V6's, so stage keys, tiles and caches are
  shared. A V7 photo with profile corrections off, or a file without a
  usable profile (the K10D PEF), renders V6's bytes exactly (render-core
  test and `md5` of `pwl render`); every older process's pinned hashes are
  unchanged.
- **Setting, schema 12.** `adjustments.geometry.profile_corrections`
  (default on) is written only while `false`, so every existing document
  keeps its shape and render key. Only V7 renders it, but the process
  check alone is not enough: Copy Settings' Lens section can paste `false`
  onto a photo still on V6, and a build without the field would drop it on
  re-save, so updating that photo to V7 later would silently turn the
  correction back on. Schema 12 makes older builds refuse such documents
  (`NewerSchema`); schema 11 documents migrate unchanged (a stray value
  that schema 11 ignored is dropped), with the same render key.
- **UI.** Develop ▸ Lens has a compact **Profile corrections** (until
  #189, "Enable profile corrections"; shortened to leave room for the
  Vignetting disclosure)
  checkbox right-aligned in the Lens heading row (no extra row, #144's fit;
  id `develop.lens.profile`, `<=>` bound, accessible checkbox role and
  label). It is on by default under V7 when the file has data; disabled
  with a tooltip saying why otherwise (the file has no lens profile, only
  Fujifilm RAFs embed one and the manual Distortion slider still applies;
  or the photo needs process 7 through Photo ▸ Update to Current
  Process).
  Toggling is one undo step ("Undo Profile Corrections") and only
  re-frames; in the crop tool it is part of the crop session instead
  (#170, see [Perspective and lens distortion](#perspective-and-lens-distortion-121)). **Photo ▸ Lens Profile Corrections** is the same switch.
  Copy Settings has a new **Lens** section (copied by default) holding
  Distortion and the profile switch.
- **Overlays.** Guides are kept as shot (#157) and spots in the sensor frame
  (#131), so both stay on the content they were drawn on with the profile on
  or off; the guided solve undoes the profile with the manual distortion
  before solving, so the same lines need a different keystone with it on.
  Desktop tests draw a spot near a corner and guides along known lines with
  the profile on and off and check where they land.
- **Embedded previews and stand-ins** are the camera's JPEG, already
  corrected in camera, and are not warped again; developed thumbnails
  (#137) render through render-core and are.
- **Control channel and CLI.** `develop.lens.profile {enabled}` (no
  argument toggles) sets the switch as one undo step and errors when the
  photo has no profile or an older process. `ui.inspect` reports `lens`
  (`has_profile`, `enabled` (the setting), `applied` (setting, file and
  process 7), `available` and the disabled `reason`, plus the applied
  profile's `corner_percent` and fill `scale`) and `framing.lens_profile`;
  `framing.warped` now means the manual sliders warp.
  `pwl render --no-lens-profile` renders with the switch off.
- **Cost.** Without a warp nothing changes (`SourceMap::Affine`). With the
  profile, a 100 % pan tick (`distortion_pan_frame`) costs about 0.5 ms of
  CPU on the X-Pro2 and 1.0–1.2 ms on the GFX against 0.3 ms and 0.7 ms with
  it off (release, load 26–35); the K10D is identical. A full-size export
  takes about 15–20 % longer (GFX 3.1 → 3.8 s, X-Pro2 2.4 → 2.7 s) for the
  sub-pixel resample.
- **Validation against the camera JPEG.** Corner and overall alignment of
  our render with the embedded JPEG (block-matching shift, JPEG pixels,
  median):

  | Fixture | Overall, off → on | Corners, off → on |
  |---|---|---|
  | X-Pro2 (XF50) | 3.28 → 0.13 | 2.01 → 0.12 |
  | GFX 50R (GF45) | 6.18 → 0.41 | 23.10 → 0.99 |

  The GFX corner residual matches the camera applying about 97 % of its own
  profile. `cargo xtask control-demo` repeats a smaller version on the GFX
  at 1024 px (12 corner patches, normalised cross-correlation, median
  shift): 4.91 px off, 0.10 px on (X-Pro2 1.23 → 0.09), and checks the
  corrected export is byte-identical after off and on again.
- **Not done (follow-ups).** The Lensfun fallback for files without a
  profile (#82). Lateral chromatic aberration from the RAF's embedded CA
  parameters followed in process 12 (#167), in the develop rather than this
  warp: see [Lateral chromatic aberration](#lateral-chromatic-aberration-process-12-167). A separate
  vignetting switch is not offered: vignetting stays part of the develop
  (process 5).

The browse-to-edit adapter establishes the committed-fixture workload baseline.
The remaining catalog/performance milestone should extend that evidence with
private local 8k x 8k 16-bit TIFF film scans and representative approximately
100-megapixel Fujifilm RAWs. A controlled backend or tiled-engine comparison
follows only when measured format support, preview extraction,
latency, memory, quality, concurrency, failure handling, or distribution
requirements justify it. The TIFF cases are important controls: they stress the
general pipeline without attributing raster decode, tiling, or cache cost to RAW
development. The 100-megapixel RAW cases expose backend, working-memory, tile,
GPU-limit, and export behavior at the intended upper end.

### Nikon in-file distortion (#274)

NEF support starts with the Nikon Z 50 (12- and 14-bit lossless). Its
NIKKOR Z DX 16-50mm kit lens relies on software distortion correction
("On (Required)"), so without it every kit-lens photo is visibly barrelled.
Nikon mirrorless bodies record that correction in the raw SubIFD's
`NikonNEFInfo` (0xC7D5): `DistortionInfo` (0x0005) holds a polynomial and
0x0008 the optical centre's offset (where in-body stabilisation left the
sensor). `raw-loader`'s `nef.rs` reads both into
`EmbeddedLensData::distortion_polynomial`, and process 7's
`DistortionCorrection` turns it into the same `image_domain::LensDistortion`
as a Fujifilm profile, so everything downstream (Framing, the Develop view,
`pwl render`, export, thumbnails, the Lens checkbox) is unchanged.

- **Model.** From a point of the corrected image at radius `r` from the
  optical centre to where it was recorded:
  `r · (1 + c₃ρ² + c₂ρ⁴ + c₁ρ⁶) / (1 + q)`, `ρ = r / half-diagonal` of the
  image area, `c₁…c₃` the signed rationals at bytes 20, 28 and 36 (highest
  power first) and `q` the camera's zoom at 64. Tag ids and names follow
  ExifTool's published Nikon table; the byte layout was read from
  exiftool's verbose dumps as a black box; LightCraft's notes described the
  model (facts only, see the technology register).
- **Validation.** Our uncorrected render of nine NEFs from six bodies,
  matched against each camera's own corrected JPEG (normalised
  cross-correlation of log-luminance detail, 1,500 to 8,800 patches per
  file): the Z 50 fixtures, a Z 30 at 40 mm and a Z fc at 50 mm (the Z 50's
  DX sensor, so the FX-style 21.6 mm normalisation radius maps to the DX
  half-diagonal), a Z 6II and a Z 8 with a −25.7 px sensor shift. Outside
  zooms' wide end the corrected median error is 0.4 to 1.1 px at full size;
  every other coefficient order or radius unit is 2 to 25 times worse, and
  `1 / (1 + q)` matches a free-fitted zoom to within 0.0001.
- **Residual on the fixtures.** The Z 50 fixtures are at 20 mm, close to
  the zoom's wide end, where Nikon's native Z zooms keep a smooth edge error
  that the recorded terms do not describe (LightCraft reports the same on
  the Z 24-70 at 24 mm). Measured through `pwl render` against the embedded
  JPEG, signed radial error in full-size pixels (negative: our detail sits
  closer to the centre):

  | Fixture | Uncorrected at 0.5 / 0.7 / 0.9 | Corrected at 0.5 / 0.7 / 0.9 | Median shift |
  |---|---|---|---|
  | 12-bit | −5.8 / −20.7 / −32.5 | +2.4 / +8.5 / +11.2 | 6.1 → 2.3 px |
  | 14-bit | −5.8 / −20.5 / −32.2 | +2.4 / +8.5 / +11.1 | 6.6 → 2.3 px |

  About two thirds of the barrel is removed and the remainder slightly
  over-corrects at the edge. The control demo's NEF step checks this at a
  1024 px long edge with a looser gate than Fujifilm's (`NEF_LENS`).
- **Scale.** The camera's `1 / (1 + q)` (1.0055 on the fixtures), capped at
  the fill scale so no corner can be empty, rather than the fill scale
  itself: it is what the camera's JPEG framing uses.
- **What is applied, conservatively.** Only validated bodies (`NIKON Z 50`
  at its full 5568×3712 image area, so not after an in-camera 1:1 or 16:9
  crop), the known record layout (version `"0100"`, mode 1 or 3, the
  21.6 mm radius, four terms with the last zero, `|q| ≤ 0.2`) and an
  optical centre within 1 px of the frame's, since our warp is centred.
  Other Nikon bodies rawler decodes open without the correction until
  each is validated. Vignetting (0x0006) and 0x0007 (perhaps lateral
  colour) are not read: their models are unknown.
- **High Efficiency NEFs.** `NEFCompression` 13 and 14 (maker note
  0x0051, byte 10: the TicoRAW modes) are refused up front by `decode` and
  `inspect` as `UnsupportedCamera` ("High Efficiency NEF (TicoRAW)
  compression is not supported"), so the Library shows the unsupported
  camera or mode message rather than a decoder error.
- **Binning.** The Z 50's 2×2 draft levels sit slightly outside the
  generic Bayer draft gate (pooled 0.041, display 12.2, chroma 0.063 on the
  12-bit file), from fine detail and noise rather than bias (mean channel
  bias under 2.2e-4); `region.rs` gives the Z 50 its own documented gate.
  At k = 4 both files meet the generic one.

### Lateral chromatic aberration, process 12 (#167)

Fujifilm RAFs also record the lens's lateral chromatic aberration, FujiIFD
tag `0xF00F` (`ChromaticAberrationParams`, read by #84's bounded FujiIFD
parser into `EmbeddedLensData::chromatic`). Process 12 corrects it in
`raw_loader::chromatic`, on the CFA mosaic before demosaicing, gated on the
same Develop ▸ Lens ▸ Profile corrections as process 7's distortion.

- **Meaning of the values (clean-room).** Nothing was taken from other
  software; exiftool was used only as a black box to list the tag. The tag
  is a signed-rational array `[scale, r₁…rₙ, red₁…redₙ, blue₁…blueₙ]` with
  the other lens profiles' radius convention (`scale · n` px is radius 1,
  the recorded frame's half-diagonal): `n = 10` at radii 0.1…1.0 on the
  X-Trans bodies and the XF10, `n = 8` at `√(k/8)` on the GFX 50R. It was
  read by measuring where each channel's edge sits: on each file the red,
  green and blue sensor planes were interpolated each from its own samples
  only (`cargo run -p raw-loader --example ca_probe`, so no demosaic lends
  one channel another's edges), and at strong radial edges in the outer
  30 % of the radius each channel's step position was measured along the
  radius. Red and blue sit off green in the direction and, on Bayer, by the
  size of `ρ · v(ρ)`: a value `v` is the channel's radial magnification
  relative to green, as a fraction (the lens images a point green records
  at radius `ρ` at `ρ · (1 + v)` in that channel). Reviewed values are below
  0.1 % (about 3 px at a 24 MP corner); manual lenses record zeros.
- **The X-Trans share.** On Thomas's X-Pro2 + XF18 files the edges sit at
  about 0.65 of what the profile records (0.6–0.8 by edge position and by a
  least-squares fit of the profile's shape), and the camera's own JPEG of
  those shots matches a correction by 0.65, not by all of it: the full
  value overcorrects into an opposite fringe of 0.5–1 px. On the XF10's
  Bayer files the full value lands on green (planes +1.1/−0.6 and
  +1.3/−0.9 px at the corners → 0.00/+0.20 and +0.08/−0.03). So
  `X_TRANS_GAIN` = 0.65 scales the profile on an X-Trans mosaic and Bayer
  takes it whole. This rests on one X-Trans lens; an undercorrection of
  another lens leaves a smaller same-sign fringe, which is less visible
  than the opposite-sign one an overcorrection leaves.
- **The correction.** Green samples are untouched. A red or blue sample at
  `p` becomes `S(p) + K(q) − K(p)`, with
  `q = c + (p − c)(1 + g · v(|p − c| / D))` (`c` and `D` the developed
  frame's centre and half-diagonal, `g` the gain above, `v` linear in `r`
  between samples and held outside them) and `K` the Gaussian-weighted
  (σ 1 px, 3 px reach) mean of the channel's own samples, clipped to the
  interpolation rectangle. Where the channel is smooth `K(q) − K(p)` is 0
  and the sample's detail and noise are kept; across an edge it moves the
  edge by `q − p`. Profiles above 1 % or whose reference radius is not
  within 1.25× of the half-diagonal are not applied (as for the others).
- **Why before the demosaic, not in the warp.** The issue proposed a
  per-channel radial scale in `image_domain::Warp`'s slot, after the
  develop. Prototyped there it fails: our demosaics (#60's residual
  interpolation and the Bayer one) guide red and blue by green's high
  frequencies, so the developed red and blue already carry green's edge at
  green's position plus their own displaced residual, and scaling them moves
  green's share too, leaving opposite-sign fringes of half to all of the
  original. Measured with the same edge metric as below (R−G / B−G px):
  simulating the Warp slot on process 11's renders (red and blue resampled
  by the profile in camera RGB), the full profile turns DSCF8324's
  +1.04 / +1.54 into −1.78 / −2.58, DSCF8373's +1.11 / +1.74 into
  −0.79 / −1.25 and the XF10 DSCF8407's +1.28 / −0.70 into −0.62 / +0.87;
  at 0.65 of it the X-Trans medians come closer (DSCF8373 −0.04 / −0.17)
  but the spread stays (median |B−G| 0.90 against process 12's 0.25).
  Correcting the mosaic gives the demosaic aligned samples. It
  also needs no GPU or CPU-twin change: the corrected mosaic replaces the
  decoded one inside `MosaicSource`, so whole-frame develops, regions,
  tiles, binned levels, auto white balance, render-core, export and
  developed thumbnails all read the same samples and stay exact with one
  another; the warp, planner and shaders are unchanged.
- **In place.** `LateralShift::apply` corrects in row batches of at least
  the correction's reach (its largest shift plus the kernel, at least 128
  rows), each into a buffer from the uncorrected samples, writing a batch
  back once the next is done, so it needs two batches (1.5 MB on the
  X-Pro2, 2.1 MB on the GFX), not a second mosaic (`region_memory` test).
  Rows in a batch are split over up to 8 threads.
- **Process 12 and the setting.** `ProcessVersion::LATEST` was V12 (V13
  since #213, which keeps the correction); existing
  photos keep their process until Update to Current Process.
  `DevelopOptions::for_process` gives `chromatic: Embedded` from V12, and
  `profile_corrections: false` turns it `Off` (render-core's
  `source_options`, preview-service's `SourceVariant`). No new setting and
  no schema change: Profile corrections now covers distortion (from
  process 7) and lateral colour (from process 12). V12 with the switch off,
  files without a usable profile and every older process render their
  previous bytes; the pinned hashes of processes 1–11 are unchanged.
  `MosaicSource::develops_as` lets a source opened one way serve the other
  when the file has no profile, so those photos never reopen.
- **Desktop.** The Profile corrections checkbox is enabled on V12 when the
  file has either profile; a file with only a CA profile (the XF10, whose
  distortion profile is all zeros) explains that it needs process 12 on
  older processes. Its tooltip and `develop.lens.profile`'s description
  mention colour fringes. Toggling it on a V12 photo
  with a CA profile reopens the source (re-decode, and correct when on) as
  well as re-framing; one undo step as before. The UI is not blocked (the
  control channel answers in a few ms meanwhile) and the old frame and its
  histogram stay on screen, under the "Decoding RAW" status, until the new
  frame replaces them: on the Mac Studio, median of five, turning it on
  takes 261 ms (X-Pro2), 248 ms (XF10) and 595 ms (GFX) to the new frame,
  turning it off 104, 67 and 169 ms; a toggle that only re-frames (older
  processes, files without a CA profile) shows its frame at once. No new UI row, so the 13" fit is unchanged. `ui.inspect`'s
  `lens` gains `chromatic {has_profile, applied}`; `has_profile` stays the
  distortion profile's.
- **Measured, fringe at the corners** (median radial edge position of red
  and blue relative to green, full-frame px, + = outside green, outer 30 %
  of the radius; the X-Pro2 rows on the rendered sRGB images, `pwl render`
  at full size, against the camera's JPEG embedded in the RAF):

  | File | Camera JPEG R−G / B−G | Process 11 | Process 12 |
  |---|---|---|---|
  | X-Pro2 XF18 DSCF8324 | −0.14 / −0.04 | +1.04 / +1.54 | +0.08 / −0.10 |
  | X-Pro2 XF18 DSCF8360 | −0.20 / −0.35 | +1.61 / +1.97 | +0.14 / −0.66 |
  | X-Pro2 XF18 DSCF8373 | −0.06 / +0.14 | +1.11 / +1.74 | +0.11 / +0.06 |
  | XF10 DSCF8407 (planes) | not corrected in camera | +1.09 / −0.60 | 0.00 / +0.20 |
  | XF10 DSCF8462 (planes) | not corrected in camera | +1.32 / −0.94 | +0.08 / −0.03 |
  | GFX 50R GF45 fixture (planes) | (render −0.07 / −0.02) | +0.27 / +0.39 | −0.21 / +0.14 |

  The XF10's embedded previews are not CA-corrected by the camera, so they
  are no reference; their rows (and the GFX's) are measured on the RAW's
  own per-channel planes. The GFX and X-Pro2 fixture profiles move edges by
  under 0.5 px, within the measurement's noise. Pinned: the mosaic
  checksums of both fixtures under process 12, that only red and blue
  samples change, and render-core choosing the source from process 12 and
  the switch.
- **Cost.** Only at open (and when the switch is toggled on a V12 photo with
  a profile); nothing per tick, since the develop, stages and warp are
  unchanged. Opening the source costs +160 ms (X-Pro2, 24 MP), +174 ms
  (XF10, 24 MP) and +355 ms (GFX 50R, 51 MP) on the Mac Studio (M2 Ultra,
  8 threads, best of five, `ca_probe … time`). A full-size `pwl export`
  takes 1056 → 1221 ms (X-Pro2), 842 → 1044 ms (XF10) and
  1562 → 2013 ms (GFX) (median of five). `stage_bench` against main on the
  fixtures (two interleaved rounds): every tick (`drag_frame`,
  `warp_drag_frame`, `pan_frame`, `distortion_pan_frame`, sharpen,
  presence, vignetting) and `draft_render`/`zoom_render` within noise;
  `decode_warm` 69 → 230 ms (X-Pro2) and 93 → 451 ms (GFX); `export_full`
  +16 % and +25 %; `developed_thumbnail` 200 → 362 ms and 511 → 877 ms,
  since a thumbnail opens a corrected source too (kept exact; a cheaper
  thumbnail path is a possible follow-up). Files without a profile cost
  nothing.
- **Not done.** Axial chromatic aberration (purple fringing around
  highlights) is not lateral and not in the profile; Lens ▸ Defringe
  (#173) removes it separately, see
  [Defringe](#defringe-axial-chromatic-aberration-173). Clipped samples are moved like any others. The
  X-Trans gain is measured on one lens and body.

### Defringe: axial chromatic aberration (#173)

Lateral chromatic aberration is gone at the mosaic from process 12 (#167).
What is left on fast lenses wide open is axial: out-of-focus red and blue
(purple) or green rims a pixel or a few wide along high-contrast edges,
the same all over the frame, and in no profile. Lens ▸ Defringe removes
them with two colour controls, each an amount and a hue range. It is an
edit field (schema 18), not a process change.

- **Where.** A pre-pass of the spatial stage (`image_domain::DefringeKernel`,
  carried in `SpatialLook::defringe` and `SpatialKernel::defringe`), so it
  runs on scene-linear working RGB after the linear stage and before
  sharpening, Texture and Clarity, which then see the cleaned edges. Every
  consumer of the spatial stage gets it with no extra plumbing: the
  Develop view's planes and tiles, render-core's export and thumbnails.
  It needs a spatial stage, so process 6 or later. At amounts 0 the kernel
  is `OFF`: nothing runs, the stage key is unchanged and the output is
  bit-identical (pinned by the existing hashes and by tests on both twins).
- **Operator (clean-room).** For each pixel: `Y` (BT.709), `ℓ =
  log2(Y⁺ + 0.01)`, a hexcone hue membership in each range (a 10°
  smoothstep feather, wrapping round 360°) times a saturation gate
  (`smoothstep(0.03, 0.1, (max−min)/max)`), and the relative chroma
  `c = (rgb − Y) / (Y⁺ + 0.01)`. A square window of radius `r` (a tapered
  box, taps `clamp(R + 1 − t, 0, 1)`), the band, gathers separably (rows,
  then columns) its max and min `ℓ` and the weighted chroma of the pixels
  that are *not* fringe-coloured; a wider window of radius `2R` (at least
  2, at most 8, `MAX_PROTECT_RADIUS`) gathers the weighted fringe
  membership `M` (the larger of the two) and `M·|c|`. Both windows'
  weights are separable products, computed rather than summed. Then
  - the **edge gate** `smoothstep(1, 2.5, max ℓ − min ℓ)`: only within
    `r` of an edge of at least a stop, and fully past 2.5 stops;
  - the **object gate** `1 − smoothstep(0.35, 0.5, mean M) · (1 −
    smoothstep(1.25, 2, |c| / mean_M |c|))` over the wider window: a
    fringe is a thin band, a small share of it, while an object of the
    fringe colour fills about half of it at its rim and more inside, so
    objects keep their colour up to their edge (a colour checker's patches
    at Amount 20 keep their rims). The second factor lets a rim that is
    clearly more colourful than the in-range pixels around it on average
    (a purple fringe on a faintly purple frame) count as a fringe anyway;
  - the **target** is the local neutral: the non-fringe pixels' mean
    relative chroma (shrunk towards grey by a 5 % weight floor), limited
    to the pixel's own chroma norm, so Defringe never adds colour;
  - `out = rgb + a · (target · Y⁺ − (rgb − Y))` with
    `a = min(1, s_p m_p + s_g m_g) · edge · object` and `s = amount / 4`
    clamped to 1.

  Luminance is kept exactly (`target · Y⁺` and `rgb − Y` both have zero
  luminance), hue moves only towards the surroundings', and outputs stay
  non-negative. The band's radius `R = 0.5 + max amount / 4` developed
  pixels (so the band widens with the amount, up to 5.5), scaled by the
  level and capped at 6 (`MAX_BAND_RADIUS`); the kernel reads up to 8
  (`MAX_DEFRINGE_RADIUS`, the protection's window).
- **Object protection, revised in review.** The first version gated on
  the fraction of fringe-coloured pixels in the band itself (`0.7–0.95`),
  which greyed the outer two or three pixels of purple and green objects
  at high amounts (the colour checker's patches in the K10D fixture got a
  grey outline at 20, the X-Pro2 fixture's painted leaves lost colour at
  their edges). The wider window and lower gate keep those rims; on real
  fringes (backlit branches, a dark frame against a window) the removal
  is about the same at 10, and a fringe as wide as the band needs a
  higher amount than before (a 6-pixel rim: mostly at 10, fully at 20).
- **Levels, tiles and export.** Radii are in developed pixels and scale
  with the level like the spatial kernels, so Fit, 1:2 and 1:1 look alike
  (a coarse level's taps keep a minimum weight of 1/64). The pre-pass
  widens the stage's reach by its protection's radius: `SpatialKernel::full_reach()`
  is what render-core develops around regions and strips and what
  `develop_view.rs` uses, and `TILE_HALO` grew from 16 to 24 (const
  asserts keep `MAX_KERNEL_RADIUS + MAX_DEFRINGE_RADIUS + SAMPLE_REACH`
  within it), so a tile's core still equals the same rectangle of the
  whole level. The halo costs about 6 % more developed pixels per tile;
  core pixels are unchanged. render-core streams the pre-pass row by row
  (`DefringeRow`) into the spatial rows.
- **CPU and GPU.** `defringe.wgsl` mirrors `DefringeKernel` through an
  RGBA32F row pass (rows plus moments) and a column pass writing an f16
  plane that the spatial passes read. On f16 input they agree within
  2e-3 relative alone and 3e-3 through the whole stage (`tiled_gpu.rs`,
  levels 1, 1/2 and 1/4, wrapped ranges), and a 1:1 Develop view frame
  with Defringe 20/20 matches a CPU regional develop within one display
  code (`develop_view.rs`).
- **UI and commands.** Lens ▸ Defringe is a fourth group under Lens, a
  disclosure (`lens_defringe`, collapsed by default) with six compact
  rows; closed, it names the non-zero amounts ("Purple 5, Green 2", "(hue)"
  after a changed range) and so does the collapsed Lens heading.
  `develop.defringe` sets any of the six as one step (`reset` first
  restores the defaults); `develop.set` and `pwl --set` take the ids;
  `ui.inspect`'s `lens.defringe` reports availability, whether it applies,
  the values, the full-size radius and the summary.
- **Limits.** Hue ranges that take in most colours turn the object gate on
  almost everywhere, so they do little rather than greying the photo. A
  fringe wider than about a third of the protection's window (very soft,
  large-aperture bokeh rims) looks like an object and is only partly
  removed; so are thin purple or green objects (a wire, a twig), which
  look like fringes and lose colour near strong edges. There is no eyedropper or fringe-mask preview yet.
- **Measured** (with the revised protection; MacBook Air M2, load
  average 20–45, so upper bounds). `stage_bench` at 2560x1600, 30 ticks:
  a Defringe drag tick (`defringe_drag_frame`, Purple Amount changing
  with Green 8 on, the whole spatial stage re-run on every plane) has a
  median of 27 ms on the X-Pro2 at Fit (1:2, 24 planes per tick) and
  15 ms on the GFX 50R (binned k=4, one plane), against 15 ms and 9 ms
  for a sharpening tick (`sharpen_drag_frame`, the stage without the
  pre-pass) and 22 ms and 15 ms for a Clarity tick; no source or linear
  stage runs. Export with Purple 10 and Green 10: `export_defringe`
  develops in 3.28 s against 2.64 s (X-Pro2, 137 against 110 ns per
  pixel) and 6.88 s against 4.62 s (GFX, 135 against 90 ns per pixel),
  three exports each; whole `pwl render`s alternated three times cost
  0.7 s more on the X-Pro2 (3.2 → 3.9 s) and 1.1 s more on the GFX
  (4.4 → 5.4 s), about 20–30 ns per pixel. The CPU twin skips the
  column sums of pixels in neither range, as the shader does. At 0
  nothing runs.

### As-shot dynamic range (#174)

Fujifilm cameras have a dynamic range (DR) setting of 100 %, 200 % or
400 %, set by hand or chosen by DR Auto. At 200 % and 400 % the camera
exposes the RAW one or two stops below the metered exposure and its JPEG
engine lifts the picture back with a highlight-protecting curve. Until
process 8 we ignored it, so those photos rendered one or two stops dark.

- **Parsing (clean-room, bounded).** `raw_loader` reads three maker-note
  tags from the RAF's embedded JPEG: `DynamicRangeSetting` (0x1402, 0 Auto,
  1 Manual), `DevelopmentDynamicRange` (0x1403, the percentage set by
  hand) and `AutoDynamicRange` (0x140B, the percentage DR Auto chose), each
  a single SHORT. The path is RAF header → embedded JPEG → APP1 Exif (at
  most 32 segments, stopping at the scan) → IFD0 → Exif IFD → MakerNote
  ("FUJIFILM" plus a little-endian IFD offset relative to the note, at
  most 1024 entries); every offset and count is checked against the
  buffer, and any malformed, truncated or unexpected value reads as no
  setting. `CameraMetadata::dynamic_range` is an `AsShotDynamicRange
  {mode, development, auto}`; its `percent()` is the auto percentage under
  DR Auto and the manual one otherwise, and only 200 and 400 imply a
  baseline (1 or 2 stops). The tag numbers and names come from ExifTool's
  published tag table and black-box `exiftool` dumps of our own files;
  what they mean was derived from observation (below), not from any
  decoder's code. See the technology register.
- **What the values mean.** On 15 private photos (GFX 50R, X-Pro2 and XF10
  at DR 100 %, X-Pro2 DR Auto choosing 200 %, XF10 at DR 400 %), our
  process 7 render's mid-tones (camera JPEG luma 64–192) sat within 0.1
  stop of the camera's JPEG at 100 %, 1.4 display stops below it at 200 %
  and 2.2 at 400 % (the base curve's mid-tone slope is about 1.2), and +1
  or +2 EV brought each group to within a third of a stop. The cameras also
  record a minimum ISO of 400 (DR 200 %) and 800 (DR 400 %), consistent with
  one and two stops of headroom.
- **Process 8.** `DynamicRangeCompensation::for_process` is `AsShot` from
  V8 and `Off` before; `ProcessVersion::LATEST` was V8 (V9 since #172, which
  keeps the baseline). As in #84 and #168,
  new imports and full resets get V8; edited photos keep their process
  until **Photo ▸ Update to Current Process** (one undo step), and
  copy/paste never carries a process. The baseline is a
  `raw_loader::BaselineExposure`, applied in the develop right after the
  vignetting gain (whole frame, regions and binned draft blocks alike) and
  so before exposure, the tone controls, the spatial stage and the base
  curve. Auto white balance reads the mosaic, and the eyedropper samples
  the develop without the baseline, so neither changes. Every pixel is
  multiplied by `2^stops`, then the largest channel `m` above a knee
  `k = 0.35` (about a stop above mid grey) is compressed to
  `k + a·ln(1 + (m − k)/a)` with the channels scaled together, keeping hue
  and saturation; `a` is solved so that `2^stops`, the brightest level
  the sensor kept unclipped, lands at 0.9, just under the base curve's
  white. The curve has slope 1 at the knee, keeps rising (reconstructed
  highlights above the clip stay ordered), and below the knee the result
  is the exact gain. It is our own design, tuned on the photos above.
- **Byte-identity.** DR 100 % photos, PEFs and RAFs without the tags get no
  baseline, so their process 8 source is process 7's (the same source key,
  tiles and caches); every older process is unchanged and the pinned
  hashes did not move. Tests: the fixtures (both DR 100 %) render the same
  checksum under V7 and V8, and a test copy of the X-Pro2 fixture whose
  maker notes are rewritten to DR 200 % (`set_development_dynamic_range`)
  renders at V8 exactly `BaselineExposure::apply_pixel` of its V7 pixels;
  regions and binned levels match the whole frame; a paste between the DR
  100 % fixture and the DR 200 % copy keeps each file's own baseline.
- **Visibility.** A read-only note right-aligned in the Light heading
  (`develop.light.dynamic_range`, role text): "DR 200 %: +1 EV", "DR Auto
  400 %: +2 EV", or "DR 200 %: needs process 8" under an older process.
  Its accessible description and hover hint explain it ("The camera
  exposed this RAW 1 stop darker to keep its highlights …"). It takes no
  row of its own and shows while Light is collapsed (the panel is at its
  13" limit). We chose this over making Exposure's default and reset +1 or
  +2 EV: the baseline is the file's, so Exposure keeps meaning "relative
  to the camera's brightness" on every photo. A pasted +0.5 EV is +0.5 EV
  on a DR 100 % and a DR 400 % photo alike, Reset gives the camera's
  brightness, and the roll-off, which a plain Exposure gain would not
  get, stays tied to the metadata. `ui.inspect` reports `dynamic_range`:
  `setting` (`auto`, `manual`, `other:N`, or null), `development_percent`,
  `auto_percent`, `percent`, `baseline_ev` (what the setting implies),
  `applied` and `applied_ev` (what the photo's process applies), and the
  note's text and `description`. There is no command: it is not a control.
- **Results against the camera JPEGs** (1600 px renders; mid-tones are
  pixels the camera JPEG has at luma 64–192, as log₂ of our luma over
  the camera's, median per photo, then the median of the group; clipped is
  max channel ≥ 250, the group mean; "kept → clipped" is the share of
  pixels the camera kept at 200–245 that we clip; "upper" is the median
  luma difference where the camera has 192–245):

  | Group | Process 7 | Process 7 + plain +1/+2 EV | Process 8 |
  |---|---|---|---|
  | DR 100 % (6) | mid +0.03 st, clip 1.45 % (camera 1.98 %), kept → clipped 2.4 %, upper +12 | — | identical to process 7 |
  | DR 200 % (5) | mid −1.40 st (−41 codes), clip 8.57 % (camera 8.90 %), upper −18 | mid −0.28 st, clip 10.81 %, kept → clipped 17.0 %, upper +20 | mid −0.28 st (−9 codes), clip 9.12 %, kept → clipped 0.0 %, upper +15 |
  | DR 400 % (4) | mid −2.20 st (−67 codes), clip 0.71 % (camera 0.59 %), upper −72 | mid +0.04 st, clip 4.69 %, kept → clipped 29.0 %, upper +22 | mid +0.04 st (+2 codes), clip 1.25 %, kept → clipped 0.0 %, upper +14 |

  The DR 200 % photos are all X-Pro2s, which already sit 0.1–0.2 stop
  under the camera at DR 100 %, so the remaining −0.28 is that camera's
  offset, not the baseline. The knee and white were chosen on a grid
  (knee 0.25, 0.35, 0.5 × white 0.8–1.2) for the mid-tones, clipping
  close to the camera's and upper tones close to our DR 100 % renders.
- **Control demo.** No committed fixture was shot at DR 200 % or 400 %, so
  `cargo xtask control-demo` writes a copy of the X-Pro2 fixture with DR
  200 % in its maker notes beside a plain copy, both seeded at process 7
  in a third launch; it shows the note before and after Update to Current
  Process, checks `ui.inspect` and that the export brightens, and checks
  the DR 100 % copy exports byte-identically at process 7 and after the
  update. The copies are seeded with Sharpening Amount 0: the fixture is
  ISO 500, above the noise model's base ISO 100, where process 11 masks
  default sharpening (#176), a look change the comparison is not about.
- **Not done.** Newer bodies' D-Range Priority was not seen on the
  reviewed files and is not read; nor is any other maker's equivalent.
  The F-Log LUT inputs (#81) read the pixel after the baseline and its
  roll-off. Re-checked with Fujifilm's CLASSIC CHROME F-Log2 LUT against
  the camera's own Classic Chrome JPEGs: the group median of the mid-tone
  difference is DR 100 % −0.00 stop under both processes, DR 200 % −2.14
  under process 7 and −0.27 under process 8 (the X-Pro2's plain offset),
  and DR 400 % −3.67 and +0.06. `log_input_gain` was left unchanged; it
  still looks right once the baseline is applied.

### Spot removal (#131)

Spot removal heals or clones circular spots, typically sensor dust. It is
a **source-side stage**: it runs on the demosaiced planes after decode and
before white balance, tone, colour and the spatial stage, so every later
stage (and the histogram, export and thumbnails) sees the healed image.

**Coordinates.** A spot (`image_domain::Spot`) is kept in the *stored*
(sensor) frame: its centre and its source's centre are fractions of the
developed frame's width and height, its radius a fraction of the frame's
long side. Dust sits on the sensor, so this is where it is on every frame
of a shoot whatever the EXIF orientation, crop, straighten or warp; it is
also what paste and sync carry. Guides (#136) are kept as shot too, but in
the oriented frame of the photo they describe and never travel; spots do.
`Spot::on_level` maps a spot onto any level (the developed frame or a
binned or reduced plane) at that level's scale and origin, so the draft,
Fit, 1:1 tiles, export strips and thumbnails all heal the same place.

**Heal and clone.** Clone copies the source disc. Heal copies it and adds
a *membrane*, the harmonic function inside the disc whose boundary values
are the destination's surround minus the source's surround; the sum solves
Poisson's equation with the source's gradients inside and the
destination's values on the edge (Pérez, Gangnet and Blake, "Poisson Image
Editing", SIGGRAPH 2003; the membrane form is Farbman et al., "Coordinates
for Instant Image Cloning", SIGGRAPH 2009). On a disc the harmonic
interpolant has a closed form, the Poisson integral, so there is no
iterative (Jacobi or multigrid) solve: with `N = clamp(⌈2π(r + 1)⌉, 16,
256)` boundary samples `b_k` at `p_k` on the circle of radius `r + 1`,
`M(q) = Σ b_k / |p_k − q|² / Σ 1 / |p_k − q|²` (weights floored at
`1e-4`). Each `b_k` averages bilinear samples at `r + 0.5` and `r + 1.5`,
so a dust speck's own soft edge is not the boundary. It is per pixel and
independent, so the GPU (`spots.wgsl`) evaluates it in one pass and the
CPU twin (`image_domain::spots`) in one loop with the same samples in the
same order. Opacity is 1 inside `1 − feather` of the radius, falls to 0 at
the edge with a smoothstep, and is scaled by the spot's opacity. Every spot
reads the image as it was before any spot; patches blend in list order
(`spot_blend.wgsl`).

**Automatic source.** A spot placed without a source gets the candidate
with the least boundary mismatch (`image_domain::find_source`): 16
directions on rings at 2.2, 3 and 4 radii, starting to the right and
turning clockwise, kept only when their disc and surround are inside the
frame and clear of the spot; for a heal the mismatch is taken about its
mean (the membrane removes a constant offset), plus a penalty for texture
inside the candidate so neighbouring dust is not copied in. It searches,
as shot, the coarsest binned level on which the spot still spans 6 pixels
(`render_core::auto_source`), and ties keep the first candidate, so the
same spot on the same photo always finds the same source. While a click
is held the tool shows a provisional source at 2.2 radii (right, left,
down or up, whichever fits); the search runs on release.

**Develop view: only the affected tiles rerun.** The decoded planes
(`source` runs) are cached without spots. A spot change re-heals each
changed spot once per level (`runs.heals`), keyed by the spot's bits, the
level and the white balance (`viewport_renderer::tiled::spots`), and
re-blends only the planes or tiles whose `LinearKey.spots` hash changed,
i.e. those under a changed spot's old or new place (`runs.spots`); their
linear and spatial stages then rerun, and nothing else. A tile is drawn
only once the contexts of the spots over it are resident. `ui.inspect`
reports `render.stage_runs.{spots, heals}` beside the others, and the
`spot_drag_frame` bench measures a spot drag tick. Render-core
(`render_core::spots`) heals every spot once on the plane its strips read
and blends the patches into each strip before any later stage; export,
developed thumbnails and Library looks (#137) follow, and the CPU twin
matches the GPU within the spatial stage's parity tolerance.

**The tool.** Q (or Photo ▸ Spot Removal, `develop.spot.toggle`) opens
it (`apps/desktop/src/spots.rs`, overlay and toolbar `ui/spots.slint`); Q
or Return closes it keeping the spots and Esc (`develop.spot.cancel`)
undoes every step it made. One tool is open at a time: R from the spot
tool opens the crop tool and Q from the crop tool the spot tool, each
finishing the other. A click places a spot at the brush size, a drag
places and sizes it; a click on a spot selects it and shows its source
with a line to it, and either circle drags. Circles are the spots, so they
follow the zoom, but never draw smaller than 5 logical px; lines, labels
and the hit reach (4 px) keep their screen size (#147). Where circles
overlap at Fit the nearest centre wins. Backspace or Delete removes the
selected spot; H and C set Heal or Clone; `-` and `+` (or `=`) resize it
by 0.8 and 1.25, as do `[` and `]` where they need no modifier (on the
Danish layout they need Alt, so `-` and `+` are the keys there); the
toolbar's Size (log scale), Feather and Opacity sliders edit the selected
spot, or the brush new spots use when none is selected. Each operation is one undo step ("Add Spot", "Move
Spot", "Move Spot Source", "Resize Spot", "Spot Mode", "Spot Feather",
"Spot Opacity", "Remove Spot", "Reset Spot Removal"), a slider drag
previewing and committing on release; undo and redo keep the tool open.
The Before view shows the photo without spots. Reset All and the
section reset (`develop.spot.reset`) clear them.

*Visualise spots.* A (or the Visualise button, `develop.spot.visualise`)
replaces the photo with a grey edge view to find dust: each pixel's
luminance code against the mean of its 5 × 5 neighbourhood, times a gain
of `1 + t²/40` from the Threshold slider `t` (0…100), as grey. It is exact
integer arithmetic on the presented RGBA8 frame (`spot_visualise.wgsl`,
twin `apply_spot_visualise`), replaces the clipping overlay while on, and
is never exported, counted in the histogram or kept.

*Control channel.* `develop.spot.add` (`x`, `y`, optional `source_x`,
`source_y`, `radius`, `mode`, `feather`, `opacity`; without a source the
automatic one), `develop.spot.move` (`index`, `x`/`y` and/or
`source_x`/`source_y`), `develop.spot.remove`, `develop.spot.set`
(`mode`, `radius`, `feather`, `opacity` of `index` or the selected spot),
`develop.spot.select`, `develop.spot.resize` (`factor`),
`develop.spot.reset`, `develop.spot.visualise` (`enabled`, `threshold`),
`develop.spot.toggle`, `develop.spot.done` and `develop.spot.cancel` work
with the tool open or (the editing ones) closed. `ui.inspect` reports the
open photo's `spots` (stored-frame fractions plus `output`, where each
lands in the developed frame an export shows) and, while the tool is
open, `spot_tool` (`selected`, `dragging`, `brush`, `visualise`,
`on_screen` circles in physical viewport pixels).

### Final renders outside the viewport: render-core (#62)

`crates/render-core` is the one RAW + develop settings → output pixels path
for everything that is not the interactive viewport: `pwl render`, and JPEG
export from the CLI (`pwl export`) and the desktop app's File ▸ Export…
(#62). Its entry point is

```rust
render_core::render_with(path: &Path, request: &RenderRequest, control: &RenderControl)
    -> Result<Rendered, RenderError>
```

with `RenderRequest { edits: EditParameters, long_edge, crop, apply_orientation }`
(`RenderRequest::for_settings(&DevelopSettings)` validates stored settings
under their own process version) and `RenderControl { workers, cancel,
worker_start }`; `worker_start` runs first on each strip worker, which the
desktop export uses to put them at the macOS utility QoS class (threads do not
inherit it from the export thread).
It returns 8-bit sRGB, already oriented, at the requested size. The same
request always yields the same pixels, whatever the worker count.
`render_scaled_with` adds a `SourceScale`: `Binned` reads a binned level of
the mosaic instead of every developed pixel, for small renders such as
developed thumbnails (#108), and `render_source` renders an already decoded
`MosaicSource` (the photo open in Develop).

The render applies `EditParameters` through the same stage split as the
Develop view, `develop_pyramid::StageParams::from_edits`, and the same CPU
operators as the viewport reference:

| Stage | Shared operator | Where render-core applies it |
|---|---|---|
| Source (process: highlights, demosaic, lens vignetting) | `MosaicSource::for_process`, as `preview-service`'s develop service | Once per photo, then `develop_region` per 256-row strip |
| Source calibration (white balance, #59) | `MosaicSource::white_balance_multipliers` (`None` for As Shot) | Per strip through `develop_region_with` when not As Shot |
| Geometry (orientation; crop and straighten with #61) | `ExifOrientation` (with #61, `develop_pyramid::Framing`) | `OutputPlan::new`, the one place output geometry is resolved |
| Linear (3×3 matrix; identity today) | `viewport_renderer::linear_stage`, the CPU twin of `TiledCompositor::apply_linear` | Per output pixel after scene-linear resampling (a matrix commutes with averaging, as on the Develop view's resampled tiles) |
| Spatial (sharpening, chroma noise reduction; process 6) | `image_domain::SpatialKernel`, the CPU twin of `TiledCompositor::apply_spatial`, resampled to the output scale | Level renders: per output row after the linear stage, once every resampled row within the kernel's reach is in; a 1:1 render develops that reach around the region, so a 1:1 crop equals the same pixels of a full-size render. Straightened renders: at 1:1 on each developed strip (with the reach) before the bilinear resample |
| Final (exposure, black & white, tone controls, base tone curve, sRGB, LUT, Tone Curve, Colour Grading) | `viewport_renderer::final_pass_rgb8`, the per-pixel body of `render_reference` | Per output pixel, last |

A new setting therefore lands by extending `EditParameters`, assigning it a
stage in `StageParams::from_edits` and implementing its operator once in the
shared crate; the export, `pwl render`, the Develop view and the CPU reference
then all apply it. `crates/render-core/tests/render_core.rs` pins a 1:1
render to `render_reference` for every process version.

The develop streams: strips are developed in parallel, area-averaged in
scene-linear light into per-output-row accumulators, and each output row is
finished (linear stage, spatial stage, final pass, oriented placement) as soon
as every strip covering it, and with a spatial stage every row within the
kernel's reach, is in. No whole-frame floating-point RGB exists; a full-size GFX
50R (8256x6192) render peaks at about 0.9 GB RSS and takes about 5 s on an
8-core M2, against 1.6 GB and 16 s for the previous whole-frame CLI path.

`render_core::export` encodes that render and nothing else, so an export
equals `pwl render` for the same settings and size (pinned by
`crates/render-core/tests/export.rs`): `image`'s baseline JPEG encoder at
4:4:4 with the chosen quality (default 90), an sRGB IEC 61966-2-1 ICC profile
built in code by `moxcms`, and a project-written minimal EXIF block (camera,
lens, capture time, exposure; `Orientation` 1 because the pixels are
upright; never GPS or maker notes). Each file is written to a hidden
temporary file in the destination and renamed into place, so cancel or
failure leaves no partial file. `run_batch` exports photos one after another
with strips in parallel, reporting progress per photo and honouring an
overwrite policy (skip, number, overwrite). The desktop app runs it on one
background thread at the utility QoS class with at most half the cores (up to
four), and reads each photo's settings from the catalog; File ▸ Export…'s
choices are kept in `CATALOG_PATH.export-settings`. A full-size GFX 50R
export takes about 5.5 s and 1.0 GB peak RSS, 2048 px about 1.9 s.

**Names and paths (#298).** `render_core::export::naming` owns the file
name: `FilenameTemplate::new` parses a template once (tokens `{original}`,
`{date}`, `{YYYY}`, `{YY}`, `{MM}`, `{DD}`, `{hh}`, `{mm}`, `{ss}`,
`{folder}`, `{camera}`, `{profile}`; case-sensitive) and refuses anything
that could leave the destination: `..` or `.` parts, a leading `/`, empty
or hidden parts, `\`, `:`, control characters, unknown tokens, unbalanced
braces and parts over 255 bytes. `relative_path(source, &NamingFacts,
profile)` expands it into a `RelativePath` of normal components only;
token values go through `sanitise` (`/`, `\`, `:` and control characters
become `_`, an empty part `unknown`), so they never add a folder. Each
`ExportJob` carries its `NamingFacts` (the catalog's `capture_time` in
camera-local time with no zone conversion, else the file's mtime in local
time through `localtime_r`; the catalog's camera `model`), and
`ExportBatch.profile` names the profile. `run_batch` creates subfolders
under the destination as needed and applies the overwrite policy to the
full path. A batch never replaces or skips against its own output, even
under another name for the same file (`Trip/P.jpg` and `trip/P.jpg` on
case-insensitive APFS): it keeps each written file's device and inode and
numbers around a match. The CLI's `pwl export --name` takes the same
templates.

The desktop app's export profiles (`apps/desktop/src/export/profiles.rs`)
are app-wide: `Export Profiles.json` in the per-user data folder (next to
`Presets/`; `--presets-root` moves both), a versioned JSON file
(`{"version": 1, "profiles": [{"name", "folder", "size", "quality",
"template", "overwrite", "metadata", "strip_gps", "keywords", "sharpen"}]}`,
`size`
a long edge in pixels or `"original"`)
written atomically with sorted keys. Unknown keys and entries this version
cannot read are kept on save; a newer version or a file that does not parse
is used read-only and never written. The catalog's `.export-settings` gains
`template=` (an old `suffix=-web` reads as `{original}-web`, and a
template that is `{original}` plus plain text also writes `suffix=` for
older builds) and `profile=`, the profile the dialog last exported with. File ▸ Export with ▸ *profile*
(`export.with_profile`) reads the file again and finds the profile by
name, so a file edited since the menu was built never exports with
another profile; it exports at once when the profile's folder is ready
and opens the dialog otherwise; it never changes the remembered settings.

**Output sharpening (#300).** `render_core::export::sharpen` is the
export's output sharpening, set by `ExportOptions.sharpening`
(`OutputSharpening { target: SharpenFor::Off | Screen, level:
SharpenLevel::Low | Standard | High | Custom(SharpenParams) }`, default
off). It runs in `export_reserving` after `render_with` has produced the
final, resized, upright 8-bit sRGB frame and before metadata and JPEG
encoding, so it is in output pixels and output-referred. It is an unsharp
mask on Rec. 709 luma of the encoded values: a separable Gaussian of the
variance-matched taps of `image_domain::gaussian_taps(radius)` (clamped at
the image's edges), detail `D = Y − blur`, faded in between the threshold
`t` and `2t` (`(|D| − t) / t`, so noise and flat sky are left alone),
`Y + amount × D` held within the 3×3 neighbourhood's range ± 6 levels
(`OVERSHOOT_LEVELS`) against halos, and the same luma change added to R, G
and B, so colour is kept except for a slight desaturation where a channel
clips at 0 or 255. It runs in 128-row bands on the export's
strip workers (`run_strips`, honouring the cancel flag and the desktop's
lowered priority); each band reads `max(reach, 1)` rows of the unsharpened
frame above and below, so the pixels are the same for any band split or
worker count. It is a post-pass rather than part of the strip stream
because the strips are placed into the oriented frame by the photo's
orientation, so output rows are not produced in order; the cost is one
8-bit frame copy (12 MB at 2000 × 2000) and ~20–30 ms at a 2000 px long
edge. Off is exactly the unsharpened export. The levels are Low 40 %,
0.6 px, 2; Standard 70 %, 0.7 px, 2; High 110 %, 0.8 px, 2; Custom has
Amount 0–150 %, Radius 0.3–2.0 output pixels (in tenths) and Threshold
0–20 levels, kept as integers so options and files round-trip exactly.
Nothing about develop changes, so there is no process version change.
Profiles store it as `"sharpen": {"for": "screen", "level": "standard"}`,
Custom adding `"amount"`, `"radius"` and `"threshold"`; a profile without
it does not sharpen, and an unknown `for`, level, value or key inside
`sharpen` makes the entry unreadable, so it is kept as it is (`VERSION` stays 1). `.export-settings`
gains `sharpen=`, `sharpen_level=` and, for Custom, `sharpen_amount=`,
`sharpen_radius=` and `sharpen_threshold=` (an unknown level reads as
Standard). The dialog's line under the profile sums the chosen profile
up, e.g. "2000 px, JPEG 90, Sharpen for Screen (Standard)"; `ui.inspect`'s
`export` has `sharpen` and `profile_summary`, and `export.start` and the
profile commands take `sharpen`, `sharpen_level`, `sharpen_amount`,
`sharpen_radius` and `sharpen_threshold`. `pwl export` takes
`--output-sharpen off|low|standard|high` and
`--output-sharpen-amount/-radius/-threshold`.

### Developed thumbnails (#108)

The grid, Develop's filmstrip and the Develop and Compare stand-ins show
every develop edit of a photo: white balance, light, colour, geometry
(crop, straighten, perspective, distortion), Detail (sharpening, #127)
and the photo's process version, and later controls (black and white)
without extra work. Unedited photos keep the embedded-preview thumbnail.

- **Which look.** `library_index::shows_develop_edits` decides: a photo is
  *developed* when any adjustment other than geometry differs from the
  defaults. Unedited photos, photos reset to the defaults, an older
  process version alone and geometry-only edits keep the embedded thumbnail,
  framed by the decode workers (#87), which costs nothing to make and is
  byte for byte what it was. An offline photo, or one whose render fails,
  falls back to the framed embedded thumbnail.
- **No embedded preview (#291).** A photo the indexer read (Validated or
  Opens) whose file has no embedded preview it could use, such as Apple's
  ProRAW DNGs and the film scanners' LinearRaw DNGs, has no embedded
  thumbnail, so `library_index::develops_without_preview` makes it
  *developed* even unedited: `developed_look` gives its committed settings
  (geometry alone included, as there is no preview to frame) or the
  defaults. Nothing changes at index time: the tile asks for it when shown,
  like an edited photo's, through the two render threads below, and it is
  keyed by the render key, so a new process version (or camera profile)
  renders it again. Its offline preview (`WantedPreview`) is developed the
  same way, the pass moves its developed thumbnail to the durable store
  with the others and keeps it, and offline without a preview it stands in
  as the thumbnail (`OfflinePreviews::offline_thumbnail`). The tile says
  *Developing…* until it is rendered and *No preview* only when the render
  fails. Unsupported files only ever show an embedded preview (#282), and
  a photo with a thumbnail, embedded or Lightroom's, is never developed for
  want of one.
  - *Its last look.* With no embedded thumbnail to fall back on, a change
    of key (its settings, synced or edited away, a new process version or
    camera profile) would leave it blank while its volume is away. So the
    renderer records the key of each such photo's developed thumbnail it
    makes or reads (`ThumbnailStore::remember_developed`, a small file
    beside the thumbnails, in the durable store when there is one, as the
    render threads have no catalog connection), for photos on volumes that
    can be away (network and external ones, or one not known yet). The
    pass's step 1 deletes the records of photos that are gone or no longer
    need one. When the current key's file
    is missing, the decode worker sends the last one back with the miss and
    the tile shows it meanwhile; the Loupe's stand-in and Info's
    *Thumbnail only* use the same lookup (`ThumbnailStore::stored_developed`);
    and the pass's step 1 keeps the old durable file until the new one is
    made, deleting it then. It keeps it while the volume is online too:
    nothing renders the new look in the background, so a volume mounted for
    a moment would otherwise leave such photos blank once away again. The offline
    badge stays ◌ for such a photo unless it has develop edits (↻).
  - *Memory.* A developed thumbnail rendered from the file holds a decoded
    RAW, up to about a gigabyte for a very large scan's reduced read
    (#285). At most `FILE_RENDERS` (2) such renders run at once across the
    grid's renderer, Survey's tiles and the offline pass; a render from an
    already decoded source does not count. The offline pass is background
    work (`RenderPriority::Background`): it holds at most one of the two,
    and waits while a grid, filmstrip or Survey tile waits, so it never
    starves the tiles on screen; Survey's tiles are on screen
    (`RenderPriority::Interactive`). One stuck on a network volume that
    stopped answering still holds its permit until it gives up (#234). A job for the photo open in
    Develop or the Loupe waits (up to 5 s) for the mosaic Develop is
    decoding and renders from it, rather than decoding the file again.
- **Exact, not approximated.** A developed thumbnail is a real render
  through render-core: `library_index::render_developed` asks for a
  512 px long edge (`THUMBNAIL_LONG_EDGE`) with
  `render_core::SourceScale::Binned`, which reads the coarsest binned level
  of the mosaic (`MosaicSource::bin_region`) that still has a block per
  output pixel on each axis (a factor of 4 for the GFX 50R and the K10D, 6
  for the X-Pro2) and runs every later stage exactly as an export does,
  the spatial kernel at the level's scale as on the Develop view's draft.
  A new setting is therefore covered the moment the export covers it:
  a sharpen-only edit is developed (Detail is part of the adjustments and
  the render key) and changes the thumbnail's pixels, though at 512 px
  the spatial kernel runs at the binned level's scale, so the effect is
  much smaller than at 100 %. The
  source is the RAW file (decode included), or, for the photo open in
  Develop, Develop's retained mosaic (`DevelopView::mosaic`), so its
  thumbnail costs no second decode; a mosaic developed under another
  process is refused (`RenderError::SourceProcess`) and the file is decoded
  instead. A test pins the thumbnail to the exact `render_core::render` at
  512 px (a downscaled export) within JPEG tolerance: mean 0.10, max 0.53
  per channel on the K10D fixture with a strong edit, and the decoded-mosaic
  render to the file render, pixel for pixel. The embedded JPEG is not used
  as a source: it is the camera's look, not the photo's develop.
- **Cache.** Developed thumbnails are JPEGs (quality 85) in the thumbnail
  cache under `thumbnails/developed/ab/cd/KEY.jpg`, written atomically,
  keyed by `developed_key`: SHA-256 of the photo, its file fingerprint, the
  settings' render key (process version plus every adjustment, as stored)
  and `DEVELOPED_THUMBNAIL_VERSION`. A changed setting is a new key, so
  there is no invalidation step: undo, redo or Reset All go back to a key
  that is still on disk (or to the embedded look), and a changed file has a
  new fingerprint. Update to Current Process (#140) is a new key too, since
  the render key includes the process. A renderer change bumps the version.
  The catalog does not index them (its `preview_cache` keeps one row per photo and kind);
  the directory is trimmed to 512 MiB (`DEVELOPED_BUDGET_BYTES`, about
  10 000 thumbnails at 20–75 KB) on start and after every 64 writes, least
  recently used first (reading a thumbnail touches its mtime). Decoded
  images share the Library's LRU of Slint images (192 at least, three
  screens of tiles), keyed `developed:KEY`.
- **When.** The Library learns each photo's committed settings from the
  catalog when rows load and after its own paste, sync, undo, redo,
  Reset All and process update, and from Develop on every committed step of the open photo
  (with its mosaic). A photo whose look changes gets a render job at once;
  Develop's commits wait 300 ms (`DEVELOP_DEBOUNCE`) so a run of commits
  (a nudged slider, repeated undo) renders once. Live slider drags are not
  committed and do not render: the open photo shows Develop's live view.
  Opening a folder renders nothing in the background: a tile asks for its
  developed thumbnail when it is shown, from the cache first through the
  ordinary decode workers, and only when it is missing from the renderer.
- **Queue.** `apps/desktop/src/library/developed.rs` runs two render
  threads (one strip worker each) with one job per photo: a newer look
  replaces a queued job and cancels the render in flight; tiles on screen
  go first, newest first, at the user-initiated QoS class, and photos whose
  settings changed render even off screen at the utility class, so the grid
  is ready when scrolled; jobs only asked for by a tile are dropped once it
  scrolls away. Each finished thumbnail is the JPEG read back from the
  cache, so it looks the same after a relaunch.
- **No flicker.** A tile keeps the last image it showed until its new look
  is decoded or rendered: an edited photo never flashes unedited, an undone
  one never flashes blank. Only a photo that has shown nothing yet falls
  back to the framed embedded thumbnail while its developed one renders.
- **Stand-ins.** Develop's filmstrip uses the same images. For a developed
  photo, Develop and Compare use its developed thumbnail as the stand-in
  instead of the 2048 px embedded preview, which would show the photo
  unedited: it is softer until the first developed frame, but correct.
- **Export and Compare.** Compare's panes use the same thumbnails as
  stand-ins (`LibraryController::thumbnail`), and so will a Compare in the
  Library (#106). Export does not reuse
  them: an export is rendered at its own size from the RAW, and a
  thumbnail is never upscaled into one.
- **Cost** (release, 8-core M2 at a load average of 40–60;
  `developed_thumbnail` stage):
  one thumbnail takes 0.27 s on the K10D, 0.35 s on the X-Pro2 and 0.9 s
  on the GFX 50R wall time, mostly the decode and the binned develop
  (0.10 + 0.17, 0.14 + 0.19, 0.35 + 0.56 s). Pasting an edit onto 500
  photos returns in 17–21 ms and renders every thumbnail in about two
  minutes with the grid scrolling at a p95 of 8–10 ms per frame (software
  renderer); a relaunch reads them back with the same scroll cost as
  embedded thumbnails.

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
  a live preview (`PreferencesState.preview`). Only changed template lines
  are written, so better defaults reach everyone else. `ui.inspect`'s
  `info_overlay` reports the mode, lines, both sets and the values.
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
  every heading is collapsed). Collapsed headings are remembered with the
  panels (`develop.collapsed=` in `CATALOG_PATH.layout`) and listed by
  `ui.inspect` under `layout.collapsed`; the Presets section (#188) is a
  heading too (`presets`, under the histogram), and its closed preset
  groups are kept as `presets.collapsed=`. Undo and Redo sit in the panel's
  title bar, so they never scroll away, beside a small "Process N" label
  (`develop.process`; "Process 2 of 6" on an older process). A heading
  whose controls the photo's process does not run shows "Needs process N"
  and an Update button (`develop.update_process`, #140). The Light heading
  notes a Fujifilm photo's as-shot dynamic range on its right
  (`develop.light.dynamic_range`, #174). At 1440x891 every control fits
  above the filmstrip with all headings expanded (checked by
  `tab_and_shift_tab_hide_panels_per_view_and_are_remembered`); shorter
  windows scroll the panel.
- **Adding an action:** register a command in the group it belongs to
  (`commands/develop.rs`, `library.rs` or `output.rs`), add any keys to
  `KEYMAP`, and give its menu item `Commands.run`/`Commands.is-enabled`. Do
  not wire menu items or keys to other callbacks.

## Control channel (#30)

Scripts and agents drive the real desktop app, and see what it shows,
through an opt-in loopback channel (`apps/desktop/src/control/`). OS-level
screen capture and synthetic input are not used, and agent sessions on
macOS are not allowed them anyway.

- **Opt-in, loopback, token.** `--control DIR` or
  `PHOTO_WORKFLOW_CONTROL=DIR` starts it; nothing else does, and an app
  launched from its bundle refuses the flag and ignores the variable. It
  listens on an OS-chosen port on `127.0.0.1` only and writes
  `{port, token, pid, dir}` to `DIR/control.json` (mode 0600). Every
  request carries the 128-bit token. Screenshots are only written inside
  `DIR`, under plain file names. Each worktree or agent uses its own `DIR`
  (and `--catalog`), so parallel runs never share a port, a token or a
  catalog. `control.json` is removed when the app quits.
- **Protocol.** One JSON object per line each way:
  `{"id", "token", "method", "params"}` in, `{"id", "ok", "result"}` or
  `{"id", "ok": false, "error"}` out, in order per connection (at most
  four connections, 1 MiB per line). Requests run on the UI thread through
  `slint::invoke_from_event_loop`; methods that wait (settling, gestures)
  are advanced by a 16 ms timer, so the UI thread is never held for longer
  than one offscreen frame. Each request has a `timeout_ms` (default 30 s,
  at most 300 s), and its connection answers within that plus 5 s even if
  the UI thread is stuck.
- **Methods.** `control.methods`; `commands.list` and `commands.execute
  {id, params}`, the same registry the menus and keys use (#32);
  `ui.widgets {role?, contains?}`, every visible element with an
  accessibility role or an `accessible-id`, with role, label, value and
  rectangle in logical pixels, and `unlabelled`, the interactive elements
  on screen without a role or label (see below); `ui.click`, `ui.hover`, `ui.drag {id,
  dx, dy, release?}` (with `release: false` the button stays down until
  `ui.release {id, dx?, dy?}`, for a screenshot mid-drag) and
  `ui.scroll {id, dx, dy}` (a two-finger trackpad drag), Slint
  pointer events aimed at a widget by id; `ui.inspect`, the mode, open
  photo, control values, each pane's `views` (zoom, and centre as a
  fraction of the image), `motion {zoom_ease_ms, reduced}` (how long zooms
  glide, zero under Reduce Motion, #71), the `status` line of what shows
  (the Library's, e.g. "3 photos" or "No folder open", until a photo is in
  Develop), Library state (with the active photo's culling in the `cull.*`
  commands' words, the `shown` count, the `filter` in `library.filter`'s
  words and the Library's `status`), the comparison (its sides, active
  side, link, whether the candidate shows a frame and, if it failed,
  `candidate_unavailable {error, reason}`), the crop tool while open
  (`crop {preset, straighten, changed, ruler, ruler_drawing, guided, view}`,
  with `view {zoom, fit, viewport, fit_rect, fit_rect_on_screen,
  photo_on_screen}`: the fitted bounds in tool pixels and, like the photo
  as turned, on screen in physical viewport pixels (#142), and `guided`
  `{active, guides [{axis, start, end}] in oriented pixels, selected,
  solved {vertical, horizontal, residual_degrees, consistent, clamped},
  status, warning, perspective_vertical, perspective_horizontal,
  straighten}`), export state, render status
  (`idle`/`decoding`/`composing`/`draft`/`settled`/`failed`, with the
  banner's `reason` on failure), GPU adapter,
  stage timings, queue depths, caches, the frame pool, CPU fallback and
  readbacks, frame times and window visibility; `ui.settle`; and
  `ui.screenshot {name?, settle?}`; `window.resize {width, height}`
  (logical px; macOS may shrink it to fit the screen); and `app.quit`.
  `ui.inspect`'s `layout` is the view (`library`, `compare`, `develop`),
  which of its panels show (`header`, `side_panel`, `filmstrip`,
  `all_hidden`) and `panes`: for each pane the view has (`side`,
  `filmstrip`), its `size` as shown, its `default` (the minimum) and the
  window's `max`, and the filmstrip's `thumbnail` size, all in logical px
  (#160). `ui.layout {pane?, size?}` sets a pane's size as its splitter
  does (`view.pane_size`) and returns that `layout`; `ui.click {count: 2}`
  double-clicks.
  `ui.inspect`'s `lightroom` is the Lightroom import dialog (its counts by
  label, including `Lightroom previews`, the roots, fields and `notes`),
  and `reference` the Lightroom reference (#185): `available`, `shown`,
  `visible`, `status` (`off`, `loading`, `shown`, `none`, `failed`),
  `photo`, `chip`, `message`, the session's `extracted` and `from_cache`
  counts, and while one shows its `source` (`extracted` or `cache`),
  `width`, `height`, `byte_size`, `level`, `quality`, `color_profile`,
  `orientation` (Lightroom's code), `preview` (uuid-digest), `catalog`,
  `extract_ms` and `load_ms`, or the `reason` there is none
  (`not_linked`, `no_previews_folder`, `not_rendered`, `file_missing`,
  `unreadable`).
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
  | Develop | `develop.viewport`, `slider.<setting id>` (e.g. `slider.light.exposure`), `reset.<setting id>` (the label: double-click resets), `develop.section.<heading>` (e.g. `develop.section.light`: a button whose `expanded` says whether its controls show), `develop.white_balance.mode`, `develop.white_balance.pick`, `develop.undo`, `develop.redo`, `diagnostics.toggle`; the zoom bar is `button:Fit`, `button:1:2`, `button:100%` |
  | Filmstrip | `filmstrip` (the list), `filmstrip.<n>` (as `grid.<n>`) |
  | Splitters | `splitter.side` (Develop panel width), `splitter.filmstrip` (filmstrip height; also in Compare) |
  | Crop tool | `crop.aspect.<label>` (lower case: `crop.aspect.original`, `crop.aspect.1:1`, `crop.aspect.free`, saved `crop.aspect.12:5`), `crop.aspect.<label>.remove`, `crop.orientation`, `crop.ratio`, `crop.save`, `slider.crop.straighten`, `crop.reset`, `crop.ruler` (the Ruler button), `crop.ruler.canvas` (the ruler's drawing surface, while on), `crop.guided` (the Guided button), `crop.guided.canvas` (the guides' drawing surface, while on; its value counts the guides), `crop.guided.status` (the solved values or what is wrong), `crop.rotate.left`, `crop.rotate.right`, `crop.flip`, `crop.cancel`, `crop.done` |
  | Spot tool | `spot.canvas` (the drawing surface: an image whose value counts the spots), `spot.mode.heal`, `spot.mode.clone` (checkable), `slider.spot.size`, `slider.spot.feather`, `slider.spot.opacity`, `spot.visualise` (checkable), `slider.spot.threshold`, `spot.delete`, `spot.reset`, `spot.cancel`, `spot.done` |
  | Export | `export.choose_folder`, `export.size`, `export.long_edge`, `export.quality`, `export.template`, `export.profile`, `export.profile_name`, `export.profile.save`, `export.profile.update`, `export.profile.rename`, `export.profile.delete`, `export.profile.confirm`, `export.profile.cancel`, `export.profile.summary`, `export.policy`, `export.sharpen`, `export.sharpen_level` (choices `export.sharpen.<n>`, `export.sharpen_level.<n>`), for Custom `slider.export.sharpen_amount`, `slider.export.sharpen_radius`, `slider.export.sharpen_threshold`, `export.close`, `export.start`; the status strip's `export.cancel` or `export.dismiss` |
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
  (`apps/desktop/src/ui_check.rs`) fails on any of these in the Library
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

`cargo xtask control-demo [--folder PATH] [--keep-open] [--debug]` walks
through v0.1 as a person would. It launches the app built with the `demo`
profile (optimised, with debug assertions and overflow checks, #312; the
debug build with `--debug`) on links to the five
validated fixtures of `fixtures/raw` (or `PATH`, which is only read) with a fresh catalog and channel directory under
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
   `develop.lut.import`, checks `ui.inspect` (`lut`, `luts`), the undo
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
6. with two or more photos, returns to the grid and compares the first
   photo with the next (`library.compare`, the Library's Compare view,
   #106): picks the candidate (`compare.switch {"side": "right"}`,
   `compare.pick`) and swaps (`compare.swap`) with linked panes, then picks
   after an unlinked swap and relinking, each time waiting for both sides
   to show, and saves `06-compare.png` (#103); then opens the active side
   in Develop (`compare.develop`), compares again from there, and clicks
   the header's Done (`compare.done`), which ends in the grid with the pair
   selected;
7. leaves Develop's panes at 400 px and 160 px with `ui.layout`, quits,
   launches the app again on the same catalog and checks that Develop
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

## The style lab (#260)

The Develop UI overhaul (#158) chooses its component styles from a
gallery. Thomas picks each from screenshots. `apps/style-lab` (binary
`pwl-style-lab`, run through `cargo xtask style-lab`) draws candidate
variants A, B and C side by side, A always being today's look:

- font;
- sliders;
- buttons;
- focus;
- icons;
- section rhythm;
- the std widgets in Black & White's row;
- motion.

It draws them with Slint from the app's own `theme.slint`, with real
labels, ranges, defaults and value formats from the control registry
(`develop_settings::CONTROLS`) and a typical edit's values (Exposure +0.35,
Temp 5600 K, …).

- **The app's components, untouched.** The lab imported the app's
  components of the time for the A columns, and draws its candidates in
  components of its own (`LabSlider`, `LabButton`, `LabSwitch`,
  `LabSectionHeading`). It never changes the app's UI. Its tokens are
  `Palette.lab-*` and `Metrics.lab-*` properties, plus a `Motion` global of
  easings, in `theme.slint`, which the app does not read until a variant
  is rolled out (the rollout renames them to roles; see *The component
  family*). So the theme stays the one place colours live. Once a variant
  is rolled out, its card draws the app's own component, so the lab and
  the app cannot drift.
- **Export.** By default the lab:
  - measures the motion variants;
  - exports every page in Graphite and Warm at the 13" (1440×891) and 27"
    (2560×1440) window sizes, at 2× as on a Retina screen, with a contact
    sheet per theme and size;
  - records the motion variants as mp4.

  Everything goes into `target/style-lab`. The PNGs come from Slint's
  software renderer on a mock clock, headless, as the desktop app's UI
  checks are drawn. `--run` opens the same pages as a live window on the
  app's renderer (femtovg on wgpu, `slint_render_bridge::select_wgpu_backend`):
  - keys 1–8 choose a page;
  - T switches the theme;
  - S saves the window's frame, the GPU renderer's, as `live-<page>.png`.

  Every control on every page works there.
- **Every state.** Each candidate is shown in each state that applies to
  it: default, changed, hover, pressed, focused, disabled, on. The lab
  components take `show-hover`, `show-pressed` and `show-focus` inputs to
  force a state for the screenshots. Today's buttons have no such inputs,
  so they show at rest, checked and disabled only.
- **Feel.** Motion is a variant axis like the others: A instant (today), B
  quick eases, C smooth (B with a smoothed knob). The Motion page holds
  presets and switches for each part. In the lab, a variant can add:
  - Shift fine adjustment: a tenth of the speed, re-anchored when Shift
    changes, so the knob never jumps;
  - two-finger scroll-to-adjust over the slider or over its value, with a
    400 ms latch while the panel itself scrolls;
  - keyboard-only focus rings, which appear after Tab or an arrow key,
    never on a click.

  `pwl-style-lab measure` drives a headless Develop bench (`LabBench`) at
  120 Hz. It drags Exposure in two sweeps over 40 % of its track and back
  in a second, then collapses and expands Colour. It records:
  - the CPU time to dispatch each move and repaint what changed;
  - how far, and how long, the knob trails the pointer;
  - how soon it rests after the pointer stops;
  - how long a section takes to settle.

  The results go to `feel.md` and `feel.json` and onto the Motion page.
  They compare the variants with one another; they are not the GPU
  renderer's frame times. `record` scripts the same bench at 60 fps and
  pipes it to ffmpeg (`PWL_FFMPEG` overrides the path) as one mp4 per
  variant: a drag, a Shift-drag, scroll over the slider and over its value,
  and Colour collapsed and expanded, with the pointer drawn in.
- **Assets.** Inter 4.1 (OFL-1.1) is in `assets/fonts/inter`. Beside it is
  "Inter Num", a copy with Inter's tabular figures mapped in, because Slint
  cannot switch on OpenType features. 32 Phosphor 2.1.1 icons (MIT) are in
  `assets/icons/phosphor`, regular and light. The lab's build script turns
  each SVG into a Slint `Path`. Both READMEs record provenance and checksums.
  The desktop app has embedded the fonts and, with more icons, the Phosphor
  set since #264.

Findings for the rollout:

- **`animate` cannot smooth a drag.** An animated binding restarts from
  where it stands whenever its value changes. While a drag changes it every
  frame, it never moves: a smoothed knob animated that way stays put until
  the pointer stops (measured: 48 px behind at the end of a sweep). The lab
  steps the knob with a `Timer` instead, an exponential follower with a
  50 ms time constant (`Metrics.lab-motion-knob`, stepped every
  `lab-motion-knob-step`). It trails a 192 px/s drag by about 7 px (34 ms)
  and rests about 150 ms after the pointer stops.
- **Flickable keeps trackpad scrolls.** For a two-finger gesture,
  Flickable intercepts the scroll before its children see it. A slider
  inside the panel's Flickable can therefore never adjust on scroll. The
  lab's panel scrolls in a scroller of its own, `LabScroller`: sliders take
  the scroll they want, and the rest bubbles to the panel. Scroll-to-adjust
  in the app needs the same.
- **An `animate` duration must not read a local property.** Slint 1.17's
  compiler panics (`remove_unused.rs`) when such a duration's animated
  property folds to a constant, as a disabled button's background does.
  Durations read `LabState` globals only.
- **The software renderer does not rotate or scale.** `transform-rotation`
  on a Path (a turning caret) is ignored, so the lab's caret cross-fades
  from down to right instead. Soft buttons' (C) slight shrink under a press
  shows only in the live lab.
- **Wider figures need a wider value column.** Inter's figures are wider
  than Helvetica's: "+0.35 EV" needs a 60 px value column at 12 px and
  66 px at 13 px, where today's column is 50 px.
- **The std widgets ignore the theme.** Their Fluent accent is an `out`
  property, so the theme cannot reach it. Only the colour scheme can be set.

## The component family (#264)

#264 rolls the style lab's picks out into the desktop app. PR 1 is the
foundations: the font, the type scale, motion, the focus ring, the button
family and the std widgets. PR 2 is sliders B and sections B in the
Develop panel. PR 3 is icons B, Phosphor Regular.

**Tokens.** Everything is a role in `theme.slint`; no other file holds a
colour.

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
  section, and `motion-caret` (120 ms, `ease-caret`) turns its caret.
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
- *Sections.* `section-heading-height` (26 px), `heading-tracking`
  (0.6 px of letter spacing on the capitals), `section-gap` (6 px, whose
  last pixel is the hairline) and `caret-size` (12 px). A group's
  sub-heading (Vignetting Correction, Grain, Detail) is
  `group-heading-height` (19 px), as are the crop and mask panels'
  headings, which never fold.
- *Icons.* `icon-size` (16 px) in panels, toolbars and compact buttons,
  `icon-size-large` (20 px) in regular buttons, `icon-size-small` (12 px)
  for a check, a small remove button and a badge; `caret-size`,
  `chevron-size`, `star-size` and `dropdown-check-width` are 12 px. An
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
  at build time by `apps/desktop/build/icons.rs` from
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
  side), drawn as two-stop segments. A row's value is `Palette.muted` at
  its default and `Palette.text` once changed. The focus ring sits on the
  knob.
- `section.slint` holds sections B: `SectionHeading` (tracked capitals and
  a `Caret` that turns), `SectionRule` (the gap and its hairline) and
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

The app Settings window's Appearance section has Larger Text, `appearance.larger_text`
(`{"enabled": bool}`, toggling without it), saved as
`appearance.text=larger` in the app-wide preferences file, and reported as
`appearance.larger_text` in `ui.inspect`.

**App preferences (#171).** `preferences.rs` owns the separate, sectioned
`SettingsWindow` (`ui/preferences.slint`), opened by `app.settings` / Cmd-,.
Appearance, Larger Text and At Launch keep their existing command IDs.
They save immediately using `develop_settings::files::write_atomically`
with `Flush::Durable`, to `preferences` in `presets::user_data_dir()`
(macOS: `~/Library/Application Support/Photo Workflow Lab`). The file has
a `preferences=1` header and `appearance=graphite|warm`,
`appearance.text=normal|larger`, `launch=reopen|import` lines. Only a missing
file triggers migration from the current catalog's `.layout`; a malformed
file is left intact and reports a visible warning while using defaults.
Unknown `key=value` lines survive writes. Unknown values of known keys
use that key's default and retain their original line until the user
explicitly changes that field. Versions newer than 1 are read as far as
possible, but all preference writes are refused with a visible warning.
Layout parsing ignores legacy preference lines and no longer writes them.
Tests isolate preferences per temporary workspace; the control demo uses
`PHOTO_WORKFLOW_PREFERENCES` to avoid the user's preferences.

Slint 1.17 has no native application-menu role. A macOS menu-change observer
adds an app-owned Settings item to its generated app menu after each rebuild,
dispatching `app.settings` with Cmd-,. It hides Slint's fallback submenu,
but never moves or removes muda-owned items (muda still tears them down
when rebuilding). Other backends keep the
Slint application menu. Former Settings photo-edit items are consolidated
into the existing Photo menu; Before / After belongs to View.
`ui.inspect.settings` reports the window; `ui.widgets` and `ui.screenshot`
accept `window: "settings"` to inspect or capture it.
The `settings` control-demo step sends the native Cmd-, key equivalent,
including after Crop's menu changes force rebuilds, and checks one open
request per key equivalent.

## Stage benchmarks (#29)

`cargo xtask bench` times each stage of the pipeline separately on the
public fixtures (`fixtures/raw`: the 51 MP GFX 50R RAF, the X-Pro2 X-Trans
RAF and the K10D PEF). It appends one JSON line per stage and input to a
history file and compares the run with a baseline. It is not part of `cargo
test`. After the release build (about 2.5 minutes the first time) a run takes
about 80 s on the M2.

```
cargo xtask bench [--strict] [--baseline REV|FILE] [--save-baseline]
                  [--no-record] [--repeats N] [--threshold PCT] [--input RAW]...
```

Two release programs do the measuring, and xtask runs both:

- the ignored desktop test `ui_check::stage_bench_ui_tick`, for the UI
  tick (environment `PWL_BENCH_INPUTS`, `PWL_BENCH_REPEATS`, `PWL_BENCH_OUT`);
- `cargo run --release -p preview-service --example stage_bench --
  [--repeats N] [--viewport WxH] <raw>...` for everything else, at a
  2560x1600 viewport with the latest process version.

Each prints one JSON object per stage. The times are medians of the
repeats (default 5), with the minimum and maximum next to them, so a busy
machine moves the median less than the mean. CPU time is the process's
user plus system time (`getrusage`) over all threads; wall time is
`Instant`. CPU time is the better signal on a shared machine: other
processes stretch wall time but take little CPU time from the measured
process.

| Stage | Unit | What is timed |
|---|---|---|
| `ui_tick` | move | One slider-drag pointer move on the Develop exposure slider (120 moves per drag): Slint event dispatch, the live control value and the bindings, with no `DevelopController`, so no pixels are rendered |
| `decode_cold` | decode | RAW decode plus `MosaicSource` preparation (what the Develop view's open thread does) in a fresh child process, so no allocator or page cache warm-up from earlier decodes in the process |
| `decode_warm` | decode | The same decode, in process, after one unmeasured decode |
| `draft_render` | render | From the decoded source being ready to the first composed frame of a freshly opened view (the binned draft) |
| `settled_render` | render | From that first frame to Fit being settled |
| `zoom_render` | render | Switching the same fresh view to 100 % (`ZoomPreset::Full`) until it is settled; those tiles were never developed before |
| `drag_frame` | tick | One white balance change, `compose` and `wait_idle` at Fit, as in a drag (30 ticks, each a new temperature) |
| `warp_drag_frame` | tick | One Vertical and Distortion change (both new each tick), re-frame, `compose` and `wait_idle` at Fit (#121); `detail.stage_runs` counts source, linear and spatial runs during the ticks, which stay 0 because geometry is in no stage key |
| `pan_frame`, `distortion_pan_frame` | tick | One 48 px drag pan at 100 % (right ten ticks, then back), `compose` at draft quality and `wait_idle`, with the lens profile's correction off and on (#92); `detail.lens` says whether the second composed through the profile (the RAFs from process 7; never the K10D, where both are the same work) and `detail.tiles` counts tiles developed during the ticks |
| `sharpen_drag_frame` | tick | One sharpening change (a new Amount each tick, Masking 30 so the edge mask runs), `compose` and `wait_idle` at Fit (#127); `detail.stage_runs` counts the spatial re-runs (one per drawn plane or tile each tick) and shows source and linear at 0 |
| `histogram_frame` | tick | One exposure change (a new value each tick), `compose`, the GPU histogram and waiting for its counts at Fit (#144); `detail.plain_ms` is the median of the same ticks without the histogram and `detail.overlay_ms` with the clipping overlay too; `detail.stage_runs` (source, linear, spatial) and `detail.readbacks` stay 0 |
| `presence_drag_frame` | tick | One Clarity change with Texture 30 on (a new Clarity each tick), `compose` and `wait_idle` at Fit (#128); both bands run in the spatial stage, Clarity against the draft's low-res base, so `detail.stage_runs` counts spatial re-runs and shows source and linear at 0 |
| `spot_drag_frame` | tick | One spot drag tick at Fit (#131): a healed spot of radius 0.01 steps along a short track, its source fixed, and the view settles; `detail.stage_runs` counts spot blends (`spots`, only the planes or tiles under the spot's old and new place), healed patches (`heals`) and those tiles' linear and spatial re-runs, and shows source (RAW decode) at 0 |
| `lut_strength_drag_frame` | tick | One LUT Strength change at Fit (#81): a generated 33-point LUT on the F-Log2 input (the costliest), a new strength each tick, `compose` and `wait_idle`; `detail.plain_ms` and `detail.lut_ms` are medians of exposure ticks without and with the LUT, and `detail.stage_runs` (source, linear, spatial) stays 0 |
| `vignetting_drag_frame` | tick | One Lens ▸ Vignetting Amount change at Fit (#189; Hardness 30, Roundness 60, a −40 post-crop vignette with Highlights 50 on), a new amount each tick, `compose` and `wait_idle`; `detail.plain_ms` and `detail.vignetted_ms` are medians of exposure ticks without and with both vignettes, and `detail.stage_runs` (source, linear, spatial) stays 0 |
| `gpu_readback` | frame | Reading one composed frame back to the CPU (`read_frame`; the compose is not timed), 30 frames |
| `export_full` | export | A full-size quality-90 JPEG export with `render_core::export::export_jpeg` (3 exports at most); the detail splits decode, develop and encode |
| `developed_thumbnail` | thumbnail | One Library thumbnail of an edited photo as its renderer makes it (#108): decode and a 512 px `SourceScale::Binned` render on one strip worker, with a white balance, exposure and saturation −100 edit (JPEG encoding, about 1 ms, is not timed); the detail gives the size, the bin factor (`source_factor`) and the decode and develop split |

Two stages can legitimately be near zero, and that is correct app behaviour.
On the GFX the first frame is already the settled Fit plane, so
`settled_render` is about 0.4 ms. On the K10D Fit is already 1:1, so
`zoom_render` has nothing new to develop.

Each settled and 100 % render uses a freshly opened view, so no tile is
cached. As a guard, the runner detects a stall (Settled, nothing pending,
tiles missing, no progress for 1 s), stops the sample at the last progress
and records `stalled` and `missing_tiles` in the record's `detail`. Before
#115 was fixed, a white balance change on a settled view stalled like
this (see *Durable Develop view*).

xtask adds these fields to every record:

- `schema`;
- `run`, the UTC start time, which also identifies the run;
- `git_rev` and `git_dirty` (changes under `bench/` don't count);
- the input path relative to the repository;
- `machine`: OS and version, architecture, model, CPU, cores, memory and GPU
  adapter. It has no host name.

Each record also carries the load average when the stage started.

**History and baseline.** Every run is appended to `bench/history.jsonl`,
which is gitignored:

- results only compare on the same machine;
- many parallel branches appending to one tracked file would conflict on
  every merge;
- the history is kept outside `target/`, so it survives a clean.

`bench/baseline.jsonl` is tracked, and `--save-baseline` replaces it with the
current run. It is the reference that reviewers and other machines see, and
it should be refreshed in the same PR whenever a change intentionally moves a
stage.

The comparison uses, in this order:

1. `--baseline FILE`: the latest record per stage and input in that JSONL
   file;
2. `--baseline REV`: this machine's latest clean run at that revision in the
   history. It falls back to a run with uncommitted changes and says so;
3. the committed baseline, if it was measured on this machine;
4. this machine's previous run;
5. the committed baseline from another machine, for information.

The report shows CPU and wall time against the baseline for every stage and
input. It warns when the load average exceeded the core count. A baseline
from another machine (different CPU, cores, memory, GPU or architecture) is
also warned about: slower stages are marked `slower` but not counted, so
`--strict` doesn't fail on hardware differences. A stage is a regression when three things hold:

- its median CPU time is more than 20 % (`--threshold`) slower;
- it is more than 0.1 ms slower;
- even its fastest sample is slower than the baseline's median.

The last condition stops a single slow outlier from being flagged when there
are few samples on a busy machine. Heavy load inflates every sample, CPU time
included (shared caches, memory bandwidth, clocks). So a slower stage that
started at a 1-minute load average over 2 per core is marked `slower (busy)`
and not counted; run it again on a quieter machine. Wall time decides only when either side
has no CPU time. A stage that is faster by the same rules (its slowest sample
beating the baseline) is reported as `faster`. Regressions are listed at the end; `--strict` turns them
into a failing exit status.

The committed baseline (M2, 8 cores, 16 GB, release, load average
3–8), median CPU ms / wall ms:

| Stage | GFX 50R | X-Pro2 | K10D |
|---|---|---|---|
| `ui_tick` | 0.14 / 0.14 | 0.14 / 0.14 | 0.14 / 0.14 |
| `decode_cold` | 1285 / 239 | 722 / 113 | 97 / 97 |
| `decode_warm` | 1239 / 219 | 697 / 97 | 67 / 67 |
| `draft_render` | 455 / 87 | 1019 / 133 | 212 / 30 |
| `settled_render` | 0.34 / 3.1 | 9718 / 1294 | 524 / 112 |
| `zoom_render` | 646 / 112 | 4279 / 609 | 0.32 / 3.2 |
| `drag_frame` | 0.18 / 3.1 | 0.29 / 6.2 | 0.34 / 6.2 |
| `gpu_readback` | 2.3 / 3.3 | 2.5 / 3.4 | 2.1 / 3.1 |
| `export_full` | 17803 / 2880 | 20352 / 3043 | 3130 / 710 |

`developed_thumbnail` is not in the committed baseline yet; on the same M2
at a load average of about 60 it measured 2190 / 917 (GFX 50R), 1128 / 352
(X-Pro2) and 263 / 266 (K10D).

A `drag_frame` uses 3 or 6 ms of wall time (it varies between runs, in
steps, as if it waited for a whole display frame) but only 0.2–0.3 ms of CPU
time; the rest is waiting for the GPU. The K10D's work can move between
`draft_render` and `settled_render` from run to run (−23 % and +23 % in
consecutive runs), so compare their sum.

## Processing-stage contract

A transformation should clearly define:

- accepted input domain
- produced output domain
- parameter types and valid ranges
- whether it changes image dimensions
- neighboring pixels required
- deterministic behavior
- CPU reference behavior
- GPU behavior, when available
- numerical tolerance
- benchmark scenarios

Examples of explicit domains might include:

- sensor mosaic
- normalized camera RGB
- scene-linear working RGB
- display-referred RGB
- encoded output RGB

These should not all be represented as interchangeable arrays of floating-point values.

The implemented working RGB boundary is downstream of sensor decode, scaling,
demosaic/interpolation, white balance (as shot, or the photo's custom white
balance), and camera calibration. Preserving
that developed range is not equivalent to retaining untouched sensor mosaic
samples; earlier stages can still lose or transform information.

## Preview scheduling

Every edit state should have a monotonically increasing revision.

A developed result may only replace the current cached display when:

- it belongs to the current stable asset and selection generation
- it belongs to the currently open process-local image
- its revision matches the current edit revision
- its request sequence exactly matches the newest request

A typical interaction might be:

1. Revision 40 is displayed.
2. A slider creates revision 41.
3. A low-resolution revision 41 result is requested.
4. Another slider movement creates revision 42.
5. Revision 41 work is cancelled or ignored.
6. A low-resolution revision 42 result is displayed.
7. A full viewport-quality revision 42 result replaces it.

## Initial modularity versus plugins

The first implementation should use ordinary Rust crates linked into the application.

This provides:

- focused packages
- independent testing
- optional features
- multiple implementations
- clear ownership
- relatively simple debugging

Runtime-loaded third-party plugins should wait until the processing interfaces are stable. Possible future approaches include:

- versioned C ABI
- WebAssembly components
- isolated plugin processes using IPC
- a carefully selected ABI-stability framework

Designing for composition now is useful. Committing to an external plugin ABI now is premature.

### RAW decoder replacement policy

Project-owned RAW interfaces should permit replaceable decoder backends selected
at compile time. Candidates must be evaluated through shared fixture,
capability, performance, output-quality, malformed-input, provenance, and
licensing evidence. The initial application should ship one default engine
rather than a runtime decoder plugin system or multiple simultaneously active
engines. A second backend is justified as comparison or replacement evidence,
not as permanent breadth by default.

This keeps decoder ownership and legal/native boundaries replaceable without
premature ABI design, duplicated camera support, ambiguous output selection, or
the operational cost of maintaining several active engines.

## Agentic development rules

Each agent task should be small enough to describe with:

- exact scope
- affected crates
- inputs and outputs
- invariants
- acceptance tests
- benchmark expectations
- commands that must pass

Proposed repository rules:

1. UI packages may not decode or transform images.
2. Processing packages may not depend on Slint.
3. New processing behavior requires reference tests.
4. GPU stages require comparison with a CPU reference.
5. Every processing job must support cancellation or safe obsolescence.
6. Every result must carry its source image and edit revision.
7. Unsafe Rust is restricted to documented adapter boundaries.
8. Bug fixes require regression tests.
9. Performance-sensitive changes require benchmark evidence (`cargo xtask
   bench`, #29, compared with the committed baseline).
10. Dependencies and test fixtures require license and provenance review.
11. Desktop user actions are registered commands (#32); menus and keys
    dispatch through the registry, never directly.
12. Agents check UI work on the real app through the control channel
    (#30, `cargo xtask control-demo`), not OS screen capture or input.

## Testing layers

- unit tests for individual transformations
- property tests for mathematical invariants
- golden-image tests for complete pipeline cases
- CPU-versus-GPU comparisons
- malformed-input fuzzing
- catalog migration tests
- cache correctness tests
- scheduling and cancellation tests
- screenshot-based UI tests (headless Slint tests, and in-process screenshots of
  the real app through the control channel)
- cross-platform integration tests
- performance regression benchmarks (`cargo xtask bench`, outside `cargo test`)

The test corpus and reference behavior should become the durable specification for agent-written implementation work.
