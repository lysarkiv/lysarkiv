# raw-loader

The only durable crate that owns `rawler` types. It decodes the reviewed PEF
and RAF formats and develops them at as-shot white balance into
`image_domain::WorkingLinearRgb`. No `rawler` type is part of its public API.

## Develop paths

| API | Output | Peak working memory | Status |
|---|---|---|---|
| `RawDeveloper::develop_as_shot(&CameraRaw)` | Whole developed frame | Mosaic plus several whole-frame RGB-`f32` buffers (GFX 50R: 2.2 GB process peak) | Reference path; current desktop callers |
| `MosaicSource::develop_region(PixelRect)` | Any rectangle of the developed frame | Mosaic plus the margin-expanded region in RGB `f32` | Durable regional contract (promoted from #36) |
| `MosaicSource::bin(k)` / `bin_region(grid, blocks)` | One scene-linear pixel per k×k CFA block, plus a per-channel `ClipMask` | Mosaic plus the output level | Durable coarse levels (promoted from #33) |

`MosaicSource::new(CameraRaw)` takes ownership of the decoded frame. It keeps
the `u16` mosaic, the CFA layout and the as-shot calibration, and allocates
nothing proportional to the frame. `into_camera()` gives the frame back for a
whole-frame develop.

## Inspecting without decoding

`RawDecoder::inspect(path, InspectOptions { embedded_preview })` reads capture
metadata (`CaptureMetadata`: make, model, lens, EXIF capture time and offset,
ISO, aperture, exposure time, focal length, `ExifOrientation`, and stored
dimensions from a sample-free parse) and, optionally, the largest embedded
preview the container exposes, without reading the sensor data. The preview
is returned as stored-orientation RGB8 (`EmbeddedPreview`); callers apply the
orientation. It is what `library-index` uses for grid thumbnails: about
25–50 ms per X-Pro2/XF10 RAF, 65–95 ms per GFX 50R RAF (4000×3000 preview)
and 24 ms per K10D PEF on Apple silicon. Panics inside the third-party parser
are contained and reported as `Malformed`, so one bad file cannot stop a
library scan. The file is opened read-only.

## Frame geometry and in-camera aspect

The developed frame is the camera's recorded image area. For Bayer files it is
the default crop when that fits the active area (GFX 50R: 8256×6192 at 12,8),
otherwise the active area. For X-Trans RAFs it is the crop from the RAF tags
(`RawImageCropTopLeft`/`RawImageCroppedSize`) when that lies inside the decoded
mosaic: on the X-Pro2 that is 6000×4000 at 16,21, which matches the camera
JPEG. rawler's 5920×4038 active area at the origin would include five
unexposed rows at the top and one at the bottom, and drop 80 exposed columns.

Fujifilm cameras can record in a narrower aspect (1:1, 16:9, 65:24 and so on)
while storing the full sensor frame. `CameraMetadata::in_camera_aspect` carries
that ratio (`AspectRatio`, from RAF tag `RawImageAspectRatio`; `None` for other
formats or when the tag is missing). `CameraRaw::in_camera_aspect_crop()` and
`MosaicSource::in_camera_aspect_crop()` turn it into the largest centred
`PixelRect` of the developed frame, in stored orientation. That matches the
camera JPEG's framing (a GFX 50R 1:1 frame gives 6192×6192 at 1032,0). The
crop is metadata only: nothing in this crate applies it, so the app can offer
it as a default nondestructive crop.

## Highlights

Sensors clip each colour at the white level. White balance then scales the
clipped values unequally, so without handling a clipped highlight comes out
magenta or pink. `HighlightMode` chooses what the calibration does, per
`image_domain::ProcessVersion` (`HighlightMode::for_process`):

- `Unclipped` (process 1): scaled camera RGB is white balanced and matrixed as
  it is.
- `Reconstruct` (process 2, the default): a channel whose scaled value reaches
  `HIGHLIGHT_ROLLOFF_START` (0.9 of the black-to-white range) is blended
  towards the pixel's brightest white-balanced channel. The blend is a
  smoothstep that reaches full weight at `CLIP_FRACTION` (0.99), where binning
  also flags the channel as clipped. A fully clipped pixel becomes neutral at
  the brightest channel, which keeps highlight headroom above 1.0 for later
  exposure and tone decisions. Pixels with every channel below the roll-off
  are bit-identical to `Unclipped`.

The rule is per pixel and runs inside the shared calibration, so the
whole-frame develop, `develop_region` and `bin` all apply it the same way:
regions stay bit-identical to the whole frame, and binned levels apply it to
their block means. `MosaicSource::new` and `RawDeveloper::develop_as_shot`
use the latest process; `MosaicSource::with_highlights` and
`RawDeveloper::develop_as_shot_with` select one explicitly.

## Regional develop contract

- Coordinates are developed-frame pixels, half-open, with
  `MosaicSource::developed_dimensions()` equal to the whole-frame develop's
  dimensions. Empty or out-of-frame rectangles return
  `DevelopError::InvalidRegion`.
- The result is **bit-identical** to the same crop of `develop_as_shot`. The
  region reads its rectangle plus `demosaic_margin()` mosaic samples on each
  side, clipped to the interpolation (active) rectangle exactly as the
  whole-frame develop clips its demosaic:
  - Bayer: `BAYER_DEMOSAIC_MARGIN` = 8. rawler 0.7.2's PPG demosaic reaches
    4 samples; it runs per region with the CFA phase shifted to the region.
  - X-Trans: `XTRANS_DEMOSAIC_MARGIN` = 6. The project-owned nearest-shell
    interpolation reaches 3 samples; it runs per region with the shared
    neighbourhood table.
- Overlapping regions agree on their overlap, so tiles need no seam handling.
- Spatial operators that run before a tile cache must add their own halo on
  top of the demosaic margin.

## Binned levels contract

- Supported factors are `CfaLayout::bin_factors()`: Bayer 2 and 4, X-Trans 3
  and 6. Others return `DevelopError::UnsupportedBinFactor`.
- `bin_grid(k)` fixes the block phase: blocks hold every colour in identical
  counts over a common CFA period, with the smallest worst colour-centroid
  offset. Grid origins are below `k`; partial edge blocks are dropped.
- Bayer uses a bilinear-registered kernel (each output is the mean, over the
  block, of a bilinear CFA interpolation), which removes plain block
  averaging's half-sample red/blue misregistration. X-Trans 3/6 grids are
  centroid-symmetric, so a plain per-colour mean is used. Taps outside the
  interpolation rectangle are dropped and the weights renormalised.
- The calibration is the whole-frame develop's, including its highlight mode,
  which acts on the block means. Values are not clamped; `ClipMask` flags each
  channel with any contributing sample at or above
  `black + CLIP_FRACTION · (white − black)` (`CLIP_FRACTION` = 0.99), the
  level where highlight reconstruction reaches full weight.
- Output is deterministic: independent of the thread count, and
  `bin_region` tiles reproduce `bin` bit for bit.

## Tests and gates

`tests/region.rs` runs on all three reviewed fixtures:

- the whole frame developed as 1031×769 regions, at every CFA phase and
  touching every edge, has **0 differing values** against
  `develop_as_shot`; so do 1×1 corner and odd-offset regions;
- 3×3 grids of 257-pixel tiles with 16-pixel halos agree bit for bit on every
  overlap, in the interior and at the bottom-right corner;
- binned levels repeat bit for bit, four uneven `bin_region` parts reproduce
  `bin`, and the levels pass the #33 draft gates against the whole-frame
  develop box-reduced on the same grid:

| Fixture | k | Pooled p99 | Display p99 (8-bit codes) | Chroma p99 | Gate |
|---|---|---|---|---|---|
| Pentax K10D | 2 | 0.0119 | 5.4 | 0.0166 | Bayer ≤ 0.025 / 10 / 0.04 |
| Pentax K10D | 4 | 0.0078 | 3.2 | 0.0111 | Bayer |
| Fujifilm GFX 50R | 2 | 0.0187 | 7.9 | 0.0302 | Bayer |
| Fujifilm GFX 50R | 4 | 0.0113 | 4.6 | 0.0186 | Bayer |
| Fujifilm X-Pro2 | 3 | 0.0085 | 4.3 | 0.0113 | X-Trans ≤ 0.015 / 6 / 0.02 |
| Fujifilm X-Pro2 | 6 | 0.0029 | 1.5 | 0.0037 | X-Trans |

`tests/region_memory.rs` installs a largest-allocation tracking global
allocator (a forwarding `unsafe impl GlobalAlloc`, test-only) and asserts:

| Fixture | Mosaic | Whole-frame RGB-`f32` | Largest after decode | `MosaicSource::new` | 544² region | Largest bin |
|---|---|---|---|---|---|---|
| Pentax K10D | 20.7 MB | 120.4 MB | 20.7 MB (= mosaic) | 8 B | 3.76 MB | 30.1 MB (k=2 output) |
| Fujifilm X-Pro2 | 48.8 MB | 286.9 MB | 48.8 MB (= mosaic) | 2.6 KB | 3.55 MB | 31.8 MB (k=3 output) |
| Fujifilm GFX 50R | 114.5 MB | 613.5 MB | 114.5 MB (= mosaic) | 8 B | 3.76 MB | 153.4 MB (k=2 output) |

A region's largest buffer is exactly `(w + 2m)(h + 2m) · 12` bytes; a level's is
its output. Neither path allocates a whole-frame RGB buffer.

**Gate for any `rawler` bump:** `tests/region.rs` must stay at 0 differing
values. A change in PPG's reach or border handling shows up there first; widen
`BAYER_DEMOSAIC_MARGIN` or replace the per-region PPG with a project-owned
demosaic if it fails.

## Benchmark

```sh
cargo run --release -p raw-loader --example region_bench -- \
    fixtures/raw/fujifilm-gfx-50r-iso100-compressed.raf --whole-frame
```

It prints decode time, cold-region medians and p95 for 512- and 1024-pixel
cores with 16-pixel halos, every binned level's time and checksum, and the
whole-frame develop for comparison.

Measured on an Apple M2 (8 cores) with other work running (load average
11–15), so they are observations, not budgets:

| Fixture | Decode | Whole-frame develop | 544² region (median / p95) | 1056² region | Binned levels (median of 5) |
|---|---|---|---|---|---|
| GFX 50R | 373 ms | 995 ms | 3.8 / 5.5 ms | 13.2 / 19.4 ms | k=2 169 ms, k=4 94 ms |
| X-Pro2 | 174 ms | 669 ms | 7.9 / 8.2 ms | 30.4 / 31.3 ms | k=3 27–29 ms, k=6 22 ms |
| K10D | 134 ms | 157 ms | 3.9 / 4.6 ms | 12.4 / 28.6 ms | k=2 36 ms, k=4 21 ms |

Regions match the #36 spike (3.1 ms Bayer, 7.9 ms X-Trans per 544² tile).
Bayer binning matches the #33 spike (GFX k=4 94 ms); X-Trans binning is about
2× the spike's 10–12 ms on this busy host. Per-class specialisation of the
tap loop is the obvious lever if coarse levels ever become latency-critical.

## Known limits

- `RawDecoder::decode` still decodes the whole compressed mosaic and cannot be
  cancelled; the mosaic is the memory floor of both paths.
- Only as-shot white balance is developed. Edits apply downstream.
- Developed frames are never rotated. `CameraMetadata::orientation` carries
  the file's EXIF orientation (missing or unreadable tags are `Normal`) for
  callers to apply; `apps/render-cli` does, the desktop app does not yet.
- The region path is not yet wired into `apps/desktop`.
