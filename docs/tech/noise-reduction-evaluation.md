# Classical noise reduction: evaluation (#321)

This is the first of two PRs for #321. It adds an isolated experiment,
`viewport-renderer/examples/noise_reduction_eval.rs`, not a new rendering
path. No application defaults, controls, saved settings or process versions
change. RAW inputs are developed at **V16**. **V17** is reserved for the
follow-up integration, along with settings document schema 25; neither is
introduced here. The catalog component and library schema stay unchanged.

## Recommendation

Start the integration with the **joint bilateral** candidate. On this
machine it has the best measured balance of luminance error, retained
structure and cost. At simulated ISO 3200 with correlated noise, the four
photographs' median luminance error falls 21.2%, colour error falls 38.3%,
and 85.6% of the reference gradient remains. Its full-frame GPU span is
23.42 ms, against 69.87 ms for wavelets and 203.08 ms for patch NLM.

This is a recommendation between these **bounded implementations**, not
a finding that bilateral filtering is always better than wavelets or
NLM. NLM removes more colour speckle, but also more low-contrast structure,
and costs about 8.7 times as much on the full frame. Wavelets keep a little
more synthetic fine structure in white noise, but their white-noise band
thresholds fit correlated noise less well. Wider searches, different
wavelets and camera-specific noise calibration were not evaluated.

**Native high-ISO detail in hair, fabric and eyelashes is not established.**
The four-camera pages use added model noise, not native high-ISO captures.
The native X-T2 crop is ISO 400 and mostly flat; it is not evidence that
the algorithm preserves fine detail at ISO 12800. Real high-ISO photographs
are still a gate for the integration PR. None of these algorithms uses AI
or machine learning.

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
output luminance gradients onto reference gradients above 0.02 stops,
divided by their reference energy. It measures retained contrast, not
perceptual sharpness or freedom from artifacts. The outer eight pixels
are excluded from quality scoring, not from seam testing.

Four-camera medians, strength 1, **correlated simulated noise**:

| Simulated ISO | Candidate | Luminance error reduction | Colour error reduction | Reference gradient retained |
|---|---|---:|---:|---:|
| 3200 | Bilateral | 21.2% | 38.3% | 85.6% |
| 3200 | Wavelet | 15.2% | 33.1% | 82.7% |
| 3200 | NLM | 16.3% | 47.6% | 66.3% |
| 6400 | Bilateral | 27.2% | 40.2% | 79.0% |
| 6400 | Wavelet | 20.7% | 34.9% | 75.7% |
| 6400 | NLM | 29.6% | 51.7% | 55.8% |
| 12800 | Bilateral | 31.0% | 41.6% | 71.7% |
| 12800 | Wavelet | 24.4% | 36.0% | 68.7% |
| 12800 | NLM | 38.4% | 54.7% | 47.7% |

White-noise ISO 3200 medians are respectively 33.5/55.4/86.5% for
bilateral, 24.4/39.4/86.9% for wavelet, and 29.8/66.8/70.7% for NLM
(luminance error reduction / colour error reduction / gradient kept).
On the known-clean synthetic pattern at ISO 3200, white-noise gradient
retention is 84.8%, 88.5% and 73.3%; with correlation it is 85.1%, 85.2%
and 72.3%.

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
| Bilateral | 0.175 ms | 1.607 (1.583-1.806) ms | 23.42 ms | 25.59 (24.35-29.36) ms |
| Wavelet | 0.285 ms | 1.714 (1.699-1.804) ms | 69.87 ms | 74.41 (72.00-77.33) ms |
| NLM | 1.995 ms | 3.123 (3.097-3.285) ms | 203.08 ms | 205.47 (205.28-207.03) ms |

The single tile contains model-noisy synthetic pixels at ISO 3200. The
full-frame run actually develops and uploads **8256 by 6192** GFX pixels,
then executes the candidates on **221** tiles with 512-pixel cores,
16-pixel halos, and smaller edge allocations; it is not a tile-time
extrapolation. Full-frame pixels are the native ISO 100 capture, using
the same ISO-3200 filtering parameters. Preparation/upload took
1242.45 ms outside the timed span. There is no data-dependent early exit.
Timestamp readback is also outside the wall span.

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
known clean structure and derive the wavelet band gains from the filters.
They require a GPU adapter rather than silently skipping it.

```sh
cargo test --release --locked -p viewport-renderer --example noise_reduction_eval
cargo xtask raw-corpus --only X-T2 --offline
cargo run --release --locked -p viewport-renderer --example noise_reduction_eval -- \
  --out target/noise-evaluation --repeats 9 \
  --input fixtures/raw/fujifilm-gfx-50r-iso100-compressed.raf \
  --input "$HOME/Library/Caches/pwl-raw-corpus/f756ad5be551a8b3e1b503a8a6f7e8e637fba519c0b0f8c79dd58e94b0287602.raf" \
  --input fixtures/raw/pentax-k10d-iso100.pef \
  --input fixtures/raw/nikon-z-50-iso250-14bit-lossless.nef \
  --full fixtures/raw/fujifilm-gfx-50r-iso100-compressed.raf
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
