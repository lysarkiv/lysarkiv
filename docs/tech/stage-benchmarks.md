## Stage benchmarks (#29)

`cargo xtask bench` times each stage of the pipeline separately on the
public fixtures (`fixtures/raw`: the 51 MP GFX 50R RAF, the X-Pro2 X-Trans
RAF and the K10D PEF). It appends one JSON line per stage and input to a
history file and compares the run with a baseline. It is not part of `cargo
test`. After the release build (about 2.5 minutes the first time) a run takes
about 80 s on the M2.

```
cargo xtask bench [--strict] [--baseline REV|FILE] [--save-baseline]
                  [--no-record] [--repeats N] [--threshold PCT] [--input RAW]...
```

Two release programs do the measuring, and xtask runs both:

- the ignored desktop test `ui_check::stage_bench_ui_tick`, for the UI
  tick (environment `LYSARKIV_BENCH_INPUTS`, `LYSARKIV_BENCH_REPEATS`, `LYSARKIV_BENCH_OUT`);
- `cargo run --release -p preview-service --example stage_bench --
  [--repeats N] [--viewport WxH] <raw>...` for everything else, at a
  2560x1600 viewport with the latest process version.

Each prints one JSON object per stage. The times are medians of the
repeats (default 5), with the minimum and maximum next to them, so a busy
machine moves the median less than the mean. CPU time is the process's
user plus system time (`getrusage`) over all threads; wall time is
`Instant`. CPU time is the better signal on a shared machine: other
processes stretch wall time but take little CPU time from the measured
process.

