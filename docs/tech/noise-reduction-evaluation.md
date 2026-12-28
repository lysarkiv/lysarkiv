# Classical noise reduction: evaluation (#321)

This is the first of two PRs for #321. It adds an isolated experiment,
`viewport-renderer/examples/noise_reduction_eval.rs`, not a new rendering
path. No application defaults, controls, saved settings or process versions
change. RAW inputs are developed at **V16**. **V17** is reserved for the
follow-up integration, along with settings document schema 25; neither is
introduced here. The archive component and library schema stay unchanged.

## Recommendation

Start the integration with the **joint bilateral** candidate, on the
issue's criterion of quality per millisecond. On this machine its GPU
span for a tiled 50 MP frame is about 21-26 ms. Wavelets take about
65-67 ms and patch NLM about 203-206 ms, so NLM costs roughly nine times as
much. On simulated ISO 3200 correlated noise, the four photographs'
median luminance error falls 21.2% and colour error 38.3%. On a native GFX
50R ISO ladder it removes 59%/63% of flat-area luminance/colour noise at
ISO 3200 (strength 1), while keeping 95% of the measurable luminance detail.

This is a recommendation between these **bounded implementations**, not
a finding that bilateral filtering is always better. **NLM is the quality
leader when noise removal is matched.** At strength 1, each candidate
removes a different amount of noise, so comparing them at the same
multiplier favours the gentler one. NLM at strength 1 removes about as
much noise as bilateral at strength 2. At that pairing NLM keeps more
structure on the clean synthetic pattern (72% vs 57% at ISO 3200). On the
native ladder it keeps as much or more detail at ISO 400-1600, and slightly
less at ISO 3200-12800 (see below), while removing more noise. An earlier
draft said NLM "loses more low-contrast structure"; that came from
comparing unmatched strengths and is withdrawn. Wavelets keep less native
detail than bilateral at matched noise removal. Their white-noise band
thresholds also fit correlated noise less well. Wider searches, different
wavelets and camera-specific noise calibration were not evaluated.

None of these algorithms uses AI or machine learning.

## The three candidates

The CPU equations and WGSL were written for this experiment. No external
implementation was copied. Publication links below record the mathematical
basis, not a code source or a claim of legal clearance.

All three work on log luminance and two relative opponent colour channels:
the luminance is BT.709 Y, the floor is 0.01, and the colour channels are
(R-Y)/(max(Y,0)+floor) and (B-Y)/(max(Y,0)+floor). Reconstruction solves for
green using Y's coefficients. Negative RGB channels and highlights above
one are allowed; negative Y is floored. That shadow behaviour, like the
heuristic colour-noise calibration, needs review before production use.

| Candidate | Definition here | Passes | Minimum overlap per axis |
|---|---|---:|---:|
| Joint bilateral | 7 by 7 spatial Gaussian, sigma 2 pixels; joint range distance over the three noise-normalised channels | 1 | 3 pixels |
| A-trous wavelet shrinkage | Undecimated separable B1 filter [1,2,1]/4, steps 1, 2, 4; nonnegative-garrote shrinkage of each difference band; untouched final approximation | 5 | 7 pixels |
| Patch NLM | 7 by 7 search, 3 by 3 patches; mean noise-normalised squared patch distance, minus the expected white-noise distance of 2 before exponentiation | 1 | 4 pixels |

Wavelet pass count includes conversion and reconstruction. The wavelet
band noise gains, 0.80039054, 0.2728789 and 0.11977928, are the L2 norms of
successive 2D filter differences, checked against the actual filters by a
test. They assume white noise; the correlated-noise run deliberately
tests that limitation. Every filter drops out-of-image taps and
renormalises. There is no downsampling or global/adaptive tile statistic,
so no tile-origin phase or cross-tile state.

Noise follows the existing ISO/level law from `SpatialLook::kernel`:
0.015 stops at ISO 100, variance doubling each ISO stop, and sigma
multiplied by the square root of the pyramid scale. The colour sigma is
**heuristically twice** that value in the relative opponent channels.
This is not a measured per-camera noise profile and does not establish
equal perceived strength across cameras.

Strengths 1, 2 and 3 are swept, with **1 used for every pictured candidate
and the comparison tables below**. These are experimental threshold/range
multipliers, not future slider units. Equal multipliers do not imply
equal smoothing. Larger multipliers remove more speckle and detail; the
raw report includes the whole sweep rather than only the preferred result.

Mathematical sources:

