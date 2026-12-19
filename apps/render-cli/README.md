# render-cli (`pwl render`, `pwl export`, `pwl presets import`)

A headless render of one RAW through the app's develop path, for window-free
verification, reproducible bug reports and behavioural render tests (#31),
and a headless JPEG export (#62). Both are
[`crates/render-core`](../../crates/render-core), the one RAW + develop
settings → output pixels path the desktop app's File ▸ Export… also uses;
this crate adds argument parsing and PNG output.

The app bundle ships it as `Photo Workflow Lab.app/Contents/MacOS/pwl`;
the app's **Help ▸ Command Line Tool…** shows the path and links it into
`~/.local/bin` (#255). `pwl --help` lists the commands and
`pwl <command> --help` a command's options.

```sh
cargo run --release --locked -p photo-workflow-render-cli -- render \
    fixtures/raw/fujifilm-x-pro2-iso500-compressed.raf \
    --set exposure=0.5 --size 2048 -o /tmp/x-pro2.png --timings
cargo run --release --locked -p photo-workflow-render-cli -- render \
    fixtures/raw/pentax-k10d-iso100.pef --crop 1200,800,512,512 -o /tmp/k10d-1to1.png
cargo run --release --locked -p photo-workflow-render-cli -- render \
    fixtures/raw/fujifilm-gfx-50r-iso100-compressed.raf \
    --frame 0.1,0.1,0.6,0.8 --straighten 4 --rotate 90 --size 1600 -o /tmp/gfx-framed.png
```

| Option | Meaning |
|---|---|
| `--preset FILE` | Apply a preset first, as the app's Apply Preset does at 100 %: a PWL preset (`.json`) or a Lightroom or Camera Raw develop preset (`.lrtemplate`, `.xmp`, converted as `pwl presets import` converts it, #175; the format read from the content, #255). Only the values it holds change; later options override them. Repeatable, applied in order |
| `--set KEY=VALUE` | Develop-control override through the `develop-settings` registry (`exposure` or `light.exposure`, `temperature`, `tint`, and every other registry control, e.g. `sharpen_amount`, `detail.sharpen_masking`, `clarity`, `lens.vignetting`, `lens.defringe_purple_amount` or `effects.vignette`). Out-of-range values are rejected, not clamped. Setting `temperature` or `tint` makes the white balance Custom (set both; the other keeps its stored value). Repeatable |
| `--white-balance M` | `as_shot` (default), `auto`, `daylight`, `cloudy`, `shade`, `tungsten`, `fluorescent` or `flash` |
| `--set color_mixer.*`, `calibration.*` | The Colour Mixer (#249): `color_mixer.<band>_hue`, `_saturation` and `_luminance` for the eight bands `red`, `orange`, `yellow`, `green`, `aqua`, `blue`, `purple` and `magenta` (−100…100; off while the photo is black & white), and Calibration: `calibration.red_hue`, `red_saturation`, the same for `green` and `blue`, and `calibration.shadows_tint` (−100…100, + is magenta). E.g. `--set color_mixer.blue_saturation=-20 --set calibration.blue_saturation=30` |
| `--black-white F` | Black & white (#130) with filter `F`: `neutral`, `red`, `orange`, `yellow`, `green` or `blue`; `off` is colour (the default). `--set black_white.blue=-40` (any of the eight `black_white.*` hues, −100…100) adjusts the mix and turns black & white on |
| `--vignette-style S` | The post-crop vignette's style (#197): `exposure` (the default) changes the exposure of the frame's edges in scene-linear light, before the tone controls, the curve and the LUT, ±2 EV at `--set effects.vignette=±100` and ±4 EV at ±200 (#204); brightening rolls off below white, so it adds no clipping, and `effects.vignette_highlights` spares highlights from darkening. `paint` is #189's vignette, painted over the finished (display-referred) picture; settings saved before #197 with a vignette use it |
| `--grain A[,S[,R]]` | Film grain (#265): Amount, and optionally Size and Roughness (left out, they keep their values: 25 and 50 by default), each 0…100 as in Lightroom (`--set effects.grain_amount=…` and `effects.grain_size`, `effects.grain_roughness` set them one at a time). The grain is luminance noise on the finished picture, strongest in the mid-tones, fixed to the photo (seeded by the RAW's content) in full-resolution pixels: a 1:1 render shows the export's grain, a smaller `--size` a finer, weaker version of it. `0` turns it off |
| `--curve C=X:Y,…` | A Tone Curve point curve (#248) for channel `C`: `rgb` (the master curve, on all three channels), `red`, `green` or `blue`, its points as input:output pairs in 0…255 as Lightroom shows them, e.g. `--curve rgb=0:0,34:40,125:125,255:255`; `C=off` straightens it. Repeatable. `--set tone_curve.shadows=-20` (and `highlights`, `lights`, `darks`, −100…100; the full id, since `shadows` alone is Light's) shapes the parametric curve |
| `--curve-splits S,M,H` | The parametric curve's three splits in percent (default `25,50,75`; increasing, 5…95, at least 5 apart) |
| `--grade R=H,S[,L]` | A Colour Grading range (#267): `R` is `shadows`, `midtones`, `highlights` or `global`; `H` the hue in degrees (0…360), `S` the saturation (0…100) and `L` the luminance (−100…100, default 0), e.g. `--grade shadows=210,25 --grade highlights=45,15`. Repeatable. `--set color_grading.blending=…` (0…100, default 50) and `--set color_grading.balance=…` (−100…100) shape how the ranges meet; every `color_grading.*` control is also a `--set` key |
| `--lut PATH` | Apply a `.cube` 3D LUT (#81), read from `PATH` (not imported into a catalog), at full strength, its input guessed from the file name (`F-Log2` or `F-Log` in it, else `display`); `off` is none (the default). `--set lut.strength=40` (0…100, after `--lut`) blends it in |
| `--lut-input I` | What the LUT expects: `display` (sRGB / Rec. 709 values after the tone curve), `f_log` or `f_log2` (Fujifilm F-Log/F-Log2 in F-Gamut from the scene, instead of the tone curve; see [LUTs](../../docs/tech/luts.md#luts-81)) |
| `--process N` | Develop as process version `N` (default: the latest) |
| `--size N` | Fit the image, or the crop, inside `N` pixels on its long edge. Never upscales |
| `--frame X,Y,W,H` | The crop setting (#61): fractions of the oriented frame (after the EXIF orientation, `--rotate` and `--flip`). Without it, a RAF shot at an in-camera aspect (1:1 on a GFX) is cropped to that aspect, as in the app |
| `--full-frame` | The crop setting as the whole frame, ignoring any in-camera aspect crop |
| `--straighten DEG` | Straighten clockwise by `DEG` (within ±45); the crop shrinks about its centre to stay inside the photo |
| `--rotate DEG` | Rotate clockwise by 0, 90, 180 or 270 after the EXIF orientation |
| `--flip` | Mirror left to right after `--rotate` |
| `--no-lens-profile` | Leave the lens profile corrections off. From process 7 a RAF whose maker notes embed a distortion profile is corrected with it (#92): the image is warped and scaled to just fill the frame, as the camera's own JPEG is, so the output size and crop stay the same. From process 12 (the default, the latest) its lateral chromatic aberration profile also moves red and blue onto green before demosaicing (#167). Files without a profile (the K10D PEF) are unaffected |
| `--crop X,Y,W,H` | Render only this pixel rectangle of the full-resolution framed image (after orientation and the settings above), 1:1 unless `--size` is smaller |
| `--no-orient` | Render the stored developed frame as decoded: no EXIF orientation, framing settings or in-camera crop; `--crop` is then in developed-frame coordinates |
| `--workers N` | Strip workers (default: every core); the pixels never depend on it |
| `--timings` | Print camera, orientation, frame and output sizes, and decode, develop (wall), display (summed CPU) and encode times to stderr |

Exit status is 0 on success, 2 for usage errors and 1 for decode or render
failures.

## Export

```sh
cargo run --release --locked -p photo-workflow-render-cli -- export \
    fixtures/raw/*.raf fixtures/raw/*.pef -d /tmp/pwl-export \
    --size 2048 --quality 90 --name '{original}-web' --timings
```

`pwl export` writes each input as an 8-bit sRGB baseline JPEG (4:4:4) with an
embedded sRGB IEC 61966-2-1 ICC profile, rendered upright, with exactly the
pixels `pwl render` produces for the same settings and size. By default,
the JPEG includes camera, lens, capture time, exposure and GPS as Exif;
the file's descriptive metadata (an `.xmp` sidecar over embedded values)
as XMP and IPTC-IIM; and rating, label and keyword paths as XMP.
Camera and lens serial numbers, maker notes and thumbnails are never
copied. Each file is written to a hidden temporary file in the destination
and renamed into place, so a failed or cancelled export leaves nothing
behind.

Output sharpening (`--output-sharpen`) is an unsharp mask on the luminance
of the finished 8-bit sRGB pixels, so colour is kept (except a slight
desaturation where a channel clips at 0 or 255): a Gaussian blur
of the given radius in output pixels, detail fainter than the threshold faded
out (so noise and clear sky are left alone), and halos held to 6 levels past
each pixel's 3×3 neighbours. It runs on the strip workers in bands with
overlapping rows and gives the same pixels on any worker count; without it
the file is exactly the unsharpened export. `--timings` adds `sharpen_ms`.

| Option | Meaning |
|---|---|
| `-d`, `--dest FOLDER` | Destination folder, created if missing |
| `--size N` or `original` | Fit inside `N` pixels on the long edge, or every developed pixel (default) |
| `--quality Q` | JPEG quality 1–100 (default 90) |
| `--name TEMPLATE` | File name without `.jpg`, with `/` for subfolders of the destination, made as needed (#298). Tokens: `{original}` (the input's name; the default is `{original}`), `{date}` (`YYYYMMDD`), `{YYYY}` `{YY}` `{MM}` `{DD}` `{hh}` `{mm}` `{ss}` (the EXIF capture time as the camera recorded it, no time-zone conversion; without one, the file's modification time in local time), `{folder}` (the input's folder name), `{camera}` (its model, e.g. `X-Pro2`) and `{profile}` (empty here; the app's export profiles fill it). E.g. `{YYYY}/{YYYY}-{MM}/{date}-{original}` writes `2026/2026-12/20261203-DSCF1234.jpg`. A template that is absolute or has an empty, `.`, `..` or `.`-led segment, `\`, `:`, a control character or an unknown token is rejected; in token values `/`, `\`, `:` and control characters become `_`, leading dots go and an empty value reads `unknown`, so every file stays inside the destination. Names are cut to 255 bytes and a path over 1024 bytes fails that photo. `--overwrite` applies to each file in its own subfolder |
| `--overwrite P` | When the file exists: `skip`, `number` (default; `name-2.jpg`, `name-3.jpg`, …) or `overwrite`. A batch never overwrites a file it wrote itself |
| `--metadata MODE` | `all` (default), `all-except-location` (no GPS, structured location fields or creator postal address), `copyright-and-contact-only` (creator, copyright and IPTC creator contact only), or `none` (no photo metadata). The sRGB profile is always included |
| `--no-metadata` | Legacy spelling for `--metadata none` |
| `--strip-gps` | Legacy spelling for `--metadata all-except-location`. If both legacy flags are used, `--no-metadata` wins. An explicit `--metadata` takes precedence over either legacy flag |
| `--keywords K` | `hierarchy` (default): the file's keywords plus its `lr:hierarchicalSubject` paths; `leaves`: the keywords alone, no paths |
| `--output-sharpen L` | Output sharpening for screen (#300), after the resize and before encoding: `off` (default), `low` (Amount 40 %, Radius 0.6 px, Threshold 2), `standard` (70 %, 0.7 px, 2) or `high` (110 %, 0.8 px, 2) |
| `--output-sharpen-amount A`, `--output-sharpen-radius R`, `--output-sharpen-threshold T` | Custom output sharpening: Amount 0–150 (%), Radius 0.3–2.0 (output pixels, to 0.1) and Threshold 0–20 (levels of 255); each one not given is `--output-sharpen`'s (Standard's without it). Not with `--output-sharpen off` |

`--set`, `--white-balance`, `--black-white`, `--vignette-style`, `--grain`, `--curve`, `--curve-splits`, `--grade`, `--lut`, `--lut-input`, `--process`, the framing settings (`--frame`, `--full-frame`,
`--straighten`, `--rotate`, `--flip`, `--no-lens-profile`), `--workers` and `--timings` work as for
`render` and apply to every input; `--size` fits the framed photo. `crates/render-core/tests/export.rs` checks
the dimensions, ICC profile, EXIF, orientation, equality with the render,
cancellation and the overwrite policies, and that output sharpening off is
the plain export and on is the same on any worker count.

## Presets import

```sh
cargo run --release --locked -p photo-workflow-render-cli -- presets import \
    "~/Library/Application Support/Adobe/Lightroom/Develop Presets" --dry-run
cargo run --release --locked -p photo-workflow-render-cli -- presets import \
    crates/preset-import/tests/fixtures --group "Synthetic" --to /tmp/pwl-presets
```

`pwl presets import` converts Lightroom Classic and Camera Raw develop
presets into PWL presets, and copies PWL's own, with
[`crates/preset-import`](../../crates/preset-import), the same import as
the app's Import Presets… (#175, #255): a file, or a folder read
recursively, where files ending `.json`, `.lrtemplate` or `.xmp` are
considered. Each file's format (PWL, lrtemplate, XMP) is read from its
content, not its extension, so a pack of Lightroom templates named `.json`
imports as templates; the report shows each preset's format.
The files are only read: an `.lrtemplate`'s Lua table is parsed, never
run. It is the batch converter: there is no separate converter binary to
keep in step with settings versions.

| Option | Meaning |
|---|---|
| `--dry-run` | Write nothing; report per preset the fields mapped, approximated, skipped and neutral, the group and name it would get, and the tools PWL does not have yet with how many presets use each |
| `--group NAME` | Import every preset into group `NAME` (default: a group per pack, named after its folder, or an `.xmp` preset's own group) |
| `--to FOLDER` | The per-user data folder whose `Presets` folder is written (default: the app's, `~/Library/Application Support/Photo Workflow Lab` on macOS) |
| `--verbose` | List every field of every preset, with its value, outcome and the PWL control or why not |

A preset that converts to nothing (only tools PWL lacks) is not written;
one already imported (same group, name and values) is not written again;
another preset with a taken name gets the next free name ("Look 2").

## Pipeline

`render_core::render_with`:

1. `raw-loader` decodes the file and keeps its mosaic in a `MosaicSource`
   opened for the settings' process version. From process 12, with the lens
   profile corrections on, a Fujifilm RAF's lateral chromatic aberration
   profile corrects the mosaic's red and blue samples here, before any
   demosaic (#167).
2. 256-row strips of the requested rectangle are developed in parallel with
   `MosaicSource::develop_region` (or `develop_region_with` the custom white
   balance's multipliers when it is not As Shot), which is bit-identical to
   the same rectangle of the whole-frame develop the desktop app runs. From
   process 8 the develop includes a Fujifilm RAF's as-shot dynamic range
   baseline: +1 EV at DR 200 %, +2 EV at DR 400 %, with a highlight roll-off
   (#174); `--process 7` renders without it.
3. A fit render area-averages the strips in scene-linear light (each output
   pixel is the exact area-weighted mean of the developed pixels it covers). A
   1:1 render passes the developed values through untouched.
4. As soon as every strip covering an output row is in, the row gets the
   settings' linear stage, then `viewport_renderer::final_pass_rgb8` (the
   per-pixel body of `render_reference`, the CPU reference of the app's
   viewport pass): exposure, the contrast, highlights, shadows, whites,
   blacks, vibrance and saturation controls (#56), the process's base tone
   curve (process 4;
   `--process 3` renders without it) and the sRGB display conversion. The 8-bit
   row is written into the output at its oriented position.

The framing (orientation, in-camera crop, settings crop, quarter turns, flip
and straighten) is `develop_pyramid::Framing`, the Develop view's. A level
framing develops exactly its stored rectangle; a straightened one develops
the crop's bounding box and averages bilinear samples through the framing's
output → stored map instead of step 3's area average (about one sample per
source pixel when downsizing).

No whole-frame floating-point RGB buffer exists, even at full size: a full
GFX 50R render peaks at about 0.9 GB RSS. The output is an 8-bit sRGB PNG.
See `crates/render-core/src/lib.rs` for where each develop setting is applied.

The one intended difference from the app's window is resampling: the app's
viewport samples its source nearest-neighbour, the CLI's fit averages areas,
so fit renders do not alias.

## Tests

`tests/render.rs` runs on the reviewed fixtures and prints `SKIPPED:` for any
fixture that is absent:

- +1 EV is brighter and −1 EV darker than 0 EV, and never the reverse for any
  pixel;
- fit dimensions are exact for all three fixtures, 1:1 crops have the
  requested size, and a crop past the frame is rejected;
- a 1:1 crop is byte-identical to the same pixels of the full-frame render;
- a fit render keeps the full render's brightness;
- the binary renders a PEF and a RAF with `--set exposure=0.5 --size 200`,
  and rejects `exposure=9` with status 2 and no output;
- an explicit As Shot white balance is byte-identical to the default, and
  Tungsten renders much bluer than Shade.
- `pwl export` writes the render's pixels, names files from template
  tokens, sharpens with `--output-sharpen` (a Custom amount of 0 is the
  unsharpened file) and rejects bad sharpening flags.

`crates/render-core/tests/render_core.rs` pins a 1:1 render to
`render_reference` for every process version and several exposures (from
process 6 after the spatial stage's CPU twin), and checks
that the worker count never changes pixels, stored settings are honoured and a
cancel flag stops the render. For #61 it checks that a level settings crop is
the request crop's pixels and a quarter turn turns them, that a straightened
1:1 window spanning several strips matches an independent bilinear
resampling through `Framing::output_to_stored`, and that a straightened fit
is identical on any worker count.

## Limits

- Only the develop controls in the `develop-settings` registry exist:
  white balance, exposure, contrast, highlights, shadows, whites, blacks,
  vibrance and saturation.
- The develop is the requested process (default the latest): the white
  balance, highlight reconstruction, the embedded lens-vignetting correction
  (process 5), the tone and colour controls, the base tone curve and, from
  process 6, luminance sharpening (the `detail.sharpen_*` controls, #127),
  Texture and Clarity (`detail.texture` and `detail.clarity`, #128; from
  process 9 Texture's noise threshold `detail.texture_threshold` and
  Clarity's scale `detail.clarity_size`, #172), and from process 10 manual
  lens vignetting correction over the uncropped frame (`lens.vignetting*`,
  #189; ±2 EV at the corners per 100, up to ±400, #204 and #384), and
  from process 6 Lens ▸ Defringe, which pulls purple and green edge
  fringes (axial chromatic aberration) to the neutral colour around them
  (`lens.defringe_purple_amount` and `lens.defringe_green_amount`, 0…20, and
  their hue ranges in degrees, `lens.defringe_purple_hue_min` …
  `lens.defringe_green_hue_max`, #173); the creative post-crop
  vignette (`effects.vignette*`, #189, #197, relative to the output's
  frame) and film grain (`effects.grain_*`, #265) at any process
  and ISO-scaled chroma noise reduction at the output's scale; no distortion correction or luminance noise
  reduction.
- Output is 8-bit sRGB with values clipped at the display conversion. The
  JPEG export embeds an sRGB ICC profile; the PNG render embeds none. No
  other output colour space exists yet.
- `pwl export` applies the same `--set` values to every input; it does not
  read a catalog's stored settings (the desktop export does).
