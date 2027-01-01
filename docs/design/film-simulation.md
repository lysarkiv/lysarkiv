# Exploration: spectral film simulation (#336)

**Status:** exploration report, for review. Nothing here is built
in the app. The prototype that produced the numbers is throwaway and is not
in the repository (see [The prototype](#the-prototype)). Follow-up issues
for the real feature are drafted, not filed.

#336 asks whether, and how, Lysarkiv should offer a physically based film
simulation as a look in Develop: choose a film stock and a print paper, set
the exposure, and the colour, grain and halation come out of the model. The
model is Andrea Volpato's [spektrafilm](https://github.com/andreavolpato/spektrafilm)
(Python). The questions are which engine to use, which data, how fast it can
be, where it sits in our pipeline, and how to keep the licences right.

## Contents

- [Summary](#summary)
- [The prototype](#the-prototype)
- [1. Engine: A or B](#1-engine-a-or-b)
- [2. More stocks](#2-more-stocks)
- [3. Applying it fast](#3-applying-it-fast)
- [4. GPU fit and tiles](#4-gpu-fit-and-tiles)
- [5. Grain](#5-grain)
- [6. Data and licences](#6-data-and-licences)
- [7. Where it sits in the develop pipeline](#7-where-it-sits-in-the-develop-pipeline)
- [8. The Film panel](#8-the-film-panel)
- [9. Speed](#9-speed)
- [10. How stocks and tables reach the app](#10-how-stocks-and-tables-reach-the-app)
- [11. The crate and where it lives](#11-the-crate-and-where-it-lives)
- [Step plan](#step-plan)
- [Open decisions](#open-decisions)

## Summary

- **Engine: B, our own port**, with Python spektrafilm as the test oracle
  and Negs's Rust crates as a second, faster oracle while we build it.
  Negs's engine (A) matches Python exactly, but the part #336 hoped to copy
  (`spektrafilm-math` and `-model`) is only the building blocks: the
  pipeline itself is in Negs's `spektrafilm-core`, 28,000 lines of app code
  (RAW reading, borders, lab scanners, dodge and burn), and its GPU crate
  owns its own wgpu 24 device. Reshaping that for our tiles, our grain and
  our GPU setup would make it a fork, so the "bring in their updates by
  hand" saving disappears. Our prototype port (B), written from the Python alone in
  about 4–5 hours, is about 2,500 lines of Rust. It matches Python within
  ΔE00 0.004 everywhere without grain, matches Python's grain strength
  within ±6%, and is faster on the CPU than Negs's engine.
- **Accuracy is not the deciding factor.** Both engines can match Python
  spektrafilm to well under one ΔE00 unit. What decides is structure: a
  colour part that works per pixel, spatial parts that work on a tile plus
  a margin, hashed random numbers, and shader code that runs on our own
  wgpu 30 device.
- **Licence.** The film code lives in its own crate, GPL-3.0-only with SPDX
  headers, behind a `film` cargo feature, as #336 decided. One new finding:
  spektrafilm's data licence asks that its name is not used in product
  branding without asking, so the crate needs another name or Andrea
  Volpato's OK (see [Decisions](#open-decisions)).
- **Spectral table: Athanor 2027**, licensed CC BY-SA 4.0 (see
  [section 6](#6-data-and-licences)). It replaces Arctic 2026 (beta04) in
  starter pack 1.1.0, with neutral print filters solved for Athanor.
  New looks use their pack's default table. Existing looks keep the table
  they were saved with, pinned by hash.
- **Speed.** On this Studio (M2 Ultra), Negs's GPU path renders 24 MP in 0.26 s and
  60 MP in 0.63 s with grain; our CPU port takes 1.6–4.0 s for 24 MP; Python spektrafilm takes 61 s for 24 MP. A GPU stage of
  our own, written for render-core, is the path to the targets in
  [section 9](#9-speed).

## The prototype

Throwaway, never merged, kept outside the repository in the session's
scratch folder. It renders Kodak Portra 400 on Kodak Portra Endura paper,
Fujifilm Velvia 50 (a slide film, scanned directly) and Ilford HP5 Plus on
Ilford Multigrade RC Deluxe grade 2, on three of our fixture RAWs
(`nikon-z-50-iso250-14bit-lossless.nef`, `fujifilm-x-pro2-iso500-compressed.raf`,
`canon-eos-5d-mark-ii-iso800.cr2`) and a grey ramp, through:

- **Python spektrafilm**, branch `experimental` at `28bf883` (8 July 2026),
  the reference. Its `main` (v0.3.3, `3bb2c2d`) is older and gives different
  colours (Negs measured up to 15 levels in 8 bits); Negs targets
  `experimental`, and so should we.
- **Option A:** a small program that drives Negs's crates at `ea63a40c`
  (`main` on 25 December 2026, just after v0.22.1) through their own pipeline, in three builds:
  f64 on the CPU, f32 on the CPU, and f32 on the GPU (Metal, wgpu 24).
- **Option B:** our own Rust port of the Python, written from the Python
  only, without reading Negs's or spektrafilm-rs's code.

All three read the same input: scene-linear Rec. 709 (sRGB primaries,
D65), decoded with LibRaw (rawpy) at camera white balance with no tone
curve, scaled so the log-average luminance is 0.18, resized to 1536 px on
the long side for the accuracy runs. Auto exposure is off everywhere. The
same input makes the differences come from the engines only; the real
adapter would feed our own render-core values (see
[section 7](#7-where-it-sits-in-the-develop-pipeline)). Every engine uses
the Arctic 2026 table, the choice at the time; the Hanatos table was
downloaded only for the comparison in
[section 10](#10-how-stocks-and-tables-reach-the-app).

Two settings:

- **core:** the colour model only: film exposure, density curves, DIR
  couplers (without their spatial spread), enlarger and filters, print,
  scan. No grain, halation, glare, coupler diffusion, lens blur, gamut
  compression or speed-up tables.
- **defaults:** spektrafilm's defaults: halation and scatter, coupler
  diffusion, input gamut compression (xy, inscribed hull) and output gamut
  compression (Oklch), but no grain or glare, which are random and are
  compared by eye.

ΔE00 is CIEDE2000 between the two sRGB results, per pixel, after clipping to
0…1.

## 1. Engine: A or B

### Accuracy

| Engine | Setting | Portra 400 → Endura | Velvia 50, scanned | HP5 Plus → MGRC grade 2 |
|---|---|---|---|---|
| A, f64 CPU | core | 0.000 / 0.000 | 0.000 / 0.000 | 0.000 / 0.000 |
| A, f64 CPU | defaults | 0.000 / 0.000 | 0.000 / 0.000 | 0.000 / 0.000 |
| A, f32 CPU | core and defaults | 0.000 / 0.000 | 0.000 / 0.000 | 0.000 / 0.000 |
| A, f32 GPU (wgpu 24, Metal) | core and defaults | 0.000 / 0.001 | 0.000 / 0.000 | 0.000 / 0.001 |
| B, f64 CPU | core | 0.002 / 0.004 | 0.001 / 0.003 | 0.002 / 0.004 |
| B, f64 CPU | defaults | 0.002 / 0.004 | 0.001 / 0.003 | 0.002 / 0.004 |

Each cell is mean / max ΔE00 against Python, over the three photos (1.5 MP
each) and the grey ramp. A matched Python once two Negs-only data features
were mirrored in the Python run; they matter for anyone loading Negs's
profiles (see [section 2](#2-more-stocks)):

- **Per-stock coupler presets.** Negs's `presets/couplers.toml` adds DIR
  coupler values for the stocks it converted from Fotufilm (Velvia 50's are
  the class default × 0.696, "so the DIR pre-correction does not fold").
  Without them Velvia 50 is off by mean ΔE00 1.9–3.5, max 12.8.
- **`default_development_time`.** HP5 Plus carries three development times
  (6.5, 9.5 and 14 minutes) and a Negs-only default of 6.5. Python ignores
  the field and takes the middle one, 9.5: mean ΔE00 2.6–2.8, max 5.4.

One more difference showed up and is worth keeping: when the input has
negative values (out-of-gamut colours from a camera matrix, or resampling
ringing), Python and Negs treat them differently, up to ΔE00 16 on those
pixels. The adapter must clip or gamut-map its input before the film stage
so the engine never sees negative light. The tables above use inputs
clipped at 0.

### What option A really is

#336 assumed A means copying `spektrafilm-math` and `-model` and writing
thin glue. The code says otherwise:

| Negs crate | Lines (Rust and WGSL) | What it holds |
|---|---|---|
| `spektrafilm-math` | 7,175 | Interpolation, spectral helpers, FFT convolution, colour spaces, numpy-compatible random numbers, `.npy` reading |
| `spektrafilm-model` | 3,878 | Density curves, couplers, grain, diffusion, glare, emulsion; **depends on `spektrafilm-gpu`**, whose default feature pulls in wgpu 24 |
| `spektrafilm-core` | 28,187 | **The pipeline**: profile loading, spectral service, enlarger, the film, print and scan stages, colour references, neutral filters, presets, gamut compression, tiled export, plus app features (prep, lab scanners, film edges, heal, dodge and burn, borders). Depends on `spektrafilm-io` |
| `spektrafilm-io` | 17,646 | RAW reading (rawler 0.8, LibRaw on macOS), image files, fonts for borders |
| `spektrafilm-gpu` | 14,032 | wgpu 24 and CUDA backends; creates and owns its device |
| `spektrafilm-shaders` | 4,764 | WGSL |

So the smallest working A is math, model and the render half of core
(roughly 15,000 to 20,000 lines), cut free from io, with its own GPU stage
written for our device. Other facts:

- **It has moved a long way from spektrafilm-rs.** math grew from 4,013 to
  7,175 lines, model from 1,855 to 3,878, core from 8,946 to 28,187. In
  October 2026 Negs switched its reference from Python `main` to
  `experimental` (`docs/upstream-sync.md`), and has a parity runner
  (`scripts/parity/`) that checks every stage within 4.4e-8.
- **It is an app's inside, not a library.** No crates.io release, no
  stable interface, frequent releases (0.21.0 on 29 November, 0.22.1 on
  20 December),
  and `Pipeline` takes a whole app parameter struct (`RuntimeParams`, with
  RAW white balance, lens corrections, borders and vignette).
- **Its structure is not ours.** Its grain has two paths: numpy-exact
  sequential random numbers (matches Python, not tile-safe) and per-pixel
  PCG32 streams keyed by global position (tile-safe). Its tiled export adds
  a halo per spatial effect and passes frame-wide values (auto exposure,
  grain sharpening sums) into each tile. Its GPU path owns the wgpu device
  and runs whole frames.

### Comparison

| | A: copy Negs's crates | B: our own port |
|---|---|---|
| Accuracy against Python | Exact (above) | Within ΔE00 0.004 (above); grain matches statistically (section 5) |
| Code to own | ~15,000–20,000 lines of someone else's Rust, then reshaped | About 2,500 lines for everything but glare, already split into plan, per-pixel and spatial parts |
| Structure | Whole-frame app pipeline; reshape for tiles, hashed grain, our GPU device | Built for colour-per-pixel, spatial-with-margin, hashed grain and shader code from the start |
| Updates | By hand, from a fast-moving app; after reshaping, each update is a port of a diff | By hand, from Python `experimental`, with the parity tests; Negs is the same work for them |
| GPU | wgpu 24, owns the device; rewrite for wgpu 30 and our render-core | Write the shaders once, for our device |
| Licence | GPL-3.0-only, credits Noah Haasis, turbasvin and Andrea Volpato | GPL-3.0-only (a translation of spektrafilm), credits Andrea Volpato |

**Recommendation: B.** Port the Python, structured for our renderer, and
use two oracles: Python spektrafilm at a pinned `experimental` commit for
the reference values, and Negs's f64 engine (run outside our repo, as in
the prototype) for fast intermediate checks while porting. Keep the
mirrored data features (coupler presets, default development time) so
Negs's converted profiles render the same as in Negs. If a future Negs
release splits a real library crate out of its app, revisit.

## 2. More stocks

**spektrafilm's own** (`experimental` `28bf883`): 31 profiles, all CC BY-SA
4.0. Still colour negatives (Portra 160/400/800 and the two pushes, Gold
200, Ektar 100, UltraMax 400, Fujifilm C200, Pro 400H, Superia X-TRA 400),
slides (Provia 100F, Velvia 100, Ektachrome 100, Kodachrome 64), cine
negatives (Vision3 50D, 200T, 250D, 500T, Verita 200D), B&W (Double-X
negative 5222 and Tri-X reversal 7266, both cine), and papers and print films
(Portra Endura, Endura Premier, Supra Endura, Ultra Endura, Ektacolor Edge,
Fujifilm Crystal Archive type II, Kodak 2383, 2393 and 2302 for B&W).
There is **no still B&W negative and no Velvia 50** upstream.

**Negs's extras** (`data/CHANGELOG.txt`): 24 colour and 5 B&W films
converted from Fotufilm (Velvia 50, HP5 Plus, FP4 Plus, Delta 3200, T-MAX
100, Acros 100 II, Portra 400NC/VC, CineStill and others), two profiles
Negs made from datasheets (Tri-X 400 in D-76, Ilford MGRC Deluxe grade 2),
six extra papers and print films (four Fujifilm Eterna-CP, Agfa CP30,
Ilford MGRC), and more neutral-filter entries: 59 profiles beyond
upstream's 31, 90 in all.

- **They load in an engine built for 28bf883**, unchanged, if the engine
  also reads what the profiles depend on outside the profile file:
  per-stock coupler presets (`presets/couplers.toml`), grain presets
  (`presets/grain.toml`), neutral print filters per stock and paper
  (`filters/neutral_print_filters.json`), and the Negs-only fields
  `default_development_time` and, in metadata, `approximate`,
  `estimated_development_times` and `manufacturer_data`. Without the first
  two, colours are wrong by several ΔE00 (measured above).
- **Python only warns about fields it doesn't know and carries on.** That
  is how a Negs profile renders wrong colours there without failing. Our
  loader should refuse unknown data fields (see
  [section 10](#10-how-stocks-and-tables-reach-the-app)).
- **Where Fotufilm's profiles come from.** Fotufilm's `SOURCE_ASSETS.json`
  gives each stock's source. 37 of its 52 stock files say their curves are
  digitised from a named datasheet: Portra 400 from Kodak E-4050, Velvia 50
  from Fujifilm AF3-0221E2, HP5 Plus from Ilford's technical information of
  November 2018. The rest (LomoChrome, CineStill 400D, Aerochrome, Infrared
  Color, Phoenix and others) are modelled from sample photos; Negs marks
  those `manufacturer_data: false` and "approximate".
- **Take them from Negs's conversions**, not straight from Fotufilm. Negs
  did the real work of fitting Fotufilm's curves to spektrafilm's model
  (norm_cdfs sub-layers, sensitivity rebalancing, coupler scaling, per-stock
  spectral windows; its `docs/adding-film-stocks.md` has eleven steps).
  Converting them ourselves would repeat that.

**First offer:** a starter pack from spektrafilm's own profiles:
Portra 400, Gold 200 and Ektar 100 on Portra Endura, Provia 100F scanned,
and Double-X on 2302, so there is one slide and one B&W. Velvia 50, HP5
Plus and the other Fotufilm stocks come in a film pack.

## 3. Applying it fast

Negs's measured numbers (`docs/benchmarks.md`, Negs 0.10 on an M1 Pro):
24.5 MP renders in 0.9 s on the GPU (f32) against 13.2 s on the CPU (f64),
and 60.5 MP in 2.1 s against 35.3 s. Its GPU against CPU check
(`docs/gpu-vs-cpu-quality.md`) found f32 enough everywhere: after fixing
blur and coupler approximations (not precision), the worst pixel is ΔE00
0.19. Our prototype agrees: Negs's GPU path is within 0.001 of Python.

| Negs idea | Fits us? | Why |
|---|---|---|
| GPU-first export, f32 | Yes | Our final renders already run on the GPU (render-core). f32 is accurate enough, measured twice. |
| Render only the visible pixels while dragging | Already ours | Our viewport renders visible tiles from the develop pyramid. The film stage just has to work per tile (section 4). |
| Speed-up tables for the enlarger and scanner (17³) | Maybe, measure first | spektrafilm has them too (`use_enlarger_lut`, `use_scanner_lut`). On the GPU the full spectral maths per pixel may already be fast enough; adopt only if our own benchmark shows a gain. |
| Bake the whole colour part into one 3D LUT for previews | Only partly | The DIR couplers' spatial spread sits between two per-pixel steps, so the colour part is not a single function of the pixel (section 4). Two tables (before and after the couplers' blur) would work; one table only with coupler diffusion off. |
| Stock previews on the current photo | Yes, in the main view | Hover or navigate the Film list; use the same draft and settled renderer as Film's sliders (#510). |
| Grain previews scaled to match the export (`docs/grain-preview-scale.md`) | Yes | Same problem as our zoomed-out previews: scale grain size with the preview and raise its strength so the downsampled RMS matches (Negs: within 1–3%). |
| Reuse GPU scratch buffers (`docs/memory-scratch-reuse.md`) | Yes, in the GPU stage | Halved full-frame allocations for Negs (8.8 → 5.8 GB at 60 MP). |
| Lab-scanner looks (Frontier, Noritsu, Neutral) | Later | Neutral and Noritsu are Negs's own parametric models. Frontier uses a 33³ table from NegPy (GPL-3.0, commit `95003af8`), said to come from Fujifilm's Frontier software; where that data came from needs checking before we ship it. |
| A smaller working size for export | No | We render at full size; that is what export is for. |

## 4. GPU fit and tiles

**What moves into render-core.** The whole model is short loops over 81
wavelengths and a few 1-D curve lookups per pixel, plus Gaussian and
exponential blurs. That maps onto compute shaders in our final-render
path: one pass for film exposure and development, the couplers' blur,
one pass for the couplers' effect and the print and scan, then halation
and grain. We write the WGSL for our own device (wgpu 30); Negs's 4,800
lines of WGSL show the size of the job, but we don't copy them under B.

**The order of per-pixel and spatial steps.** This is the main design
constraint:

1. per pixel: spectral upsampling, linear film exposure;
2. **spatial: camera diffusion, then halation and scatter** (blurs of the exposure);
3. per pixel: development through the density curves;
4. **spatial: DIR coupler diffusion** (blur of the developed density);
5. per pixel: coupler correction, development at the corrected exposure;
6. **spatial: grain** (on film density);
7. per pixel: enlarger, print exposure, print development, scan, output
   gamut compression;
8. **spatial: the scanner's unsharp mask** (scanner glare is not ported);
9. per pixel: encode.

The B prototype confirmed this order. So "colour per pixel" is really four per-pixel blocks with spatial steps
between them. The crate interface has to expose that sequence, not one
colour call and one spatial call (section 11).

**Margins.** The spatial effects are sized in micrometres of film, so their
pixel size depends on the frame (35 mm film over 6,000 px is 6 µm per
pixel; at 9,504 px it is 3.8 µm). The halation's first bounce has σ = 65 µm
(11–17 px) and grows with each bounce; the coupler diffusion has a 20 µm
core and a 200 µm exponential tail (33–53 px). Negs's `required_halo` uses
5.5 σ for wide kernels, so a tile may need a margin of 200–300 px.
spektrafilm's blurs are recursive (Young–van Vliet) filters with infinite
reach, so tiles only approach the whole image as the margin grows: in the
B prototype, 512 px tiles of a 1536 px image differed from the whole image
by ΔE00 0.078 with a 32 px margin, 0.002 with 96 px and 0.000 with 256 px.

Camera diffusion fits spektrafilm's default Black Pro-Mist kernel with
weighted separable blurs so it can use the same CPU and GPU blur passes.
The wider blurs run on a half- or quarter-resolution grid aligned to the
frame, not the tile. Its reach is seven widths of the widest diffusion
blur, plus the grid's sampling reach; the margin adds only the part of it
the later steps' margins do not already cover, and at least half of it
(`Plan::diffusion_reach`). At zero strength the
step adds no margin or blur passes. Enlarger diffusion is still unported:
it would need a separate print exposure step before print development.
At 60 MP the widest blur's σ is about 150 px, so a full-quality margin is
about 600 px. For
export tiles (2,048 px) that is fine. For small preview tiles it is not;
there, the wide, smooth blurs (halation, coupler tail) can be computed once
per frame at a low resolution and sampled by each tile, which keeps tiles
consistent.

**Frame-wide values.** Some steps look at the whole frame: auto exposure
(we don't use it; exposure is the user's, set once when a film is chosen by the brightness match or, for slides, a light meter at the film's speed, see [Film stage](../tech/film-stage.md)), halation's highlight boost
(normalised by the frame's maximum; drop it or compute the maximum in a
first pass, as our histogram does), and grain sharpening renormalisation
(Negs passes frame sums into each tile). Each needs a first pass over the
develop pyramid, or a fixed value recorded in the edit.

**Deterministic.** With hashed random numbers (section 5) and the
low-resolution blur fields computed from the frame, a tile gives the same
result as the whole photo.

## 5. Grain

spektrafilm's grain is physical: each of the three dye layers has three
sub-layers of particles; the number developed at each pixel is drawn from
Poisson and binomial distributions of the density, blurred by the dye
clouds, then sharpened in the log domain. Our #265 grain is luminance value
noise in display space at the end of the pipeline, built for presets.

- **Keep their model, use our random numbers.** Confirmed. Replace numpy's
  sequential generator with a hash of (pixel position in the full frame,
  layer, sub-layer, seed), as #265 does with MurmurHash3's finaliser and
  Negs's tiled path does with per-pixel PCG32. The result then matches
  Python statistically (grain RMS and spectrum), not pixel for pixel; the
  tests check statistics.
- **Tried in the B prototype** (hashed per-pixel random numbers, about 400
  lines). On a grey-step chart, grain strength (standard deviation per
  step) is within ±6% of Python on every mid-tone step for Portra 400 and
  HP5 Plus (median ratio 1.00); the grain's frequency spectrum is within
  about ±15%; the mean colour moves by ΔE00 0.05 at most. With tiles, the
  grain itself is exactly the same as the whole image; only the long
  halation and coupler blurs differ a little (ΔE00 0.003 with a 256 px
  margin).
- **One whole-image step:** the grain's unsharp mask divides by a sum over
  the whole image, to keep the average density. The factor is 0.9993 to
  0.99999, so we leave it out.
- **Two things to watch:** Negs's HP5 Plus profile has four sub-layers
  while spektrafilm's grain settings give three sizes, so Python grain
  crashes on it (we repeat the last size); and Python's binomial sampler
  loops about 5,000 times per pixel when a probability is close to 1,
  which is why Portra grain is slow in Python. Our sampler returns at once.
- **The seed** is the RAW's content fingerprint, as in #265, so the same
  photo always gets the same grain.
- **With a film look, our #265 grain defaults to off**; both stay
  available.
- **Negs 0.22's extras:** luma grain (couples the three layers so colour
  grain looks more like real film's mostly-neutral grain) is worth having
  and cheap. Clump variation and range (multi-scale clumps) are worth it
  later; they widen the margin. Sparkle (sparse bright specks at matched
  RMS) is a taste feature; leave it out at first.

## 6. Data and licences

**Code.**

| Project | Licence as stated | Notes |
|---|---|---|
| spektrafilm (Python) | `LICENSE`: GNU GPL version 3 text; README and `pyproject.toml`: "GPLv3" | `CITATION.cff` says `GPL-3.0-or-later`, which conflicts with the README. Treat it as GPL-3.0-only, as #336 decided; Andrea Volpato could settle it. |
| spektrafilm-rs | `license = "GPL-3.0"` (the old SPDX name for GPL-3.0-only) | |
| Negs | `GPL-3.0-only` | Only relevant if we copy code (option A). |
| Fotufilm | Apache-2.0 for code | Its profiles are CC BY-SA 4.0. |

So, as #336 decided, the film crate is **GPL-3.0-only** under A or B, with
`license = "GPL-3.0-only"`, SPDX headers on every file and its own
`LICENSE`; the rest of the project stays GPL-3.0-or-later. Not legal advice.

**Data.** spektrafilm's `data/license/SPEKTRAFILM_LICENSE.txt` (CC BY-SA
4.0, "Preamble v1.1") covers the profiles "and all direct derivatives of
the profiles, such as copies in other projects, LUTs". It asks:

- keep that file unchanged, and record changes in a `CHANGELOG.txt` shipped
  with the files;
- credit "spektrafilm by Andrea Volpato,
  https://github.com/andreavolpato/spektrafilm, Licensed CC BY-SA 4.0" on
  every copy, and "Modified by …" when changed, in any form (a `.cube`
  header, an About screen);
- beyond the licence, as requests: credit spektrafilm in docs and credits;
  **"Don't use 'spektrafilm' or my name in product branding without
  asking"** (factual reference such as "uses spektrafilm profiles" is
  welcome); don't sell the LUTs as a pack; don't train commercial AI
  models on them.

The README still mentions an older "commercial use, free share, no resale"
LUT licence; the file it links to is now the CC BY-SA text above, which is
what applies.

Fotufilm's profiles are CC BY-SA 4.0 by MUAStudio Inc.: credit "Fotufilm"
with a link to https://fotufilm.com, keep the copyright notice and say what
changed. Negs's conversions of them are CC BY-SA 4.0 too, and Negs keeps a
`CHANGELOG.txt` that does exactly this.

**Spectral tables.**

| Table | Source | Licence | Ship? |
|---|---|---|---|
| Arctic 2026 (beta04) | spektrafilm `experimental` data | Not confirmed (`NOASSERTION` in packs) | In older starter packs and other packs |
| Mallett 2019 | spektrafilm `experimental` data, from Mallett and Yuksel's 2019 paper | Not confirmed (spektrafilm's README says CC BY-SA 4.0) | In a pack |
| Athanor 2027 v1.0 | [Paulo Cunha Martins - Alchemy Color (Athanor 2027)](https://github.com/alchemy-color/athanor) | CC BY-SA 4.0 (`LICENSE-DATA.md`) | Default and only table in starter pack 1.1.0; also in Negs stocks |
| Hanatos 2025 | hanatos (vkdt), via spektrafilm | None stated | No. Add-from-file only, or regenerate with vkdt's BSD-2 tools |

Arctic and Mallett carry no licence line of their own: their `.toml`
sidecars name only the method. spektrafilm's README says "JSON profiles
and LUTs are CC BY-SA 4.0" and Negs ships them under that licence, but the
licence file itself names only the profiles and their derivatives. The
enlarger filter curves (Schott KG3, a Canon lens, Thorlabs dichroics) are
manufacturers' measured curves that spektrafilm collected, and no licence
covers them clearly either. So the packs mark both `licence =
"NOASSERTION"` (no claim made) in `SOURCES.toml`. These files are fine for
our own private use and testing; their licence must be confirmed (or the
files replaced) before any public release. The courtesy note asks Andrea
Volpato.

**Notice plan.**

- *The crate:* `LICENSE` (GPL-3.0), a `README` and `CREDITS.md` naming
  Andrea Volpato (model), and, where an idea or data convention came from
  them, Noah Haasis (Negs) and turbasvin (spektrafilm-rs), as their
  CITATION and notice files ask. No profile data in the crate.
- *A film pack:* each upstream licence file unchanged
  (`SPEKTRAFILM_LICENSE.txt`, `FOTUFILM_LICENSE.txt`, Athanor's), a
  `CHANGELOG.txt`, and a `SOURCES.toml` recording each file's origin
  (repository, commit, path, SHA-256, authors, licence).
- *The app:* About ▸ Credits lists the film code and every installed
  pack's credits; the Film panel shows the credit line of the stock, paper
  and table in use.
- *Exported photos:* no obligation (both licences say rendering a photo
  imposes nothing).
- *Exported LUTs* (not planned): a LUT of a film look is a "direct
  derivative", so it is CC BY-SA 4.0 and its header carries the credit
  lines.
- *Names:* film names (Kodak Portra, Ilford HP5 Plus) only describe the
  stock: no logos, no suggestion of endorsement.

**Courtesy.** Before anything goes public, tell Andrea Volpato and Noah
Haasis what we're building, that it's written with AI agents and checked
against Python spektrafilm, and how we credit them; ask Andrea about the
crate's name, the spectral tables' licence and, optionally, "or later".
No promises of support.

`docs/legal/dependency-policy.md` has a "Film simulation review" entry
with these findings (#476).

## 7. Where it sits in the develop pipeline

```mermaid
flowchart LR
    raw["RAW decode, demosaic"] --> wb[White balance, exposure, highlight recovery]
    wb --> tc["Black & white, tone and colour controls"]
    tc --> clip[Clip or gamut-map to non-negative]
    clip --> film["Film stage: film exposure, halation, development, couplers, enlarger, print, scan, grain"]
    film --> lut[LUT, Display input]
    lut --> curve[Tone Curve]
    curve --> grade[Colour Grading]
    grade --> grain265["Grain (#265), off by default with a film look"]
    grain265 --> vig[Post-crop vignette]
    vig --> out[Display / export]
    tc -. "no film look" .-> base[Base curve, sRGB] --> lut
```

- **Input:** scene-linear Rec. 709 after white balance, exposure, highlight
  recovery and the tone and colour controls, the same point that feeds an
  F-Log LUT today ([LUTs](../tech/luts.md)). The film stage **replaces**
  the camera profile's look table and our base tone curve: the film and
  paper are the tone curve. Its output is display-referred sRGB, or
  Display P3 for a Display P3 export, so colours inside P3 but outside
  sRGB are kept up to the file's encoding.
- **Still adjustable before it:** white balance, exposure, highlights and
  shadows, HSL and the other scene-linear controls (they change what the
  film sees, as a filter on the lens would). **After it:** a Display LUT,
  the Tone Curve, Colour Grading, sharpening, our grain and the vignette.
- **Crop:** film sizes (grain, halation) are relative to the whole frame,
  like a real negative, so cropping doesn't make grain bigger. The film
  stage works on the uncropped frame; crop applies after it, as now.
  *As built (#479):* sizes follow the whole developed frame (35 mm across
  its long edge), but the film renders the cropped frame, so halation does
  not reach in from outside the crop. See
  [Film stage](../tech/film-stage.md#film-stage-rendering-a-film-look-479).
- **Presets:** a preset can carry a film look (stock, paper, settings, and
  the data hashes), like it carries a LUT reference.
- **Process version (#199):** the edit records the model version (the
  pinned spektrafilm commit our port matches, and our crate version), the
  stock, paper and table with the SHA-256 of each file, and every Film
  setting. A newer model or pack never changes an existing photo: an old
  edit keeps rendering with the data it names, or shows "missing" if that
  data is gone. *As built (#478):* see
  [Film look](../tech/film-look.md#film-look-the-edit-model-478). The
  table is pinned by its `.npy`, the stock's pack presets as one more
  hash, and the neutral print filters are recorded in the edit.
- **Lightroom and XMP:** no equivalent. Lightroom export and XMP sidecars
  leave the film look out (and say so); image exports bake it in.
- **Without the `film` feature:** a photo with a film look opens, shows
  "Film simulation not available in this build" in the Film panel, renders
  without the film stage (base curve instead), and keeps its settings
  untouched.

## 8. The Film panel

```
┌ Film ─────────────────────────────── [on] ┐
│ [Filter films                   ]        │
│ ┌─────────────────────────────────────┐  │
│ │ ▾ Favourites                        │  │
│ │   ✓ Kodak Portra 400         Endura │  │
│ │ ▾ Starter                            │  │
│ │     Fujifilm Provia 100F    Scanned │  │
│ └──────────────────╍╍╍────────────────┘  │
│ Output [Kodak Portra Endura    ▾]         │
│ Camera exposure   ──────●────  +0.0 EV    │
│ Print exposure    ─────●─────   0.0       │
│ Filtration  Y ────●──── 0   M ────●──── 0 │
│ Grain             ───●───────  50         │
│ Halation          ──●────────  1.0        │
│ Diffusion         ●──────────  0          │
│ spektrafilm by Andrea Volpato, CC BY-SA   │
└───────────────────────────────────────────┘
```

- Choosing a stock selects its usual paper (the profile's `target_print`);
  the paper stays changeable. Slides default to "Scan".
- Stocks are grouped by pack with a filter and a separate Favourites
  group. The app remembers favourites, sort order and list height.
- Rest the pointer on a stock or highlight it with the arrow keys to
  preview it on the photo. Click or press Enter to choose it. Nothing is
  recorded until you choose.
- Filtration is the enlarger's Y and M shift from the neutral filter, in
  Kodak CC units.
- The credit line names the stock's, paper's and table's sources.
- Missing data: "Portra 400 (pack 'Negs stocks' 0.23.0-1df3b85) is not installed",
  settings kept, photo rendered without the film stage.

## 9. Speed

**Targets** (on Apple Silicon):

- *Interactive preview:* a screen-sized view (about 2–4 MP of visible
  tiles) updates in under 50 ms while dragging a Film slider, on the GPU.
- *Export:* 24 MP in under 1 s and 60 MP in under 2.5 s on the GPU, at
  least as fast as Negs's published numbers on an M1 Pro; the CPU
  reference within 2× of Negs's CPU.

**Measured** on this Studio (Apple M2 Ultra, 24 CPU cores, 76-core GPU),
Portra 400 on Endura, rendering only (no file reading or writing):

| Engine | Setting | 24 MP (6000 × 4000) | 60 MP (9504 × 6336) |
|---|---|---|---|
| Python spektrafilm, CPU, f64 | core / defaults / grain | 61 s / 61 s / 79 s, 55 GB peak memory | Not run: it would need about 140 GB |
| A (Negs), CPU, f64 | core / defaults / grain | 2.4 s / 8.5 s / 7.7 s | 5.9 s / 9.6 s / 20.2 s |
| A (Negs), CPU, f32 | core / defaults / grain | 3.2 s / 3.7 s / 7.2 s | 5.8 s / 8.7 s / 19.2 s |
| A (Negs), GPU, f32, wgpu 24 | core / defaults / grain | 0.16 s / 0.21 s / 0.26 s | 0.36 s / 0.49 s / 0.63 s |
| B (ours), CPU, f64 | core / defaults / grain | 1.6 s / 2.8–3.3 s / 4.0 s | 3.9 s / 6.9–7.5 s / 9.9 s, 12 GB peak memory |
| B (ours), GPU, f32, wgpu 30 (film-gpu) | core / no grain / grain | 0.07 s / 0.21 s / 0.25 s | 0.18 s / 0.83 s / 0.93 s |

Negs's published numbers (M1 Pro, Negs 0.10, defaults with LUTs on):
24.5 MP 0.9 s GPU / 13.2 s CPU f64; 60.5 MP 2.1 s / 35.3 s; Python
spektrafilm on the same machine (`docs/benchmarks.md`).

- Best of three runs, the speed-up tables off (full spectral maths per
  pixel). The Studio was shared with another lane's build during some runs
  (load 10–25 on 24 cores), so CPU numbers can be up to 30% slow; B's were
  measured on an idle machine.
- Negs's GPU path already beats the export targets by 3–4×, and its GPU
  times include copying the image to and from the GPU, which our renderer
  would avoid.
- Our CPU port (B) is faster than Negs's CPU path and faster than
  Python (18–38×), without any tuning; it keeps full-frame f64 planes, which is why
  60 MP takes 12 GB. The CPU path is the reference and the fallback, not
  the interactive path.
- The interactive preview target needs the GPU stage: at Negs's GPU speed,
  a 3 MP view takes about 20–35 ms (scaled from the 24 MP times).
- Our GPU stage (film-gpu) renders a 3 MP preview with everything on in
  about 29 ms and a 4 MP preview in about 37 ms, including copying the
  image in and out; a new plan after a slider move takes about 3 ms on the
  CPU (the first plan in a process about 10–15 ms).

## 10. How stocks and tables reach the app

Three ways in, all through the same loading and checking code.

**Starter pack.** Version 1.1.0 has the starter set from section 2 (five
stocks, two papers) and one table, Athanor 2027. It is installed by hand
(Settings ▸ Add Film Pack…), not built into the app. Its neutral print
filters are solved for Athanor when the pack is built and stored beside
the table.

**Which table.** We chose Athanor 2027 because it has a clear CC BY-SA 4.0
licence and uses the same file format as Arctic. The
[Athanor benchmarks](https://github.com/alchemy-color/athanor) compare
both tables against measured spectra and 17 real negatives. Athanor was
not materially worse in the reported tests: skin error was 0.023 vs
0.063 stops, Munsell 0.102 vs 0.100, and natural objects 0.176 vs 0.193.
Near-neutral roughness was 2.9 vs 10.2, and film-frame error was 0.037 vs
0.039 RMS density (Athanor vs Arctic).

**Earlier Arctic decision.** We compared a grey ramp from −5 to +4 EV
through four stock and paper pairs, and our three photos:

| Stock → paper | Hanatos: mean grey chroma (EV −3…+2), a\*/b\* at mid-grey | Arctic, Mallett, Athanor (equal on greys) |
|---|---|---|
| Portra 400 → Portra Endura | 1.04, 0.0/0.0 | 0.84, 0.0/+0.2 |
| Gold 200 → Crystal Archive II | 2.62, 0.0/0.0 | 2.60, +0.1/−0.3 |
| Ektar 100 → Endura Premier | 2.59, 0.0/0.0 | 2.81, −1.6/−1.7 |
| Provia 100F, scanned | 0.55, 0.0/+0.1 | 0.73, −0.2/−0.1 |

- Only Hanatos prints mid-grey exactly neutral: **spektrafilm's neutral
  print filters were tuned with the Hanatos table.** The three reflectance
  tables give the same greys as each other.
- Solving the filters again for Arctic (spektrafilm's own
  `solve_neutral_filter_shifts`, 0.1 s per pair) gives shifts of at most
  1.6 CC units and mid-grey exactly neutral (a\* 0.00, b\* 0.00) for all
  three negative pairs.
- On the photos, the tables differ in saturated colours. Against Hanatos,
  mean ΔE00: Arctic 1.7–2.6, Mallett 2.1–3.0, Athanor 1.6–3.2. Arctic is
  closest on average and comes from spektrafilm itself.
- That led to Arctic 2026 (beta04) with re-solved filters in starter pack
  1.0.0. The photo comparison measured closeness to Hanatos, not accuracy
  against measured spectra or real negatives. Hanatos is not ground truth.

**Film packs.** A folder or `.zip`, added in Settings, from our profiles
repository (like `raw-samples` in #402) or elsewhere:

```
negs-stocks-0.23.0-1df3b85/
  pack.toml                 format = 1, name, version, model = "spektrafilm-28bf883"
  profiles/*.json           spektrafilm profile format
  presets/couplers.toml     per-stock DIR coupler values
  presets/grain.toml        per-stock grain values
  filters/neutral_print_filters.json
  filters/heat_absorbing/, lens_transmission/, dichroics/   enlarger curves
  luts/spectral_upsampling/*.npy + *.toml   (optional)
  SPEKTRAFILM_LICENSE.txt   unchanged
  FOTUFILM_LICENSE.txt      unchanged
  CHANGELOG.txt             every change from upstream
  SOURCES.toml              per file: repository, commit, path, sha256, authors, licence
```

What a pack needs beside the profile JSON is exactly what the prototype
showed: coupler presets, grain presets, neutral filters, and the
development-time default. `pack.toml` names the profile format version it
was written for.

*The format as built (#476).* The full description is in the profiles
repository's README (`lysarkiv/film-profiles`). In short:

- Every file except `pack.toml` and `SOURCES.toml` keeps spektrafilm's own
  path and file format, so the same loader reads spektrafilm's data folder
  and a pack. A zip holds one folder, named `<id>-<version>`.
- `pack.toml` also has the credit lines to show (`credits`), the default
  table, and `neutral_solved_for`: the table the neutral filters were
  solved with. If the table in use differs, the app solves them again.
  spektrafilm's and Negs's filters say `hanatos2025`; starter pack 1.1.0
  says `athanor2027` (1.0.0 said `arctic2026beta04`).
- The enlarger curves are spektrafilm data too: the default `TH-KG3` lamp
  reads Schott KG3, `TH-KG3-L` adds a lens curve. The Thorlabs dichroics
  are optional (the default enlarger uses analytic ones). Their licence is
  not confirmed (see section 6).
- `SOURCES.toml` gives each file's licence as SPDX. `NOASSERTION` means not
  confirmed, and then `licence_note` says why.
- A reader refuses a file that is not in `SOURCES.toml` or whose SHA-256
  differs.
- The original three packs were the starter pack (7.3 MB; 3.2 MB zipped),
  spektrafilm's 31 profiles, and the 90 that Negs ships (commit 1df3b85,
  after 0.23.0). In starter pack 1.0.0, solving the filters for Arctic moved
  them by at most 1.02 CC (Ektar 100 on Portra Endura) and brought mid-grey
  a\* and b\* to 0.00.

**Add from file.** Any spektrafilm profile (`.json`) or table (`.npy` and
`.toml`) that people download themselves, like adding a LUT; also the way
to use a file we can't redistribute, such as the Hanatos table.

- *Neutral print filters:* a downloaded stock usually has no filter values
  for the chosen paper. The app solves them (the grey-balance step above,
  0.1 s) for each stock, paper and table, caches them by the three
  files' hashes, and records them in the edit.
- *Format versions:* the profile has a `metadata.version` field but the
  layout changes without it changing (Negs 0.22.1 fixed the axis order of
  `density_curves_layers`). The loader checks shapes (81 wavelengths, 380
  to 780 nm in 5 nm steps; 256-point log-exposure grid; one or three
  channels; matching development-time columns), refuses unknown data
  fields, and says which field it can't read, rather than render wrong
  colours.
- *Untrusted input:* parse with limits, as for RAW and `.cube` files: at
  most 2 MB per profile, 16 MB per table, finite numbers only, no
  allocation before the size is known, fuzzed.
- *Stable edits:* copy the file into the app's data folder (`Film/`, beside
  `LUTs`), reference it by SHA-256, keep its name for display.
- *Credits:* the profile's own `metadata` (copyright, licence, citation)
  is shown as its credit line; a file without a licence is marked
  "licence unknown, for your own use".

## 11. The crate and where it lives

**Two layers.**

- **The film crate** knows nothing about Lysarkiv: linear RGB in a stated
  colour space in, the print or scan out. It loads spektrafilm profiles,
  presets and tables; no RAW reading, files, UI or GPU device.
- **Our adapter**, in render-core: where it sits, our tiles and preview
  cache, our GPU setup, our seed, the edit history, the Film panel, the
  pack installer and the Lightroom export rules.

**Interface sketch** (the B prototype tried a first version of it: a `plan` with a `colour_cpu` and a `spatial_cpu` call. It showed that `colour_cpu` alone is only right when every spatial effect is off, so the real interface follows the model's order):

```rust
let film = Profile::load(&json_bytes)?;           // checked, with limits
let paper = Profile::load(&paper_json)?;
let table = SpectralTable::load(&npy, &toml)?;
let data = StockData { couplers, grain, neutral_filters };  // from the pack

let look = Look {
    film, output: Output::Print(paper),            // or Output::Scan
    exposure_ev: 0.0, print_exposure: 1.0,
    filtration: Filtration { y: 0.0, m: 0.0 },
    couplers: 1.0, halation: 1.0, grain: GrainLook { amount: 1.0, .. },
    ..Look::default()
};
let plan = look.plan(&table, &data)?;              // all per-look precomputation

// CPU reference, in the model's order (section 4):
plan.expose(&mut px);                              // per pixel: light → log exposure
plan.halation(region, margin, &mut exposure);      // spatial
plan.develop(&mut exposure);                       // per pixel: density
plan.coupler_diffusion(region, margin, &mut d);    // spatial
plan.print_and_scan(&d, &mut rgb);                 // per pixel
plan.grain(region, margin, seed, &mut d_or_rgb);   // spatial, hashed

// GPU: the crate provides WGSL and describes its buffers; the app owns the device.
let shaders: &[ShaderStage] = plan.shaders();
let uniforms: &[u8] = plan.uniform_bytes();
```

`plan.margin(pixel_pitch_um)` gives each spatial step's margin in pixels,
so the adapter sizes its tiles.

**Where it lives.**

- *First:* `crates/film/` (name to be decided) in this repository, with
  its own `LICENSE`, `README` and `CREDITS.md`, no dependency on our other
  crates, behind the `film` feature of the app. A test runs `cargo
  metadata` and fails if the crate depends on any workspace crate. While
  the interface is still moving, one PR can change both sides.
- *Later:* when it's stable, or when #402 sets up the `lysarkiv` org, move
  it with its history (`git filter-repo --subdirectory-filter`) to its own
  repository, pinned by tag (`film = { git = "…", tag = "…", optional =
  true }`). Issues off or bug forms only, no support promised. Not on
  crates.io (so Lysarkiv can't be published there either; not planned). A
  change to both repositories then needs two PRs, engine first, and cargo
  needs git access while the repository is private
  (`net.git-fetch-with-cli = true`).
- *Tests:* the oracle values come from Python spektrafilm run outside the
  repository by a script in the crate (like `xtask look-drift`); only
  small test vectors (a grey ramp and a few hundred colour patches per
  stock, a few kB) are committed, with the CC BY-SA credit, since they are
  derived from the profiles.

## Step plan

Each step is a follow-up issue, split so lanes don't overlap:

1. **Data, packs and notices.** Profiles repository (or folder), pack
   format, `SOURCES.toml` and `CHANGELOG.txt`, the starter set with
   Arctic and re-solved filters, the dependency-policy entry, the credits
   screen, and the courtesy notes to Andrea Volpato and Noah Haasis
   (including the name question). Blocks step 2's data loading but not its
   maths.
2. **Film crate, CPU reference.** The port (option B) in the stated
   order, with the Python oracle tests, profile loading with limits, the
   neutral-filter solver, and hashed grain. No GPU, no app code.
3. **Render-core adapter and process version.** The `film` feature,
   the pipeline position, tiles with margins and low-resolution blur
   fields, the edit fields and hashes (#199), "not available" and
   "missing" handling, Lightroom export rules.
4. **GPU stage.** WGSL for our wgpu 30 render-core, f32, checked against
   the CPU reference (ΔE00 under 0.5 everywhere), speed against the
   targets.
5. **Film panel.** The film list, paper selection, previews on the photo,
   credits line, presets carrying a film look.
6. **Add from file** (can follow 5): the import, the copy into the data
   folder, format checks and fuzzing, per-file credits.

## Open decisions

1. **Engine B?** (Recommended above.)
2. **The crate's name.** spektrafilm's data licence asks that its name is
   not used in branding without asking. Either ask Andrea Volpato whether
   a crate (and later a repository) called `spektrafilm` is fine, or pick
   a neutral name such as `film-model` and describe it as "a Rust port of
   spektrafilm".
3. **The starter pack's table:** Decided, Athanor 2027 with re-solved filters.
4. **The starter set:** Portra 400, Gold 200 and Ektar 100 on Portra
   Endura, Provia 100F scanned, Double-X on 2302.
5. **Ask Andrea about "or later"** at the same time? Optional; it would
   only let the crate become GPL-3.0-or-later.
