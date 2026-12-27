### Presence detail, process 9 (#172, #152)

> Historical note: this page refers to the former `pwl` tool, removed in #503.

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
  [Presence drag tick](presence-drag-tick.md#presence-drag-tick-184)). The rich columns pass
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
