### Texture and Clarity (#128)

> Historical note: this page refers to the former `pwl` tool, removed in #503.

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
