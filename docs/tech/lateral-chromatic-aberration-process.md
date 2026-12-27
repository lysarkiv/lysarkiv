### Lateral chromatic aberration, process 12 (#167)

> Historical note: this page refers to the former `pwl` tool, removed in #503.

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
  [Defringe](defringe-axial-chromatic-aberration.md#defringe-axial-chromatic-aberration-173). Clipped samples are moved like any others. The
  X-Trans gain is measured on one lens and body.
