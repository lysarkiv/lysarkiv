# Noise reduction, process 17 (#321)

**Detail ▸ Noise Reduction** has six controls, saved in develop settings
schema 25 and rendered from **process 17**. They use classical filters
only, with no AI or machine learning. The method is the joint bilateral
filter that [the evaluation](noise-reduction-evaluation.md) recommended
for its quality per millisecond on the tiled GPU pipeline.

| Control | Range (default) | What it does |
|---|---|---|
| Luminance | 0…100 (0) | Strength of the luminance smoothing; 0 is off |
| Luminance Detail | 0…100 (50) | Lower smooths more, higher keeps more fine detail |
| Luminance Contrast | 0…100 (0) | Puts back contrast on edges that stand clearly above the noise |
| Colour | 0…100 (25) | How widely colour noise is averaged; 25 is the automatic level of processes 6–16, 0 is off |
| Colour Detail | 0…100 (50) | Lower blends colour across more edges, higher keeps colour edges sharper |
| Colour Smoothness | 0…100 (50) | Higher evens out large, slow colour blotches; lower keeps the average tight |

The names and scales are Lightroom's, so its settings and presets import
one to one. The math underneath is our own.

## How it works

Both parts run in the spatial stage, in the same place on the CPU
(`image_domain::SpatialKernel`), the GPU (`viewport-renderer`'s
`noise.wgsl` and `spatial.wgsl`) and the export's streamed rows
(`render-core`).

- **Luminance** (`image_domain::LuminanceNoiseReduction`) is a 7×7 joint
  bilateral pre-pass over `(ℓ, cr, cb)`, where `ℓ` is log2 luminance and
  `cr`, `cb` are relative chroma. It runs before Defringe and before the
  rest of the stage. Its range weight is measured in noise units: the
  ISO noise model's luminance noise for the pyramid level, as used by
  Texture and noise-aware sharpening (#172, #176). Strength is
  `k = (L / 50) · 2^((50 − Detail) / 50)`, with range scale `1 / (6k²)`,
  so Detail trades smoothing for fine detail. Contrast adds back
  `c · r · smoothstep(1, 3, |r| / σ)` of the removed residual `r`, so
  only edges above about two noise sigmas get their contrast back. The
  result keeps the pixel's relative chroma.
- **Colour** reshapes process 6's chroma bilateral
  (`image_domain::ChromaNoiseReduction`). `scale = C / 25`: below 1 it
  scales the automatic radius; above 1 it widens it linearly towards
  `MAX_SCALED_SIGMA` (6), reached at Colour 100, so the whole slider
  works at every ISO (at high ISO the automatic σ is already at its own
  clamp of 4). Colour Detail scales the range weight by
  `2^((50 − D) / 25)`. Smoothness blends the taps with a Gaussian of
  twice (or half) the σ. The tap radius stays within
  `MAX_KERNEL_RADIUS` (12).
- **Tile safety.** `TILE_HALO` rises from 24 to 28: 12 (chroma) + 8
  (Defringe) + 3 (Luminance) + 4 (sample reach), kept even. That is about
  3 % more pixels per 512² tile. The GPU test renders a frame in tiles
  and whole and finds no seam, and renders it twice and finds the same
  bytes.
- **Panel.** The rows sit under two small sub-headings, Luminance
  (Amount, Detail, Contrast) and Colour (Amount, Detail, Smoothness), so
  every label fits its column; screen readers, tooltips, the collapsed
  heading and the history keep the full names, such as "Luminance
  Detail". Noise Reduction is its own heading below Presence,
  collapsed at first so the panel still fits a 13" screen; closed, it
  names the controls away from their defaults. Before process 17 the
  heading offers **Update**, the panel's only one (a heading offers it
  unless the heading above does too).
- **Preview.** Holding Option/Alt while dragging a Luminance slider, or
  `view.detail_preview` `noise`, shows the smoothed share in greys (white
  is smoothed most). It is a view mode: not an edit, and never exported.
  Colour has no grey view.

## Process 17 and older photos

At the defaults, process 17 renders exactly as process 16: Luminance 0
skips the pre-pass, and Colour 25, Colour Detail 50 and Smoothness 50 each
give a factor of exactly 1. Tests in `image-domain`, the GPU suite and
`render-core` pin that. Processes 6–16 ignore the controls, and the
sliders are greyed out there with "needs process 17", so existing photos
keep today's automatic chroma noise reduction until **Update to Current
Process**.

Settings schema 25 stores the six values under
`adjustments.detail.noise_*`, left out at their defaults. The bump stops
older builds from dropping them on re-save, including values pasted onto
a photo on an older process. See [the settings
document](settings-document.md).

## Calibration on real high-ISO files

Measured on 51 private raws from 13 bodies (GFX 50S and 50R, X-Pro1,
X-Pro2, XF10, PowerShot S100 and Canon EOS bodies from the 10D to the
5D Mark III and 1D Mark III, ISO 1250–25600), with read-only copies and numbers only. Fujifilm files that
render too dark (#342) were measured at their corrected brightness.
Values are medians, with quartiles in brackets.

- **Colour noise versus luminance noise** is 1.25× (1.14–1.44), not the
  2× an earlier model assumed. `CHROMA_NOISE_RATIO` is 1.25.
- **The ISO noise model** matches measured luminance noise to 1.20×
  (0.90–1.67). It underestimates pushed GFX raws at ISO 1600 and up
  (1.5–2.8×, linked to #342), so Luminance is gentler there than its
  number suggests.
- **Luminance** removes flat-area noise to 0.88× at 25, 0.65× (0.47–0.75)
  at 50 and 0.45× at 75, while keeping edge contrast at 1.00×, 0.99×
  (0.97–1.00) and 0.97×.
- **Colour** leaves 0.31×, 0.29× and 0.27× of the large colour blotches
  at 25, 50 and 100. Smoothness 100 at Colour 50 leaves 0.27×.

## Cost

`spatial_bench` (48 tiles of 544², about 14 MP, at ISO 1600): process
11's default takes 7.7 ms of GPU time; with Luminance 50 it takes
13.3 ms, and with Colour 100 it takes 8.6 ms. Scaled to a 50 MP frame,
Luminance costs about 20 ms, in line with the evaluation's 21–24 ms.

## Not included

Patch-based non-local means kept more detail than the bilateral filter
at the same noise removal in the evaluation, at about nine times the
cost. It could come later as an optional high-quality or export-only
mode.
