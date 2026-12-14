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
built in code by `moxcms`. `MetadataMode` selects what to embed: full Exif,
XMP and IPTC-IIM; the same without GPS and the structured location fields;
creator, copyright and creator contact only; or no photo metadata.
Exif includes camera, lens, capture time, exposure and `Orientation` 1
because the pixels are upright. Serial numbers, maker notes and thumbnails
are never written. XMP carries rating, label, keyword paths and IPTC creator
contact information; the
Photoshop APP13 block pairs IPTC with the MD5 digest of the exact written
record. Each file is written to a hidden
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
`{folder}`, `{camera}`, `{profile}`, `{version}`; case-sensitive) and refuses anything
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
"template", "overwrite", "metadata", "keywords", "sharpen"}]}`,
`size`
a long edge in pixels or `"original"`)
written atomically with sorted keys. Unknown keys and entries this version
cannot read are kept on save; a newer version or a file that does not parse
is used read-only and never written. Profiles and catalog export settings
write `metadata` as `all`, `all-except-location`, `copyright-and-contact-only`
or `none` but still read the old boolean `metadata` and `strip_gps` fields.
The catalog's `.export-settings` gains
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
