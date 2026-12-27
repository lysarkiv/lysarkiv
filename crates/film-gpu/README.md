<!-- SPDX-License-Identifier: GPL-3.0-only -->
# film-gpu

The film stage on the GPU (#480): runs the WGSL and buffers that
`film-model` describes (`film_model::gpu`) on a wgpu device.

- **Licence:** GPL-3.0-only, like `film-model` (a port of spektrafilm),
  which it runs. Not published to crates.io.
- **Device:** the caller passes its device and queue (the app's own);
  `headless_device()` makes one for tests, benchmarks and tools.
- **Same pixels as the CPU:** every pass mirrors `film-model`'s CPU
  render, in f32. Grain uses the same hashed random numbers, so it draws the
  same grain.

## Use

```rust
let mut film = FilmGpu::new(device, queue)?;   // builds every pipeline once
film.set_plan(&plan)?;                         // uploads the look (< 1 ms)
let rgb = film.render(&input, w, h, &opts)?;   // or render_region(...)
```

Input and output are as `Plan::render`: interleaved RGB `f32`, linear in
the look's input space in, output space and encoding out.

- **Tiles:** a render is split into full-width bands (then narrower tiles)
  when its planes do not fit the device's buffer limits or
  `FilmGpu::scratch_budget` (2 GiB by default; the input and output
  count only when film-gpu copies them, not for
  `render_window_on_gpu`). Each tile carries the
  margins the spatial steps need, as `Plan::render_region` does, so tiles
  join without seams and a tile gives the whole frame's pixels.
- **Scratch:** planes and staging buffers are kept and only grow, so
  repeated renders (slider changes) allocate nothing. `stats()` reports the
  last render's tiles, passes, times and scratch size.
- **Limits:** with wgpu's default limits (8 storage buffers a stage,
  128 MiB a binding) everything
  works, but frames over about 30 MP need more tiles. Asking the adapter
  for its own limits (`max_storage_buffer_binding_size`,
  `max_buffer_size`) lets a 24 MP frame render in one piece; the app asks
  for the biggest buffers every adapter allows (#479).
- **Windows:** `render_window(input, w, h, origin, opts)` renders a
  window of a bigger frame (the input already holds its margins) with
  grain drawn at frame positions, so a preview window matches the same
  crop of the whole frame (#479).
- **On the GPU:** `render_window_on_gpu(input, output, w, h, origin,
  opts)` does the same from one storage buffer into another on the
  caller's device (`GpuImage`: a buffer, floats a row, 3 or 4 channels),
  with nothing copied to or from the CPU and without waiting for the GPU.
  It splits into tiles as `render_window` does, and gives exactly its
  pixels (#336).
- **Errors:** out-of-memory and validation errors from the device come
  back as `GpuError::Device` (not wgpu's default panic), so the caller can
  fall back to the CPU. After an error the scratch buffers are dropped and
  the next render starts fresh.
- **Previews:** call `plan.match_preview_grain(Some(export_pitch_um))`
  before `set_plan` so a preview's grain matches the export shrunk to the
  preview's size (see film-model's README).

## Speed

Synthetic frame, Portra 400 on Portra Endura with spektrafilm's defaults,
M2 Ultra, `examples/gpu_bench.rs`; best of three after a first run. "Total"
includes copying the input in and the result out, which
`render_window_on_gpu` skips (the app's viewport uses it). `--profile`
adds the time each kind of pass takes on the GPU.

| Frame | Film stage | Total | GPU | CPU (film-model, 24 threads) |
|---|---|---|---|---|
| 3 MP preview (2121 × 1414) | everything | 24 ms | 19 ms | 0.55 s |
| 4 MP preview (2560 × 1600) | everything | 31 ms | 24 ms | 0.69 s |
| 13 MP preview (4476 × 2984, 5K Fit) | everything | 99 ms | 79 ms | |
| 24 MP (6000 × 4000) | colour only | 0.07 s | 0.03 s | 1.5 s |
| 24 MP | no grain | 0.18 s | 0.14 s | 2.9 s |
| 24 MP | everything | 0.20 s | 0.16 s | 4.2 s |
| 60 MP (9504 × 6336) | colour only | 0.17 s | 0.08 s | 4.1 s |
| 60 MP | no grain | 0.75 s | 0.60 s | 8.3 s |
| 60 MP | everything | 0.83 s | 0.68 s | 11.8 s |
| 2000 × 1500 region of 60 MP (100% view) | everything | 0.07 s | 0.05 s | 0.78 s |

**How the blurs run (#336).** Most of the GPU time is blurs: the
recursive (IIR) Gaussians of halation, diffusion and the dye clouds, and
the short FIR ones. A recursive blur runs along a line, one value after
another, so one thread a line left most of the GPU idle. Each line is now
cut into chunks that run at once: every chunk runs from zero, the state
it should have started with is carried in from the chunk before through
the filter's matrix (`M^L`, worked out on the CPU in f64), and each chunk
runs again from that state. That is exact, apart from f32 rounding.
Columns read memory side by side, so rows run as the columns of a
transposed copy. The FIR blur reads a 32 × 32 tile once into workgroup
memory, folding the symmetric taps. wgpu's zeroing of workgroup memory
is turned off for film-gpu's pipelines: it cost more than the blurs on
Metal, and every film shader writes its workgroup memory before reading
it (keep it that way). Together, the 5K Fit frame went from 130 to 79 ms
on the GPU. Frames whose planes no longer fit in one piece first try
"lean" programs that blur one plane at a time, before splitting into
more tiles.

The CPU column was measured on an idle machine before later CPU
speed-ups; the CPU now does about 10–15% less work.

The first look in a process takes about 10 ms to plan on the CPU
(`Look::plan`); later plans, such as after a slider move, take about 3 ms
because the tables that depend only on the profiles are kept. Uploading
takes under 1 ms. The 100% view costs more than its size suggests: at 60 MP
the spatial steps need a margin of about 760 px around it.

```sh
FILM_MODEL_DATA=/path/to/spektrafilm/src/spektrafilm/data \
    cargo run --release -p film-gpu --example gpu_bench   # add --cpu for the CPU column
```

## Tests

```sh
FILM_MODEL_DATA=/path/to/spektrafilm/src/spektrafilm/data FILM_MODEL_REQUIRE_DATA=1 \
FILM_GPU_REQUIRE_ADAPTER=1 cargo test --release -p film-gpu
```

Without a GPU adapter the tests print a note and pass. Set
`FILM_GPU_REQUIRE_ADAPTER=1` on machines with a GPU so a missing adapter
fails instead.

- `src/lib.rs` (no data needed): a buffer the device refuses gives an
  error, not a panic, and is not reused by the next render.

- `tests/synthetic.rs` (no data needed): a made-up colour negative on a
  made-up spectral table, GPU against CPU and bands and a region against
  the whole frame, with and without grain; and a device with wgpu's
  default limits rendering a 34 MP frame in tiles.
- `tests/against_cpu.rs` (needs spektrafilm's data, like film-model's
  reference tests; without `FILM_MODEL_DATA` they print a note and pass,
  with `FILM_MODEL_REQUIRE_DATA=1` they fail):
  - the colour model, 300 patches, 8 film and paper pairs;
  - spatial effects and grain, a 64 × 48 image, 3 pairs;
  - a colour chart (ColorChecker, grey ramp, saturated colours,
    speculars) with every effect on, 4 pairs, at 24 MP and 60 MP pixel
    pitch;
  - bands and a region against the whole frame on the GPU;
  - preview grain against the export shrunk 4×.

ΔE00 between GPU and CPU is under 0.5 everywhere (the issue's limit):
about 2e-4 without grain, and with grain a mean of 1e-4 and a worst pixel
of 0.15 (a few pixels where f32 and f64 grain draws differ most).
