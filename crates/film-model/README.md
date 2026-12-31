<!-- SPDX-License-Identifier: GPL-3.0-only -->
# film-model

Spectral film simulation: a Rust port of
[spektrafilm](https://github.com/andreavolpato/spektrafilm) by Andrea
Volpato (Python, `experimental` branch, commit `28bf883`), written from the
Python source. This crate is the CPU reference for #336; the GPU stage
(#480) checks itself against it.

- **Licence:** GPL-3.0-only, like spektrafilm's code (see `LICENSE`). It is
  not published to crates.io.
- **Stands alone:** no other crate of this workspace is a dependency, and
  `tests/no_workspace_deps.rs` checks that with `cargo metadata`.
- **No files, no network:** every loader takes bytes. The caller (later, the
  film packs of #476 and #481) reads the files.

See `CREDITS.md` for what comes from whom.

## Use

```rust
let film = Profile::load(&film_json)?;
let paper = Profile::load(&paper_json)?;
let table = SpectralTable::load(&table_npy, &table_toml)?;
let filters = EnlargerFilters { kg3: Some(FilterCurve::from_csv(&kg3_csv, Scale::Fraction)?), ..Default::default() };
let data = StockData { couplers, grain, neutral_filters }; // presets from the pack
let look = Look::new(film, Output::Print(Box::new(paper)), &data)?;
let plan = look.plan(&table, &filters)?;               // about 10 ms the first time, 3 ms after
let opts = RenderOptions { pixel_pitch_um: pixel_pitch_um(w, h, 35.0), seed: 1 };
let rgb = plan.render_in_bands(&input, w, h, &opts, DEFAULT_BAND_ROWS)?;
```

Images are interleaved RGB `f32`: linear in the look's input space
(ProPhoto by default) in, output space and encoding (sRGB) out.

- `Look` holds every setting, with spektrafilm's defaults and the stock's
  presets applied (`digest_params`). `without_spatial_effects()` and
  `without_grain()` match spektrafilm's debug switches.
- `Plan` is everything computed once per look. It does not depend on the
  pixel pitch. Its tables are flat `f64` arrays (documented layouts), easy
  to upload to a GPU. `Plan::pixel` is the whole model for one pixel when
  no spatial effect or grain is on.
- `render`, `render_region` and `render_in_bands` give the same pixels
  (see "Regions and bands" below).
- `Look::solve_neutral_filter_shifts` is spektrafilm's
  `solve_neutral_filter_shifts`: the enlarger's M and Y shifts that print
  mid-grey neutral, for film and paper pairs without stored filters.

## What the model does

In order: the spectral table relit by the film's reference light (with
the input gamut remap), exposure, camera diffusion, halation and in-emulsion scatter,
development with DIR couplers and their spread, grain, the enlarger and
the paper (print route), the scan to XYZ and the output space, output
gamut compression (Oklch), scanner sharpening, sRGB encoding.

Not ported (spektrafilm defaults leave all of them off, except glare which
the debug switches turn off): glare, enlarger diffusion filters,
lens blur, highlight boost, black and white correction, preflash, camera
colour filters, base-density tuning, auto exposure, the Hanatos irradiance
table (only reflectance tables load), the enlarger and scanner LUT
shortcuts, the "convert film" routes and transfer curves other than sRGB
and linear.

Camera diffusion is the default Black Pro-Mist profile, off unless
requested. The CPU and GPU use the same separable fit to the Python filter
on the linear film exposure. The filter mixes light across nearby pixels
without changing a flat field's exposure.

## Crosstalk development (our addition, lab only)

spektrafilm's DIR couplers shift each layer's exposure. For three-layer
colour slides there is a second model, our own addition, not spektrafilm's.
Lysarkiv's app does not use it; it stays as a lab model for comparisons.
In real film each layer holds back the others as it develops. Here each
layer loses density in proportion to how far the other layers' densities
lie from a grey's at its own exposure, times the dyes' crosstalk: how much
each dye adds to the other layers' ISO Status A bands, worked out from the
profile's dyes (`status_a_crosstalk`, at half of each layer's maximum
density). On a grey nothing changes, so the film's curves stay exact and
need no pre-correction. The spread is the couplers' own.

It is off by default, so the model's defaults stay spektrafilm's and the
parity tests are unchanged. The parameters:

- `Couplers::crosstalk_strength: Option<f64>`: how strongly the layers
  hold each other back, 0 or more. `None` (the default) counts as 0, which
  is spektrafilm's couplers.
- `Couplers::CROSSTALK_STRENGTH` (1.0): the strength used when a caller
  turns it on.
- `crosstalk_r_from_gb`, `crosstalk_g_from_rb`, `crosstalk_b_from_rg` in a
  pack's `couplers.toml`: the ratios, overriding the ones from the dyes;
  `crosstalk_strength` there sets the strength.
- `Look::develop_crosstalk(on)`: the caller's choice. Off sets the
  strength to 0. On keeps a strength the stock's presets set (0 included)
  and otherwise sets `CROSSTALK_STRENGTH`, but only for positives whose
  layers record red, green and blue (`records_complements`). Negatives,
  black and white films and false-colour films (colour infrared) are left
  as they are, so they need no pack setting to opt out. film-model never
  turns it on by itself. Lysarkiv's render-core always calls it with off,
  even where a pack sets a strength; `cargo xtask film-check --crosstalk`
  turns it on to compare.
- `couplers::crosstalk_applies(film)`: the same check as a plain function
  (a positive whose layers pass `records_complements`), for a caller that
  wants to know where it can change the result. Grey-referenced couplers
  use it too.

Adding `crosstalk_strength` to `Couplers` means code that builds a
`Couplers` as a struct literal without `..Couplers::default()` must add
the field.

On the Fujifilm Velvia 50 chart (Ishimaru 1992, Fig. 19) it brings the
error from 14.8 to 11.5 and the chroma against the real slides from 0.83
to 0.94, and greys stay neutral across 20 slide stocks.

## Grey-referenced couplers (our addition)

spektrafilm takes each layer's inhibitor off its exposure on greys too,
and then pre-corrects the curves so a grey still lands on the published
curve. Where the curves are steep and the couplers strong (the dense end
of a slide, about D 1.8 to 2.5) that pre-correction has no answer: the
shifted exposure axis stops rising and the corrected curve folds back.
Steep slides such as Velvia 50 fold below the default coupler strength.

`Couplers::grey_referenced` (`grey_referenced = true` in a pack's
`couplers.toml`) keeps the gamma presets but measures each layer's
inhibitor from a grey at that layer's own exposure:

    D_r = C_r(log E_r - (spread_r - local_r))

where `spread_r` is the usual correction after the coupler spread and
`local_r` the same sum if every layer had layer r's exposure. `C` are the
film's published curves, with no pre-correction and no receiver
saturation. On a grey both sums are equal, so the curves stay exact at
any strength; the argument rises with the layer's own exposure whatever
the strength, so nothing can fold. The same-layer term cancels on even
areas and stays as an edge effect through the spread. When it is on it is
the only interimage: `crosstalk_strength` is ignored, so the two models of
the same chemistry never add up. Off (the default) keeps spektrafilm's
couplers. CPU and GPU.

The caller turns it on with `Look::develop_grey_referenced(on)`. Off
always turns it off, even where the presets turn it on. On, for a film
where `crosstalk_applies`, it keeps the presets' gammas when they turn it
on for this stock, and otherwise sets the gammas from the film's own dyes
with `couplers::grey_referenced_gammas`: `Couplers::POSITIVE_GAMMAS`
(spektrafilm's colour positive defaults) times
`Couplers::GREY_REFERENCED_LEVEL` (1.52) times `side_absorption(film)`
over `Couplers::REFERENCE_SIDE_ABSORPTION` (Provia 100F's).
`side_absorption` is the mean of the six `status_a_crosstalk` ratios at
half of each layer's maximum on the published curves. Dyes that absorb
more outside their own band need more interimage for the same colour, so
the strength follows them. The level was fitted on Fujifilm's published
colour differences between Provia 100F, Velvia 50, Velvia 100 and Astia
100F. Other films keep what the presets say. `Couplers::gammas` and
`set_gammas` read and write the nine gammas in one array.

Adding `grey_referenced` to `Couplers` means code that builds a
`Couplers` as a struct literal without `..Couplers::default()` must add
the field.

General helpers, also ours, that callers can build on (Lysarkiv's
render-core uses them to find a slide's ISO 2240 speed points and place
its exposure; that policy is not film-model's):

- `couplers::status_a(spectral_density)`: the Status A density (red,
  green, blue) of a spectral density, as a densitometer reads it.
- `couplers::iso_visual(spectral_density)`: the ISO visual density of a
  spectral density (ISO 5-3: the CIE 1931 y-bar, V(lambda), times CIE
  illuminant A, both already in the crate), the density ISO 2240 reads a
  slide's speed from. A band with an unknown (NaN) density reads as zero.
- `Plan::neutral_density(log_e)`: the developed film's spectral density
  (base included) where every layer has the same log exposure (a large
  neutral patch); `None` for black and white. A dye or base value the
  profile leaves unknown (NaN) adds no density here, so a densitometer
  reading sees the rest of the film. The renderer instead treats such a
  band as opaque, as spektrafilm does.
- `Plan::neutral_status_a(log_e)` and `Plan::neutral_visual(log_e)`: that
  density read in Status A (red, green, blue) or as ISO visual density.
  Sampled over `log_e`, they are the film's neutral curves.

## Grain

The particle model is spektrafilm's. Three things differ on purpose (the
details are in `src/grain.rs`):

- Random numbers are hashes of (seed, pixel position in the frame, layer),
  so a region or band gets exactly the grain of the same pixels of the
  whole frame. The grain matches Python in its statistics, not pixel by
  pixel.
- One Poisson draw per sub-layer instead of Poisson then binomial (the same
  distribution).
- No frame-wide renormalisation after the grain's unsharp mask (a factor of
  0.9993 to 0.99999 in Python).
- Soft steps: a draw does not jump a whole particle when its mean or its
  random number crosses a step; it ramps linearly over a small window
  around the step, and the two Poisson methods (inversion below a mean of
  30, the rounded normal above) blend over the means 30 to 34. A tiny
  difference in (f32 on the GPU, a band against the whole frame) then gives
  a tiny difference out, instead of a visible one-particle jump in a few
  pixels. The mean is unchanged and the variance drops by at most 1/24 of
  a particle squared; the strength still matches Python within 2%. The
  inversion clamps its normal number to ±4 (6e-5 of the draws), where f32
  cannot resolve the far tail.

For previews, `Plan::match_preview_grain(Some(export_pitch_um))` makes
renders at a coarser pitch scale their grain so it matches the export
shrunk to the preview's size. Grain is set per µm of film, but its blurs
and the sharpening are in pixels, so a preview is otherwise too smooth
(0.57 of the shrunk export's strength at a quarter of a 60 MP frame's
size). `Plan::preview_grain_gain` works the factor out from the grain's
noise and filters (a sum of separable Gaussians, see `noise_variance`);
it matches measured renders within 2%.

`GrainParams::luma` (0 to 1, default 0) is our own addition. It
correlates the three dye layers' random numbers, so colour grain turns into
neutral grain while each layer's grain strength stays the same. It was
written from a description of the idea only (#336's design, section 5,
and Negs's public release notes), without reading Negs's code.

## Regions and bands

A spatial step reads pixels around the ones it writes. `Plan::reaches`
gives each step's reach at a pixel pitch; a region is rendered from a crop
grown by the reaches of the steps still to come, shrinking after each
step, so the costly spectral steps run close to the region itself. The
recursive Gaussian never quite ends; its reach is counted to 4 sigma. So:

- a band or region matches the whole frame to about 1e-5, with grain too
  (its draws have soft steps).
- `Plan::render_window` renders a window cut from a bigger frame (#479):
  its grain is drawn at frame positions (`origin` plus the pixel), so it
  matches the same crop of the whole frame away from the window's edges.

At 60 MP the margin is about 760 px (mostly the couplers' 200 µm tail).

## Speed and memory

Synthetic frame, Portra 400 on Portra Endura with spektrafilm's defaults
(halation, couplers, grain, sharpening), M2 Ultra with 24 threads,
`examples/bench.rs`. Peak heap includes the input and output images (12
bytes per pixel each).

| Frame | Mode | Time | Peak heap |
|---|---|---|---|
| 24 MP (6000 × 4000, 5.8 µm pixels) | colour model only | 1.5 s | 0.60 GB |
| 24 MP | whole frame | 3.0 s | 1.49 GB |
| 24 MP | bands of 2048 rows | 3.3 s | 1.14 GB |
| 24 MP | bands of 1024 rows | 3.9 s | 1.00 GB |
| 60 MP (9504 × 6336, 3.7 µm pixels) | colour model only | 3.7 s | 1.47 GB |
| 60 MP | whole frame | 7.6 s | 3.68 GB |
| 60 MP | bands of 2048 rows | 9.0 s | 2.61 GB |
| 60 MP | bands of 1024 rows | 10.5 s | 2.25 GB |

The input and output alone are 0.58 GB at 24 MP and 1.44 GB at 60 MP, so
1024-row bands work in about 0.4 GB (24 MP) and 0.8 GB (60 MP) on top.
Bands cost extra time because the early steps also run on the margins.
Python spektrafilm needs about 12 GB for a 60 MP frame.

These times were measured on an idle machine before later speed-ups that
cut the CPU time used by 10–17% (core 10%, whole frame 12%, bands 16–17%),
measured on a busy machine, so the table above has not been redone.

## GPU

`src/gpu/` describes the GPU stage; `crates/film-gpu` runs it on a wgpu
device. This crate stays free of wgpu.

- `Plan::shaders()`: one WGSL module (`src/gpu/film.wgsl` with a generated
  header of constants), the same for every look, so pipelines are built
  once per device. `gpu::Entry` lists its entry points and exactly the
  bindings each uses (at most 7 storage buffers, within wgpu's default
  limits).
- `Plan::uniform_bytes()` and `Plan::table_bytes()` (or `gpu_data()` for
  both): the look's uniform (flags, matrices, table offsets; layout in
  `gpu/mod.rs`) and its tables (curves, the exposure table, spectra, the
  gamut table) as `f32`.
- `Plan::gpu_program(width, height, region, opts)`: the passes for one
  region of one frame, in the CPU's order and with the same crops, so a
  region or band matches the whole frame as on the CPU. Each pass names its
  entry point, its planes and a 256-byte block of parameters. Recursive
  blurs run as three first-order sections (f32 needs that; the direct
  third-order form loses its gain at large sigma), and short lines are cut
  into runs that each first settle the filter over a warm-up.
- Grain hashes are the CPU's, so the GPU draws the same grain.

## Tests

```sh
cargo test --release -p film-model
```

The comparisons with Python need spektrafilm's data folder (the 6 MB
spectral table is not in this repository): point `FILM_MODEL_DATA` at
`src/spektrafilm/data` of a spektrafilm checkout at `28bf883`. The files
are checked against the sha256 sums in `tests/vectors/manifest.json`.
Without it those tests print a note and pass; `FILM_MODEL_REQUIRE_DATA=1`
makes that a failure.

- `tests/reference.rs`: the colour model (300 patches, 8 film and paper
  pairs), the spatial effects (a 64 × 48 image, 3 pairs), the grain's
  mean and strength per grey level, and the neutral filter solver, all
  against Python. Results: ΔE00 under 1e-5 for the colour model and
  4e-5 with spatial effects; grain strength within 2%; filter shifts equal
  to 4 decimals.
- `tests/crosstalk.rs`: the crosstalk ratios from real profiles' dyes
  against an independent Python implementation (to 1e-4), and which films
  crosstalk development applies to. Needs the Negs pack: point
  `FILM_TEST_PACK` at its folder.
- `tests/grey_referenced.rs`: grey-referenced couplers on every colour
  positive of a pack at 1, 2 and 4 times the default strength: greys on
  the published curves (to 1e-9) and every layer monotone in its own
  exposure; and `develop_grey_referenced` setting each slide's strength
  from its dyes, against the Python values. Point `FILM_TEST_PACK` at a
  pack folder.
- Unit tests, which need no data: loaders, curves, blurs and gamut
  compression against Python values, bands and regions against the whole
  frame, the luma grain statistics, soft grain draws, and the GPU
  description (the recursive blur's sections and runs, the uniform
  layout). `crates/film-gpu` compares the GPU with this crate.
- Fuzzing: `FILM_MODEL_FUZZ_SECS=300 cargo test --release -p film-model
  fuzz -- --ignored --nocapture` mutates inputs for every loader for that
  long; accepted profiles are also planned and rendered.
- Benchmarks: `cargo run --release -p film-model --example bench -- 9504
  6336 bands 1024` (needs `FILM_MODEL_DATA`).

`tools/oracle.py` remakes the vectors and `tools/gen_colour_data.py` the
colour tables; see `tools/README.md`.
