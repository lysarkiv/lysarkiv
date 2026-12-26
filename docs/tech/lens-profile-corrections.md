### Lens profile corrections (#92)

> Historical note: this page refers to the former `pwl` tool, removed in #503.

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
  (#170, see [Perspective and lens distortion](perspective-and-lens-distortion.md#perspective-and-lens-distortion-121)). **Photo ▸ Lens Profile Corrections** is the same switch.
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
  warp: see [Lateral chromatic aberration](lateral-chromatic-aberration-process.md#lateral-chromatic-aberration-process-12-167). A separate
  vignetting switch is not offered: vignetting stays part of the develop
  (process 5).

The browse-to-edit adapter establishes the committed-fixture workload baseline.
The remaining archive/performance milestone should extend that evidence with
private local 8k x 8k 16-bit TIFF film scans and representative approximately
100-megapixel Fujifilm RAWs. A controlled backend or tiled-engine comparison
follows only when measured format support, preview extraction,
latency, memory, quality, concurrency, failure handling, or distribution
requirements justify it. The TIFF cases are important controls: they stress the
general pipeline without attributing raster decode, tiling, or cache cost to RAW
development. The 100-megapixel RAW cases expose backend, working-memory, tile,
GPU-limit, and export behavior at the intended upper end.
