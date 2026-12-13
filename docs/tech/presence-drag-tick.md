### Presence drag tick (#184)

Process 9 recorded four render passes a tile (rows, the two cell steps,
columns), and #181 left the K10D's 1:1 Presence tick at about 29–30 ms
against #152's 25 ms. A tile now records two render passes and one
compute pass, and every value is computed as before.

- **Fused rows.** `rows_presence_main` walks one tap loop over the
  widest of the reach, the fine radius and the mask reach (unrolled over
  `PRESENCE_REACH`), loading and preparing each tap once for every sum
  it feeds. Its targets are split: RGBA32F rows, an R32F fine band, and
  RG32F moments only when masked (an unmasked pipeline has no target
  there). This saves about 2.5 ms of GPU time a K10D tick.
- **Cell steps as compute.** `cell_rows_main` and `cell_columns_main`
  are dispatches in one compute pass, workgroups of 64 cells along a row
  or down a column. Each workgroup sums its cells and the 12 either side
  into workgroup memory once, and every tap reads them from there. The
  shared values are the sums before their division, which each tap
  still does. Sharing the divided means changed bits, because Metal's
  fast math folds the division into the tap's multiply. This saves about
  2.5–3 ms of GPU time and two render-pass setups a tile.
- **Held intermediates.** The last three process 9 runs' intermediates
  are held out of the pool, so consecutive tiles of a tick write
  distinct sets and the GPU need not finish one tile's columns before
  the next tile's rows. A tick uses about four sets of about 6 MB at
  544², within the pool's cap. A tick saves about 1 ms.
- **Requirements.** Process 9 now needs compute shaders, which every
  wgpu primary backend and GL 4.3 / GLES 3.1 have. A device without
  them fails the compositor's creation, as other unsupported devices do.
- **Tried and dropped.** These were bit-identical but slower on the M2:
  compute rows (with or without shared memory), the cells pass before
  the rows pass, eight held sets instead of three, and smaller submit
  batches. These changed bits: a compute columns pass, and fusing the
  columns' tap loops. `columns_presence_main` is therefore unchanged
  apart from reading the fine band from its own texture.

**Bits.** Every process renders the same bits. The evidence:

- The pinned hashes pass.
- A scratch sweep of 16512 GPU output hashes over every process, the
  kernel kinds, masks, previews, scales, origins and sizes is identical
  to main on the laptop's M2 and the Mac Studio's M2 Ultra.
- `tiled_gpu.rs` runs process 9's GPU-vs-CPU twin test and the
  rolled-versus-unrolled test.
- A new test, `batched_process_nine_runs_hold_their_intermediates_bit_for_bit`,
  checks that seven batched runs on planes wider and taller than a
  workgroup's run, masked and not, equal the runs submitted alone, and
  that they take the expected six sets.

**Cost.** `stage_bench` at 1:1, median of interleaved rounds, main
against #184, in ms:

| Machine | Load | K10D Presence | X-Pro2 Presence | Sharpening K10D / X-Pro2 | Export K10D / X-Pro2 |
| --- | --- | --- | --- | --- | --- |
| Mac Studio (M2 Ultra), 8 rounds | 2–11 | 12.07 → **9.79** (spread 12.03–12.11 → 9.62–9.86) | 7.99 → **6.27** (7.86–8.05 → 5.83–7.19) | 7.72 → 7.37 / 5.48 → 5.49 | 377 → 376 / 967 → 971 |
| Laptop (M2), 30 rounds in 4 runs | 34–132 | 31.6 → **27.05** (IQR 30.5–34.9 → 24.8–31.4; run medians 29.9 / 30.6 / 32.7 / 33.1 → 28.2 / 24.9 / 27.2 / 27.6) | 8 rounds, load 51–82: 20.50 → 20.81 (17.5–39.2 → 15.9–37.7) | unchanged within noise | unchanged within noise |

The laptop is GPU-bound. Recording is about 13 ms of CPU, and its GPU
clock swings with the other work, so only the interleaved ratio is
stable: about −15 % on the K10D. The Studio is CPU-bound and drops
about 19 % on the K10D and 21 % on the X-Pro2. At the loads available,
the laptop's median did not reach 25 ms reliably: one run read 24.9,
the others 27–28. #152's target was set at load 10–20, where main
was estimated near 26 ms; that is still to be measured.
