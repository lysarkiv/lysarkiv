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
let plan = look.plan(&table, &filters)?;               // about 0.1 s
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
the input gamut remap), exposure, halation and in-emulsion scatter,
development with DIR couplers and their spread, grain, the enlarger and
the paper (print route), the scan to XYZ and the output space, output
gamut compression (Oklch), scanner sharpening, sRGB encoding.

Not ported (spektrafilm defaults leave all of them off, except glare which
the debug switches turn off): glare, camera and enlarger diffusion filters,
lens blur, highlight boost, black and white correction, preflash, camera
colour filters, base-density tuning, auto exposure, the Hanatos irradiance
table (only reflectance tables load), the enlarger and scanner LUT
shortcuts, the "convert film" routes and transfer curves other than sRGB
and linear.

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

- without grain, a band or region matches the whole frame to about 1e-5;
- with grain, such a 1e-5 difference can change a whole-particle draw, so
  about 0.02% of values differ by up to 1e-3.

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
- Unit tests, which need no data: loaders, curves, blurs and gamut
  compression against Python values, bands and regions against the whole
  frame, and the luma grain statistics.
- Fuzzing: `FILM_MODEL_FUZZ_SECS=300 cargo test --release -p film-model
  fuzz -- --ignored --nocapture` mutates inputs for every loader for that
  long; accepted profiles are also planned and rendered.
- Benchmarks: `cargo run --release -p film-model --example bench -- 9504
  6336 bands 1024` (needs `FILM_MODEL_DATA`).

`tools/oracle.py` remakes the vectors and `tools/gen_colour_data.py` the
colour tables; see `tools/README.md`.
