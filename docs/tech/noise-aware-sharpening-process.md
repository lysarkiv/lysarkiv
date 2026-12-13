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
