### Drafts, readback and the frame pool (#28, #25)

Issues #28 and #25 were written before the Develop view existed. An audit
of main found most of their "Done when" lists already met; this section
records what was there, what was added, and why the rest was left out.

Already in place:

- **Draft versus settled.** `develop_pyramid::PresentationKey` carries the
  frame's quality. `PresentationGate` refuses a frame for an older edit
  identity or view generation, and a draft that arrives after a settled
  frame of the same state (`frames_never_step_backwards`). A drag (pan,
  zoom or white balance) composes at draft quality; the settled frame
  replaces it `SETTLE_DELAY` (150 ms) after the last input. Exposure and
  the tone curve are final-pass uniforms, so their ticks are exact.
- **Stale tiles.** A tile result is admitted only if it is current or
  nothing current is resident (`admits_tile`, now a named function with
  its own test, `a_stale_tile_never_replaces_a_current_one`).
- **Persistent caches.** `preview-service` does not depend on
  `library-index` or `catalog`, so Develop frames, drafts included, cannot
  reach thumbnails or quick previews.
- **GPU-resident planes.** Stage outputs stay on the GPU as RGBA16F planes
  in a byte-bounded LRU (256 MiB), shown in the diagnostics overlay. The
  app never read a frame back; `read_texture` served tests and benchmarks.

Added:

- **Readback counter.** `TiledCompositor::readbacks()` counts every GPU →
  CPU copy (count and bytes). `DevelopStats::readbacks` exposes it, the
  overlay shows it, and `a_drag_never_reads_back_and_settles_after_release`
  drags exposure, white balance and pan for 20 ticks each and asserts the
  count does not move.
- **Frame pool.** Every compose used to allocate a viewport-sized texture.
  `TexturePool` keeps composed frames keyed by size, format and usage
  under a byte cap (`FRAME_POOL_BYTES`, 192 MiB) and evicts least recently
  used free frames. `compose` returns an `Arc<wgpu::Texture>`; a frame is
  free once only the pool holds it. Reuse is safe because every pass that
  sampled a frame was submitted earlier on the same queue; what must not
  happen is overwriting the frame on screen, so the desktop holds the
  shown frame's `Arc` until the next one replaces it. Compose clears the
  frame first, so stale contents never show. A frame that would exceed the
  cap is created unpooled. Leaving Develop trims the pool.
- **CPU fallback.** A frame wider or taller than the device's
  `max_texture_dimension_2d` (Slint asks for the default limits, 8192 px;
  a window across two displays can exceed that), or a compose that runs
  out of memory, is composed on the CPU by `compose_reference_parallel`
  (row bands on scoped threads, identical to `compose_reference`) instead
  of leaving the view unavailable. Each drawn plane is read back once and
  cached while it is drawn, so drags in fallback mode read nothing back
  either. A draft frame in fallback mode is composed within 2 MP and
  stretched by the display; the settled frame is full size and exact.
  The CPU frame applies the same final pass as the GPU, tone controls
  (#56) included: `the_cpu_fallback_applies_the_tone_controls_like_the_gpu`
  compares the two within one code with every control off neutral.
  `ComposedFrame::image` is a `FrameImage` (`Gpu` or `Cpu`).

Not adopted:

- **Banded dispatch.** No dispatch covers a whole frame: the largest is the
  Fit plane's spatial pass (about 15 ms on the GFX 50R), well inside a
  frame budget.
- **Pooled spatial intermediates.** Creating the Fit plane's RGBA32F rows
  costs about 3 ms more than reusing them, once per settle, off the drag;
  pooling would hold about 51 MiB idle. Superseded by #138 (below): once
  sharpening could be dragged (#127), the intermediates were created on
  every tick, once per tile, and pooling them paid off.

Measured on the GFX 50R at 2560x1600 with `develop_bench`, two interleaved
runs before and after on a heavily loaded M2 (load average 60 to 90, so
treat small differences as noise); medians:

| | Fit | 1:2 | 100 % |
|---|---|---|---|
| Exposure tick before | 3.10 / 3.17 ms | 4.63 / 4.71 ms | 4.65 / 4.72 ms |
| Exposure tick after | 3.10 / 3.10 ms | 3.12 / 3.12 ms | 3.13 / 3.13 ms |
| White balance tick before | 3.10 / 4.61 ms | 4.62 / 4.74 ms | 4.62 / 4.75 ms |
| White balance tick after | 3.09 / 3.12 ms | 4.70 / 4.72 ms | 3.11 / 3.16 ms |
| WB settled after release, before | 271 / 277 ms | 996 / 744 ms | 393 / 355 ms |
| WB settled after release, after | 255 / 267 ms | 708 / 708 ms | 439 / 396 ms |

The draft was visible after 0.49 / 0.43 s before and 0.34 / 0.40 s after
(decode dominates). Peak RSS was 649 / 673 MB before and 667 / 653 MB
after; the planes' GPU high water stayed at 255.9 MiB, and the frame pool
held 46.9 MiB (three 2560x1600 frames: two for display, one readable for
the benchmark) after 551 reuses and 3 allocations. Readbacks during every
drag: 0. `step_bench` (six private RAFs) and `compare_bench` (synced pan
of two panes, 120 frames, 0 readbacks) were unchanged within noise. At
5120x2880 the GPU exposure tick was 4.6 ms (Fit) to 7.8 ms (100 %); with
the texture limit capped at 4096 to force the CPU fallback (last argument
of `develop_bench`), exact ticks took 0.4 s to 1.6 s and reduced white
balance drafts 56 ms to 105 ms on the loaded machine.

After rebasing onto the tone controls (#56), three more interleaved runs
(load average 80 to 100) added the tone-control drag, every control moving
each tick. Its median tick was 5.0 to 6.0 ms at Fit, 6.0 to 6.8 ms at 1:2
and 6.4 to 7.2 ms at 100 % before, and 4.7 to 6.0 ms, 3.5 to 7.0 ms and
3.6 to 6.6 ms after, with no readbacks and no re-developed tiles. Exposure
ticks in the same runs were 4.8 to 8.2 ms before and 3.2 to 6.1 ms after;
peak RSS was 612 to 646 MB before and 584 to 646 MB after.
