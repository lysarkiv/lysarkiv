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
| 6 | Default detail in a keyed spatial stage (`image_domain::SpatialLook::for_process`), between the linear stage and the final pass: light luminance sharpening (unsharp masking of `log2(Y + floor)` with a soft noise threshold and a halo limit, scaling whole pixels so hue is kept) and edge-aware chroma noise reduction (a joint bilateral average of `rgb − Y` guided by log luminance, so luminance is untouched and colour does not bleed across edges) whose radius grows with the capture ISO. Kernels are defined in developed pixels and resampled to each level with variance-matched taps; see [Spatial stage](spatial-stage-process.md#spatial-stage-process-6-55). The develop and the final pass are process 5's (#55) |
| 7 | Lens distortion correction from the RAF's embedded Fujifilm profile (`image_domain::LensDistortion`, from `raw_loader::DistortionCorrection::Embedded`): framing warps the developed frame by the lens's own radial distortion while the photo's `profile_corrections` is on (the default), in the same `Warp` as perspective and the manual Distortion slider, scaled so the corrected frame just fills the canvas as the camera's JPEG does. The develop, spatial stage and final pass are process 6's; with profile corrections off, or for files without a usable profile (non-Fujifilm, flat or implausible profiles), the output is process 6's bit for bit. See [Lens profile corrections](lens-profile-corrections.md#lens-profile-corrections-92) (#92) |
| 8 | As-shot dynamic range (`raw_loader::DynamicRangeCompensation::AsShot`): Fujifilm RAFs shot at DR 200 % or 400 % (by hand or DR Auto) were exposed one or two stops darker to protect highlights; the develop puts that back as a scene-linear baseline gain of 2^1 or 2^2 after the vignetting gain, followed by a hue-preserving highlight roll-off so the protected highlights are not clipped again by the base curve. The spatial stage, final pass and framing are process 7's; DR 100 % photos, other files and RAFs without the tags develop exactly as in process 7. No slider moves: the baseline is the file's. See [As-shot dynamic range](as-shot-dynamic-range.md#as-shot-dynamic-range-174) (#174) |
| 9 | Presence detail (`SpatialLook::BASE_V9`, #172 and #152): the spatial stage's coarse band (Texture's σ 4 blur and its window's second moment) runs in its own passes on half-resolution cells; Texture's band is gated by its window's variance against the capture's noise model (Texture ▸ Threshold); Clarity compares a Lee adaptive signal, not the σ 4 blur, with its base (no dark ghost beside thin lines), and its base's cells scale with Clarity ▸ Size. Without Texture and Clarity the stage is process 6's bit for bit; the source (with #174's dynamic range baseline) and framing are process 8's. See [Presence detail](presence-detail-process.md#presence-detail-process-9-172-152) |
| 10 | Manual lens vignetting removal (#189): Lens ▸ Vignetting's Amount, Midpoint, Hardness, Roundness and centre offset become a scene-linear radial gain in the developed (stored, sensor) frame before exposure, on top of process 5's embedded Fujifilm profile gain where there is one. Position-only, applied in the final pass at each pixel's stored point, so no stage re-runs for it and regions and binned levels stay exact. At Amount 0 (the default) process 10 renders process 9's bytes exactly; source, linear, spatial and framing are process 9's. See [Vignetting](vignetting-process.md#vignetting-process-10-189) |
| 11 | Noise-aware sharpening (`SpatialLook::BASE_V11`, #176): above base ISO the sharpening's edge mask turns on by itself, centred on twice the luminance noise the ISO adds to base ISO's (#172's noise model, `0.015 · √(2^stops − 1)` stops, lowered as `√level_scale` on coarser levels), so flat areas are not sharpened while edges are; Masking takes over where it asks for more. On the ISO 100 fixtures with the model's noise added, default sharpening lifts flat-area noise at most ×1.03 at ISO 400–3200 (process 10: ×1.19–1.62) and keeps 99–100 % of the edges' sharpening. At base ISO (100) or below, and for files without an ISO, process 11 renders process 10's bytes exactly; source, linear, final pass and framing are process 10's. See [Noise-aware sharpening](noise-aware-sharpening-process.md#noise-aware-sharpening-process-11-176) |
| 12 | Lateral chromatic aberration from the RAF's embedded Fujifilm profile (`raw_loader::ChromaticCorrection::Embedded`, #167): while the photo's Profile corrections is on, red and blue sensor samples are moved onto green's magnification by the lens's recorded per-channel radial scale, on the CFA mosaic before demosaicing (all of it on Bayer, `X_TRANS_GAIN` = 0.65 of it on X-Trans, as measured). The corrected mosaic replaces the decoded one, so every develop, region, tile and binned level reads the same samples. Profile corrections off, or a file without a usable profile (non-Fujifilm, manual lenses' zero profiles, implausible values), renders process 11's bytes exactly; linear, spatial, final pass and framing are process 11's. See [Lateral chromatic aberration](lateral-chromatic-aberration-process.md#lateral-chromatic-aberration-process-12-167) |
| 13 | Hue-preserving highlight reconstruction (`raw_loader::HighlightMode::ReconstructHue`, #213): a channel in the highlight roll-off moves towards a floor its unclipped neighbours imply (green: the geometric mean `√(r·b)` of red and blue; red and blue: the smaller of the other two) and only on to the neutral brightest channel as the other two channels clip too, instead of straight to the brightest channel. A bright sky whose green clipped before its blue stays blue instead of turning cyan when Exposure or Highlights are lowered (DSCF1753: 177° → 212°, clear sky 212°); fully clipped pixels are still neutral, and pixels with no channel above 0.9 of the white level develop bit for bit as in process 12, whose lateral chromatic aberration correction it keeps. See [Hue-preserving highlight reconstruction](hue-preserving-highlight-reconstruction-process.md#hue-preserving-highlight-reconstruction-process-13-213) |
| 14 | DNG rendering for LinearRaw DNGs (`ProcessVersion::applies_dng_rendering`, #284): Apple ProRAW's `ProfileGainTableMap` (local tone mapping, `raw_loader::GainTableMapping::Embedded`) scales each pixel after the lens vignetting gain, with `BaselineExposure` then a plain gain as in the DNG SDK; and, when the photo has no profile chosen, the DNG's embedded camera profile (matrices, HueSatMap, LookTable and `ProfileToneCurve` in place of the base curve) binds like a DCP. On local iPhone 13 Pro ProRAWs the render tracks Apple's embedded preview (luminance correlation 0.993–0.998 and mean within ±0.1 EV on 8 of 9; process 13: 0.915–0.988, +0.30 to +0.66 EV). Every CFA file, a JPEG XL-compressed frame (#290) and a LinearRaw DNG with neither a map nor an embedded tone curve render process 13's bytes exactly. See [DNG rendering](dng-rendering-process.md#dng-rendering-process-14-284) |
| 15 | Scene-linear JPEG XL ProRAW (`raw_loader::JpegXlDecoding::Linear`, #290): a LinearRaw DNG whose tiles are JPEG XL (iPhone 14 Pro and later) is decoded a second time from its XYB samples straight to scene-linear RGB (the opsin inverse scaled by `255 / intensity_target`, then one matrix to the header's primaries), instead of rawler/jxl-oxide's Rec. 2408 tone map to 255 nits, which left mid-tones about 2 EV bright; and, the frame now being linear, process 14's gain map and embedded profile bind for it too. On the CC0 iPhone 15 Pro the render matches Core Image (luminance correlation 0.9995, +0.00 EV; process 14: 0.970, −0.06 EV) and Apple's preview as Core Image does (0.9987, −0.12 EV). Every other file renders process 14's bytes exactly, except that a lossless (non-XYB) JPEG XL frame, whose samples do not change, now takes the gain map and profile too. See [Scene-linear JPEG XL](scene-linear-jpeg-xl-process.md#scene-linear-jpeg-xl-process-15-290) |
| 16 | CRW ISO (`raw_loader::MakerNoteIso::Fallback`, #288): a Canon CRW, whose EXIF rawler cannot read, is denoised by the ISO its CIFF `ShotInfo` records (the one Info shows) rather than as base ISO, so chroma noise reduction, process 11's automatic edge mask, Texture's noise gate and a user-set sharpening Masking follow its ISO as for every other camera. On 10D CRWs flat-area chroma noise falls 22 % at ISO 200 and 32–62 % at ISO 800–1600. A CRW at ISO 100 and every other file render process 15's bytes exactly. See [CRW ISO](crw-iso-process.md#crw-iso-process-16-288) |
| 17 | Noise reduction (`ProcessVersion::has_noise_reduction_controls`, #321): Detail ▸ Noise Reduction's six controls render. Luminance is a 7×7 joint bilateral pre-pass of the spatial stage, in units of the ISO noise model (`image_domain::LuminanceNoiseReduction`); Colour, Colour Detail and Smoothness reshape process 6's chroma noise reduction. `TILE_HALO` is 28. At the defaults (Luminance 0, Colour 25, Colour Detail 50, Smoothness 50) every factor is exactly 1, so process 17 renders process 16's bytes; processes 6–16 ignore the controls. See [Noise reduction](noise-reduction.md#noise-reduction-process-17-321) |

Process **18** replaces Fujifilm DR-only compensation with the file's combined
exposure bias on calibrated bodies, brightening high ISO; it never darkens.
Other bodies fall back to DR, and processes 1-17 are unchanged. See
[Fujifilm exposure bias](fujifilm-exposure-bias.md).

Process **19** develops raw files with both of the camera's colour
matrices (`raw_loader::CameraColour::DualIlluminant`), as the DNG
specification, chapter 6, describes and as a DCP camera profile already did:
the XYZ-to-camera matrix is interpolated between the two calibration
illuminants (usually Standard A and D65) by inverse colour temperature of
the white balance, and the camera-to-working matrix is rebuilt for each
white balance with a Bradford adaptation to D50
(`image_domain::CameraCalibrations`). Process 18 and earlier keep the D65
matrix with a von Kries scaling in camera space, which shifted hues under
tungsten light by up to about 13 degrees (skin and cyan on an X-T3
simulation; 0 degrees with two matrices). Daylight shots change very little.
Temperature and tint read through the same interpolated matrix. A camera
with one matrix develops with it as before, apart from the white balance
being applied through XYZ. Processes 1-18 are unchanged.

Process 19 also keeps colours outside the gamut until the display encode
(`image_domain::ToneCurve::BASE_V19`, whose `signed` flag the stages read).
Before, the tone controls, Calibration, the Colour Mixer and Black & White
each clipped negative channels to 0, and the base curve and the display
encode clipped each channel to the display range, which shifts the hue of
strong colours. Under process 19:

- The tone controls, Calibration, the Colour Mixer and Black & White keep
  negative channels (only the f16 limit of 65504 remains). Their maths
  works on luminance and carries the colour difference, so a pixel whose
  channels stay non-negative renders as under process 18. Two controls can
  now push colours outside the gamut where they used to stop at 0: a
  Saturation or Vibrance boost, and Calibration (which no longer pulls
  negatives towards grey). Both keep the OkLab hue a colour has at the
  gamut's edge. A straight line from grey in linear RGB bends in hue once
  a channel goes below 0 (Saturation +50 turned a deep orange poppy from
  63 to 78 degrees, towards yellow), so a Saturation or Vibrance boost
  follows that line only up to the edge (smallest channel 0) and from there
  scales OkLab chroma at the edge's lightness and hue
  (`saturate_signed` in image-domain's `colour_mixer.rs` and in
  `display.wgsl`). Calibration turns its result back in OkLab hue by the
  hue it gained beyond the edge, which is the hue process 18's pull
  towards grey gives (`keep_hue_signed`).
  Results that stay inside the gamut are unchanged from process 18.
- The base curve tones a pixel with a negative channel by its in-gamut
  neighbour at the same luminance and applies the same slope to all three
  channels, so the colour difference survives.
- A camera profile's own tone curve (a DCP's or a DNG's
  `ProfileToneCurve`) keeps the range and the hue too
  (`ProfileStage::tone_signed`, `profile_tone_signed` in `profile.wgsl`).
  Inside ProPhoto's 0 to 1 it is Adobe's `RGBTone` as before (the curve on
  the largest and smallest ProPhoto channel, the middle one mapped in
  between), so profiles still match Adobe there. Only colours outside that
  range are handled differently: above 1 the curve continues with its end
  slope instead of clipping, and a pixel with a negative ProPhoto channel
  is toned by its neighbour towards grey at the same luminance whose
  smallest channel is 0, as the base curve does, so the sign survives. The
  result is not clipped back into working RGB.
- Without a film look, the display encode rolls chroma softly into the output gamut (sRGB or
  Display P3) in OkLab at the same lightness and hue
  (`image_domain::compress_display_gamut`, `compress_gamut` in
  `display.wgsl`). Colours below 0.95 of the gamut edge's chroma are
  unchanged; above it a soft knee reaches the edge. The GPU final pass
  compresses into the output space its `ComposeView::output` names, as
  the CPU export does, so a GPU render in Display P3 matches a P3 export.
  The Develop view itself draws sRGB.
- A film look reads the signed colour instead of colour clipped to
  non-negative (`before_film_at`, film mode 1 in `tiled.wgsl`).

Up to process 18 a camera profile's own tone curve still clips each
channel.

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
| Film look (#478) | After the tone and colour controls and before the LUT, every process; the film's input is clipped to non-negative up to process 18 and keeps negative channels from process 19. It replaces the process's base curve (`BASE_V4` from process 4, none in 1–3) and the camera profile's look table and tone curve. No film look is an exact no-op, so no process; the look pins its own film model version. See [Film look](film-look.md#film-look-the-edit-model-478) |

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
[Lens profile corrections](lens-profile-corrections.md#lens-profile-corrections-92). The develop stays
unwarped (demosaicing a warped mosaic would break the CFA pattern), so no
source, linear or spatial stage key changes and process 7 develops exactly
like process 6.

#### Look stability (#199)

How much a new process may change how photos look depends on the
project's stage.

- **Until alpha (now).** A process may change the look when that makes the
  rendering better. It stays opt-in per photo through **Update to Current
  Process**.
- **From alpha on:**
  - **Neutral at defaults.** A new process renders photos that use none of
    its new controls identically to the previous process: byte-identical
    where possible, otherwise with a mean ΔE00 below 0.5 and a maximum
    below 2 for each photo on the reference set. Process 10
    at Amount 0 rendering process 9's bytes is the model.
  - **New looks are opt-in.** Improvements that change the look become new
    controls, or new defaults for new imports only, never silent changes
    for existing photos.
  - **No silent changes.** Effects outside the process (LUT handling, the
    final pass, the vignette) may not silently change how existing
    settings render. When their meaning changes, the settings schema
    migrates old values to the old behaviour.
    Develop section switches (#383, settings schema 28) leave the process
    alone: old edits load with every section on, and an off section
    renders with that section's defaults under the photo's own process.
  - **Before/after preview.** Update to Current Process shows the same saved
    edits under both processes and lists changes that apply to the photo.
    A selection of several photos gets a count instead. Cancel leaves the
    edits and history alone; Update records one undo step.

Run the look-drift report on the proposed code for any PR that bumps the
process. Pass the old and new process numbers, for example:

```sh
cargo run --release --locked -p xtask -- look-drift 17 18 > look-drift.json
```

The report compares full-size 8-bit sRGB renders from the CPU export path,
before JPEG encoding. It uses the K10D, X-Pro2 and GFX 50R fixtures and the
SHA-256-pinned XF10 from the RAW corpus, plus a modified copy of the
X-Pro2 (below). Each photo is rendered at defaults
and with the same typical edits under both processes: exposure +0.5 EV,
contrast +15, highlights −25, shadows +20, saturation +10 and vignette −15.
The report gives byte equality, mean and maximum CIEDE2000 (ΔE00), and
whether both limits are met, for each photo and recipe. Different image
sizes are an error, not resized for comparison.

There is also a temporary copy of the X-Pro2 fixture with its RAW exposure
bias set to −2.72 EV, as in the exposure-bias demo. This exercises V18's
brightening with a +2 EV correction. The unmodified RAFs select DR 100%
and do not trigger that correction. Zero drift on those files shows only
that those captures stayed unchanged; it does not mean V18 is neutral.
A third recipe, `film`, is the typical edits plus a film look (#478):
Portra 400 on Portra Endura through Arctic 2026 from starter pack 1.0.0.
The recipe stays pinned by hash even though starter pack 1.1.0 uses
Athanor 2027 for new looks. Its row's `film_not_rendered` says why the film
stage did not run (no film stage in the build, or the data not installed), or
is `null` when it did. The report finds the film data in the folder that
`FILM_PACKS` names (#479), for example the starter pack downloaded with
`gh release download starter-1.0.0 -R lysarkiv/film-profiles -D
packs/starter-1.0.0`. Without it the row renders like `typical` and says
so.

The set covers Bayer and X-Trans RAWs and these three edit recipes. It
does not cover every process change or setting: for example, it has no
LinearRaw DNG for the ProRAW changes or Canon CRW for the ISO change.

JSON goes to stdout and progress goes to stderr, so verify-on-studio can
save the report or read its numbers. Being outside the limits is reported
but does not fail the command; a missing input or render error does.
Both processes run in the same checkout. This measures what happens when
a photo is updated, not whether an old process changed between revisions.
Use `--only K10D` or `--only 'X-Pro2 (synthetic bias)'` for a smaller run.
The XF10 uses the [RAW corpus cache](../development.md) and its download sources;
use `--offline` to require the cached copy. No archive is opened or
rendered images saved.