| Stage | Unit | What is timed |
|---|---|---|
| `ui_tick` | move | One slider-drag pointer move on the Develop exposure slider (120 moves per drag): Slint event dispatch, the live control value and the bindings, with no `DevelopController`, so no pixels are rendered |
| `decode_cold` | decode | RAW decode plus `MosaicSource` preparation (what the Develop view's open thread does) in a fresh child process, so no allocator or page cache warm-up from earlier decodes in the process |
| `decode_warm` | decode | The same decode, in process, after one unmeasured decode |
| `draft_render` | render | From the decoded source being ready to the first composed frame of a freshly opened view (the binned draft) |
| `settled_render` | render | From that first frame to Fit being settled |
| `zoom_render` | render | Switching the same fresh view to 100 % (`ZoomPreset::Full`) until it is settled; those tiles were never developed before |
| `drag_frame` | tick | One white balance change, `compose` and `wait_idle` at Fit, as in a drag (30 ticks, each a new temperature) |
| `warp_drag_frame` | tick | One Vertical and Distortion change (both new each tick), re-frame, `compose` and `wait_idle` at Fit (#121); `detail.stage_runs` counts source, linear and spatial runs during the ticks, which stay 0 because geometry is in no stage key |
| `pan_frame`, `distortion_pan_frame` | tick | One 48 px drag pan at 100 % (right ten ticks, then back), `compose` at draft quality and `wait_idle`, with the lens profile's correction off and on (#92); `detail.lens` says whether the second composed through the profile (the RAFs from process 7; never the K10D, where both are the same work) and `detail.tiles` counts tiles developed during the ticks |
| `sharpen_drag_frame` | tick | One sharpening change (a new Amount each tick, Masking 30 so the edge mask runs), `compose` and `wait_idle` at Fit (#127); `detail.stage_runs` counts the spatial re-runs (one per drawn plane or tile each tick) and shows source and linear at 0 |
| `histogram_frame` | tick | One exposure change (a new value each tick), `compose`, the GPU histogram and waiting for its counts at Fit (#144); `detail.plain_ms` is the median of the same ticks without the histogram and `detail.overlay_ms` with the clipping overlay too; `detail.stage_runs` (source, linear, spatial) and `detail.readbacks` stay 0 |
| `presence_drag_frame` | tick | One Clarity change with Texture 30 on (a new Clarity each tick), `compose` and `wait_idle` at Fit (#128); both bands run in the spatial stage, Clarity against the draft's low-res base, so `detail.stage_runs` counts spatial re-runs and shows source and linear at 0 |
| `spot_drag_frame` | tick | One spot drag tick at Fit (#131): a healed spot of radius 0.01 steps along a short track, its source fixed, and the view settles; `detail.stage_runs` counts spot blends (`spots`, only the planes or tiles under the spot's old and new place), healed patches (`heals`) and those tiles' linear and spatial re-runs, and shows source (RAW decode) at 0 |
| `lut_strength_drag_frame` | tick | One LUT Strength change at Fit (#81): a generated 33-point LUT on the F-Log2 input (the costliest), a new strength each tick, `compose` and `wait_idle`; `detail.plain_ms` and `detail.lut_ms` are medians of exposure ticks without and with the LUT, and `detail.stage_runs` (source, linear, spatial) stays 0 |
| `vignetting_drag_frame` | tick | One Lens ▸ Vignetting Amount change at Fit (#189; Hardness 30, Roundness 60, a −40 post-crop vignette with Highlights 50 on), a new amount each tick, `compose` and `wait_idle`; `detail.plain_ms` and `detail.vignetted_ms` are medians of exposure ticks without and with both vignettes, and `detail.stage_runs` (source, linear, spatial) stays 0 |
| `gpu_readback` | frame | Reading one composed frame back to the CPU (`read_frame`; the compose is not timed), 30 frames |
| `export_full` | export | A full-size quality-90 JPEG export with `render_core::export::export_jpeg` (3 exports at most); the detail splits decode, develop and encode |
| `developed_thumbnail` | thumbnail | One Library thumbnail of an edited photo as its renderer makes it (#108): decode and a 512 px `SourceScale::Binned` render on one strip worker, with a white balance, exposure and saturation −100 edit (JPEG encoding, about 1 ms, is not timed); the detail gives the size, the bin factor (`source_factor`) and the decode and develop split |

Two stages can legitimately be near zero, and that is correct app behaviour.
On the GFX the first frame is already the settled Fit plane, so
`settled_render` is about 0.4 ms. On the K10D Fit is already 1:1, so
`zoom_render` has nothing new to develop.

Each settled and 100 % render uses a freshly opened view, so no tile is
cached. As a guard, the runner detects a stall (Settled, nothing pending,
tiles missing, no progress for 1 s), stops the sample at the last progress
and records `stalled` and `missing_tiles` in the record's `detail`. Before
#115 was fixed, a white balance change on a settled view stalled like
this (see *Durable Develop view*).

xtask adds these fields to every record:

- `schema`;
- `run`, the UTC start time, which also identifies the run;
- `git_rev` and `git_dirty` (changes under `bench/` don't count);
- the input path relative to the repository;
- `machine`: OS and version, architecture, model, CPU, cores, memory and GPU
  adapter. It has no host name.

Each record also carries the load average when the stage started.

**History and baseline.** Every run is appended to `bench/history.jsonl`,
which is gitignored:

- results only compare on the same machine;
- many parallel branches appending to one tracked file would conflict on
  every merge;
- the history is kept outside `target/`, so it survives a clean.

`bench/baseline.jsonl` is tracked, and `--save-baseline` replaces it with the
current run. It is the reference that reviewers and other machines see, and
it should be refreshed in the same PR whenever a change intentionally moves a
stage.

The comparison uses, in this order:

1. `--baseline FILE`: the latest record per stage and input in that JSONL
   file;
2. `--baseline REV`: this machine's latest clean run at that revision in the
   history. It falls back to a run with uncommitted changes and says so;
3. the committed baseline, if it was measured on this machine;
4. this machine's previous run;
5. the committed baseline from another machine, for information.

The report shows CPU and wall time against the baseline for every stage and
input. It warns when the load average exceeded the core count. A baseline
from another machine (different CPU, cores, memory, GPU or architecture) is
also warned about: slower stages are marked `slower` but not counted, so
`--strict` doesn't fail on hardware differences. A stage is a regression when three things hold:

- its median CPU time is more than 20 % (`--threshold`) slower;
- it is more than 0.1 ms slower;
- even its fastest sample is slower than the baseline's median.

The last condition stops a single slow outlier from being flagged when there
are few samples on a busy machine. Heavy load inflates every sample, CPU time
included (shared caches, memory bandwidth, clocks). So a slower stage that
started at a 1-minute load average over 2 per core is marked `slower (busy)`
and not counted; run it again on a quieter machine. Wall time decides only when either side
has no CPU time. A stage that is faster by the same rules (its slowest sample
beating the baseline) is reported as `faster`. Regressions are listed at the end; `--strict` turns them
into a failing exit status.

The committed baseline (M2, 8 cores, 16 GB, release, load average
3–8), median CPU ms / wall ms:

| Stage | GFX 50R | X-Pro2 | K10D |
|---|---|---|---|
| `ui_tick` | 0.14 / 0.14 | 0.14 / 0.14 | 0.14 / 0.14 |
| `decode_cold` | 1285 / 239 | 722 / 113 | 97 / 97 |
| `decode_warm` | 1239 / 219 | 697 / 97 | 67 / 67 |
| `draft_render` | 455 / 87 | 1019 / 133 | 212 / 30 |
| `settled_render` | 0.34 / 3.1 | 9718 / 1294 | 524 / 112 |
| `zoom_render` | 646 / 112 | 4279 / 609 | 0.32 / 3.2 |
| `drag_frame` | 0.18 / 3.1 | 0.29 / 6.2 | 0.34 / 6.2 |
| `gpu_readback` | 2.3 / 3.3 | 2.5 / 3.4 | 2.1 / 3.1 |
| `export_full` | 17803 / 2880 | 20352 / 3043 | 3130 / 710 |

`developed_thumbnail` is not in the committed baseline yet; on the same M2
at a load average of about 60 it measured 2190 / 917 (GFX 50R), 1128 / 352
(X-Pro2) and 263 / 266 (K10D).

A `drag_frame` uses 3 or 6 ms of wall time (it varies between runs, in
steps, as if it waited for a whole display frame) but only 0.2–0.3 ms of CPU
time; the rest is waiting for the GPU. The K10D's work can move between
`draft_render` and `settled_render` from run to run (−23 % and +23 % in
consecutive runs), so compare their sum.