- Tomasi and Manduchi (1998), *Bilateral Filtering for Gray and Color
  Images*, [DOI](https://doi.org/10.1109/ICCV.1998.710815).
- Buades, Coll and Morel (2005), *A Non-Local Algorithm for Image
  Denoising*, [DOI](https://doi.org/10.1109/CVPR.2005.38).
- Starck, Fadili and Murtagh (2007), *The Undecimated Wavelet Decomposition
  and its Reconstruction*, [DOI](https://doi.org/10.1109/TIP.2006.887733).
- Gao (1998), *Wavelet Shrinkage Denoising Using the Non-Negative Garrote*,
  [DOI](https://doi.org/10.1080/10618600.1998.10474789).

## Quality evidence

The program writes two labelled PNG pages per input: independent white
noise, and noise correlated with a 3 by 3 binomial kernel and rescaled to
the same marginal variance. Each has rows at simulated ISO 3200, 6400 and
12800. Columns are input, bilateral, wavelet, NLM and the low-ISO
reference. Strength is 1, exposure is +1 EV, and one image pixel is one
PNG pixel. Separate `-native.png` strips apply the candidates to the
unaltered native capture. The PR contains the images; no RAWs or generated
images are checked into git.

The same seeded Box-Muller stream is used for every candidate. For
photographs, the added variance is target-model variance minus native-ISO
model variance. The native low-ISO image is the comparison reference, not
a noiseless ground truth. The synthetic pattern provides a known clean
reference with a step edge, one-pixel lines and sinusoidal fabric-like
structure. These patterns are not photographs of hair or fabric.

Errors are RMS differences from the reference in log-luminance stops and
relative opponent colour. The structure measure is the projection of
output luminance gradients onto reference gradients above a threshold,
divided by their reference energy. It measures retained contrast, not
perceptual sharpness or freedom from artifacts. The outer eight pixels
are excluded from quality scoring, not from seam testing.

For the synthetic pattern the threshold is 0.02 stops. A photograph's
reference still holds its own capture noise. For photographs, the
threshold is 3 x sqrt(2) x the model sigma at the native ISO, the spread
of a difference of two noisy samples. That changes the photo numbers by
under one point. The model sigma underestimates real log-domain noise in
shadows, and the X-T2 crop is mostly flat. So **photo structure and error
columns still include native noise**, and they penalise strong smoothers,
NLM most. For example, X-T2 NLM is 6% while the clean synthetic gives
72%. Judge structure on the synthetic pattern and the native ladder below,
not on the photo columns.

Four-camera medians, strength 1, **correlated simulated noise** (structure
includes native noise; see above):

| Simulated ISO | Candidate | Luminance error reduction | Colour error reduction | Reference gradient retained |
|---|---|---:|---:|---:|
| 3200 | Bilateral | 21.2% | 38.3% | 86.4% |
| 3200 | Wavelet | 15.2% | 33.1% | 83.3% |
| 3200 | NLM | 16.3% | 47.6% | 67.3% |
| 6400 | Bilateral | 27.2% | 40.2% | 79.8% |
| 6400 | Wavelet | 20.7% | 34.9% | 76.3% |
| 6400 | NLM | 29.6% | 51.7% | 56.5% |
| 12800 | Bilateral | 31.0% | 41.6% | 72.4% |
| 12800 | Wavelet | 24.4% | 36.0% | 69.1% |
| 12800 | NLM | 38.4% | 54.7% | 48.3% |

White-noise ISO 3200 medians are respectively 33.5/55.4/87.2% for
bilateral, 24.4/39.4/87.2% for wavelet, and 29.8/66.8/71.7% for NLM
(luminance error reduction / colour error reduction / gradient kept).

On the known-clean synthetic pattern, correlated noise:

| Simulated ISO | Candidate, strength | Luminance error (stops) | Colour error | Gradient retained |
|---|---|---:|---:|---:|
| 3200 | Input | 0.085 | 0.170 | 100.7% |
| 3200 | Bilateral 1 | 0.064 | 0.098 | 85.1% |
| 3200 | Bilateral 2 | 0.075 | 0.077 | 57.1% |
| 3200 | Wavelet 2 | 0.072 | 0.074 | 62.4% |
| 3200 | NLM 1 | 0.068 | 0.076 | 72.3% |
| 12800 | Input | 0.170 | 0.339 | 101.4% |
| 12800 | Bilateral 2 | 0.117 | 0.151 | 29.3% |
| 12800 | Wavelet 2 | 0.116 | 0.147 | 33.5% |
| 12800 | NLM 1 | 0.111 | 0.139 | 35.0% |

At about equal colour error, NLM 1 keeps more synthetic structure than
bilateral 2 or wavelet 2 at both ISOs.

### Input provenance and crop selection

All photographs are public **CC0 1.0** DNGLab RawDB files. Centre crops
are selected geometrically, not to favour a method. The existing GFX,
K10D and Z50 fixtures and hashes are in `fixtures/raw/README.md`. The X-T2
is added to `xtask/raw-corpus.json`, stays outside git in the corpus
cache, and remains **Opens**, not Validated.

| Camera | Native ISO | Developed crop x,y,width,height |
|---|---:|---|
| GFX 50R | 100 | 4000,2968,256,256 |
| X-T2 | 400 | 2872,1872,256,256 |
| K10D | 100 | 1808,1168,256,256 |
| Z 50, 14-bit lossless | 250 | 2656,1728,256,256 |

X-T2 [set metadata](https://rawdb.dnglab.org/api/sets/Fujifilm/X-T2),
published path `compressed/X-T2_ISO_400_Bitdepth_14_22 MiB.RAF`,
23,346,352 bytes, SHA-256
`f756ad5be551a8b3e1b503a8a6f7e8e637fba519c0b0f8c79dd58e94b0287602`.
Downloaded 13 December 2026 and checked against the set's size and hash.
RawDB's CC0 contribution policy is the same one recorded in
[fixture provenance](../legal/fixture-provenance.md). The set does not
identify an uploader; no more specific authorship is claimed.

The public sets checked for GFX 50R, X-T2/X-T3, K10D, Z50, X-Pro1/X-Pro2,
XF10, D200, EOS 5D Mark II and EOS 6D did not supply native ISO
3200-12800 files. No private folders or NAS were searched.

## Native ISO ladder (GFX 50R, ISO 400-12800)

The project owner supplied six GFX 50R RAWs of one scene at ISO 400, 800,
1600, 3200, 6400 and 12800. They are **private**. They were read from
read-only copies on the evaluation machine and are not in git, the PR or
any upload. No images or crops of them were rendered; the `--native` mode
prints numbers only. The rows are in the
[native report](../../bench/noise-reduction-native-ladder-m2-ultra.tsv).

There is no clean reference. The ISO 400 frame is the structure reference
for the others; ISO 400 itself is compared against ISO 800. Twelve
768-pixel windows on a 4 by 3 grid (about 14% of the frame) are developed
at V16. Each window is aligned to the reference by normalised
cross-correlation of smoothed log luminance: integer search up to 64
pixels, then parabolic sub-pixel refinement and bilinear resampling. The
frames were hand-held. Windows that match below 0.9 correlation (subject
or focus change) are dropped, which leaves 11, 11, 8, 7, 7 and 6 of 12
windows from ISO 400 to 12800. All alignment figures below are over
accepted windows only. Their median shifts are 1.7-4.0 pixels per frame,
the largest is 8.4 pixels, and the lowest accepted correlation is 0.93.
The median exposure offset is under 0.03 stops at ISO 400-800 and 0.23
stops at 1600. Frames from ISO 3200 up are 1.15, 2.01 and 2.77 stops
darker in developed values, so their noise sits on darker pixels.

- **Flat-area noise**: 16-pixel blocks are ranked on the smoothed
  reference. The flattest quarter, excluding near-black and clipped
  blocks, is measured as the RMS residual after a 5 by 5 box mean, in log
  stops (luminance) and relative opponent units (colour). The reduction is
  measured against the unfiltered input.
- **Detail retained**: in the quarter of blocks with the most luminance
  (or colour) edges, image gradients after 3 by 3 smoothing are projected
  onto the reference's smoothed gradients. Reference differences below
  three times their measured spread in that window's flat blocks are
  ignored. The output's projection is divided by the input's. Reference
  noise is independent of the measured frame, so it averages out of the
  projection.

Measured unfiltered flat-area noise rises from 0.031 stops at ISO 400 to
0.079 at 3200 and 0.127 at 12800. That tracks the model's 0.030/0.085/0.170
up to ISO 3200 and grows more slowly above it. Measured colour noise is
about the same size as luminance noise. The model's heuristic colour sigma
is twice luminance, so all candidates are driven harder on colour than
this camera needs. Camera calibration remains an integration task.

Strength 1, flat-area luminance/colour noise removed, then
luminance/colour detail retained:

| ISO | Bilateral | Wavelet | NLM |
|---:|---|---|---|
| 400 | 50/60%, 0.99/0.84 | 38/60%, 0.97/0.78 | 79/82%, 0.99/0.83 |
| 800 | 52/60%, 0.98/0.80 | 38/59%, 0.97/0.75 | 81/82%, 0.98/0.77 |
| 1600 | 54/59%, 0.96/0.93 | 39/58%, 0.96/0.92 | 83/82%, 0.94/0.83 |
| 3200 | 59/63%, 0.95/0.71 | 44/62%, 0.95/0.60 | 87/85%, 0.91/0.51 |
| 6400 | 63/66%, 0.93/0.81 | 49/64%, 0.94/0.80 | 89/87%, 0.86/0.69 |
| 12800 | 70/71%, 0.97/0.62 | 57/69%, 0.98/0.60 | 90/88%, 0.95/0.47 |

Roughly matched noise removal, bilateral strength 2 against NLM strength 1:

| ISO | Bilateral 2 | NLM 1 |
|---:|---|---|
| 400 | 77/79%, 0.94/0.66 | 79/82%, 0.99/0.83 |
| 800 | 78/79%, 0.91/0.62 | 81/82%, 0.98/0.77 |
| 1600 | 80/79%, 0.92/0.84 | 83/82%, 0.94/0.83 |
| 3200 | 82/81%, 0.92/0.63 | 87/85%, 0.91/0.51 |
| 6400 | 84/82%, 0.90/0.73 | 89/87%, 0.86/0.69 |
| 12800 | 87/83%, 0.96/0.57 | 90/88%, 0.95/0.47 |

What this shows:

- All three remove a large share of native flat-area noise without
  removing most measurable luminance detail. At strength 1, bilateral
  keeps 93-99% and NLM 86-99%.
- At ISO 12800, bilateral strength 1 leaves flat-area colour noise of
  0.040, close to the unfiltered ISO 800 frame (0.046). NLM strength 1
  leaves 0.017, below unfiltered ISO 400 (0.032).
- NLM removes the most noise. At matched removal it keeps as much or more
  detail than bilateral up to ISO 1600. From ISO 3200 it keeps 1-4 points
  less luminance detail and 4-12 points less colour detail.
- Wavelets remove the least luminance noise at strength 1. At strength 2
  they keep the least colour detail at every ISO except 1600, where NLM 2
  keeps less (0.74 vs 0.78; bilateral 2 keeps 0.84).
- The joint bilateral recommendation holds on quality per millisecond,
  not on quality alone.

What this does not show:

- **Single-pixel detail** such as eyelashes or fine hair. In this scene
  the ISO 400 reference's own noise dominates one-pixel differences: the
  unsmoothed input-to-reference projection is near zero in most windows.
  So detail is measured at about three pixels and up.
- The scene is soft in most windows: the smoothed input's gradients project
  only 0.04-0.14 onto the reference's. The detail ratios therefore carry
  a few points of uncertainty, and colour-detail ratios more.
- Artifacts. Nobody has visually reviewed outputs of the private frames.
  Banding, halos, blotches and waxy texture are not measured.
- Other cameras, scenes, lighting or adapters. This is one scene from one
  camera.

## Cost on the tiled GPU path

Apple M2 Ultra, Metal, release, 9 measured runs after 2 warm-ups.
These are **NR stage timings**, not RAW decode, display composition or
JPEG export. All candidates use fullscreen triangles, RGBA16F input and
output, unfiltered texture loads, and the renderer's eight-stage-run
submit size. Wavelets use four reused RGBA32F scratch textures per tile
shape. Scratch is reused in queue order, as in the production spatial
pool; the experiment does not retain one set per tile.

Wall time includes output allocation, binding/command recording, submits
and waiting for the GPU. GPU span uses render-pass timestamps, from the
earliest pass beginning to the latest ending, not the sum of overlapping
pass durations. Queries are resolved **after** rendering has completed,
as in the existing spatial bench; resolving them in the rendering command
buffer returned unwritten end counters on Metal and was rejected.

| Candidate | 544-square tile GPU median | Tile wall median (min-max) | 51.12 MP GPU median | Full wall median (min-max) |
|---|---:|---:|---:|---:|
| Bilateral | 0.177 ms | 1.564 (1.561-1.568) ms | 21.18 ms | 23.09 (22.61-24.08) ms |
| Wavelet | 0.249 ms | 1.645 (1.636-1.650) ms | 65.32 ms | 68.94 (67.45-69.67) ms |
| NLM | 1.997 ms | 3.075 (2.748-3.101) ms | 205.55 ms | 207.73 (206.49-211.67) ms |

The single tile contains model-noisy synthetic pixels at ISO 3200. The
full-frame run actually develops and uploads **8256 by 6192** GFX pixels,
then executes the candidates on **221** tiles with 512-pixel cores,
16-pixel halos, and smaller edge allocations; it is not a tile-time
extrapolation. Full-frame pixels are the native ISO 100 capture, using
the same ISO-3200 filtering parameters. Preparation/upload took
1191.27 ms outside the timed span. There is no data-dependent early exit.
Timestamp readback is also outside the wall span.

The six native ladder frames, also 8256 by 6192 and 221 tiles, use each
frame's own ISO parameters. GPU medians range from 21.3 to 26.0 ms for
bilateral, 65.9 to 67.0 ms for wavelets (78.5 ms in one run, at ISO 800)
and 203.0 to 203.6 ms for NLM, with no trend by ISO. Other sessions were
building at the same time (load average about 12), which explains the
wavelet outlier and the bilateral spread. Native-frame preparation took
1190-1336 ms.

| ISO | Bilateral GPU | Wavelet GPU | NLM GPU |
|---:|---:|---:|---:|
| 400 | 26.02 ms | 67.02 ms | 202.97 ms |
| 800 | 23.33 ms | 78.51 ms | 203.30 ms |
| 1600 | 21.28 ms | 65.92 ms | 203.29 ms |
| 3200 | 22.30 ms | 65.97 ms | 203.59 ms |
| 6400 | 24.30 ms | 65.96 ms | 203.25 ms |
| 12800 | 25.10 ms | 67.00 ms | 203.01 ms |

Shader pipelines are compiled before measurement. Times are not
interleaved across candidates and other sessions were compiling on the
shared machine; these results support large cost differences on this
adapter, not small percentage differences or cross-platform claims.
The [raw report](../../bench/noise-reduction-m2-ultra.tsv) includes every
quality sweep and the timing values.

## Checks and reproduction

The example's tests compare the independent CPU and GPU versions at ISO
100/3200/12800 and pyramid scales 1/0.5/0.125 (absolute RGB error below
0.0015 on the quantised test input). Repeated GPU renders must match
exactly. Irregular tiles, partial final cores and all image borders must
match whole-plane GPU output **exactly**, using only the 3/7/4-pixel
overlaps above. A separate queued-batch check catches scratch reuse
changing another tile's output. Tests also check noise reduction against
known clean structure, derive the wavelet band gains from the filters, and
check that ladder alignment recovers known shifts and exposure offsets.
They require a GPU adapter rather than silently skipping it.

```sh
cargo test --release --locked -p viewport-renderer --example noise_reduction_eval
cargo xtask raw-corpus --only X-T2 --offline
cargo run --release --locked -p viewport-renderer --example noise_reduction_eval -- \
  --out target/noise-evaluation --repeats 9 \
  --input fixtures/raw/fujifilm-gfx-50r-iso100-compressed.raf \
  --input "$HOME/Library/Caches/lysarkiv-raw-corpus/f756ad5be551a8b3e1b503a8a6f7e8e637fba519c0b0f8c79dd58e94b0287602.raf" \
  --input fixtures/raw/pentax-k10d-iso100.pef \
  --input fixtures/raw/nikon-z-50-iso250-14bit-lossless.nef \
  --full fixtures/raw/fujifilm-gfx-50r-iso100-compressed.raf
```

For a same-scene ISO ladder, add repeatable `--native <RAW>` arguments
(at least two frames with the same dimensions). This mode prints numbers
only and writes no images of those frames:

```sh
cargo run --release --locked -p viewport-renderer --example noise_reduction_eval -- \
  --out target/noise-evaluation --repeats 9 \
  --native ISO400.RAF --native ISO800.RAF --native ISO3200.RAF
```

Omit `--offline` to download the hash-pinned X-T2 through the existing
corpus runner. `--input` is repeatable and accepts other local RAW files;
they are only read, never uploaded by this program. `--full` is optional.
Timing requires timestamp-query support and fails explicitly if the GPU
cannot supply valid counters.

## Integration boundary

After this evaluation is reviewed and merged, the second PR will add the
six saved controls and their rendering/preview, import mapping, undo and
UI checks under V17 and settings schema 25. It must keep processes 1-16
unchanged, including today's automatic chroma NR. No control-demo step or
UI screenshot is needed for this evaluation-only PR. The user guide
continues to describe the unchanged application.
