### Defringe: axial chromatic aberration (#173)

> Historical note: this page refers to the former `pwl` tool, removed in #503.

Lateral chromatic aberration is gone at the mosaic from process 12 (#167).
What is left on fast lenses wide open is axial: out-of-focus red and blue
(purple) or green rims a pixel or a few wide along high-contrast edges,
the same all over the frame, and in no profile. Lens ▸ Defringe removes
them with two colour controls, each an amount and a hue range. It is an
edit field (schema 18), not a process change.

- **Where.** A pre-pass of the spatial stage (`image_domain::DefringeKernel`,
  carried in `SpatialLook::defringe` and `SpatialKernel::defringe`), so it
  runs on scene-linear working RGB after the linear stage and before
  sharpening, Texture and Clarity, which then see the cleaned edges. Every
  consumer of the spatial stage gets it with no extra plumbing: the
  Develop view's planes and tiles, render-core's export and thumbnails.
  It needs a spatial stage, so process 6 or later. At amounts 0 the kernel
  is `OFF`: nothing runs, the stage key is unchanged and the output is
  bit-identical (pinned by the existing hashes and by tests on both twins).
- **Operator (clean-room).** For each pixel: `Y` (BT.709), `ℓ =
  log2(Y⁺ + 0.01)`, a hexcone hue membership in each range (a 10°
  smoothstep feather, wrapping round 360°) times a saturation gate
  (`smoothstep(0.03, 0.1, (max−min)/max)`), and the relative chroma
  `c = (rgb − Y) / (Y⁺ + 0.01)`. A square window of radius `r` (a tapered
  box, taps `clamp(R + 1 − t, 0, 1)`), the band, gathers separably (rows,
  then columns) its max and min `ℓ` and the weighted chroma of the pixels
  that are *not* fringe-coloured; a wider window of radius `2R` (at least
  2, at most 8, `MAX_PROTECT_RADIUS`) gathers the weighted fringe
  membership `M` (the larger of the two) and `M·|c|`. Both windows'
  weights are separable products, computed rather than summed. Then
  - the **edge gate** `smoothstep(1, 2.5, max ℓ − min ℓ)`: only within
    `r` of an edge of at least a stop, and fully past 2.5 stops;
  - the **object gate** `1 − smoothstep(0.35, 0.5, mean M) · (1 −
    smoothstep(1.25, 2, |c| / mean_M |c|))` over the wider window: a
    fringe is a thin band, a small share of it, while an object of the
    fringe colour fills about half of it at its rim and more inside, so
    objects keep their colour up to their edge (a colour checker's patches
    at Amount 20 keep their rims). The second factor lets a rim that is
    clearly more colourful than the in-range pixels around it on average
    (a purple fringe on a faintly purple frame) count as a fringe anyway;
  - the **target** is the local neutral: the non-fringe pixels' mean
    relative chroma (shrunk towards grey by a 5 % weight floor), limited
    to the pixel's own chroma norm, so Defringe never adds colour;
  - `out = rgb + a · (target · Y⁺ − (rgb − Y))` with
    `a = min(1, s_p m_p + s_g m_g) · edge · object` and `s = amount / 4`
    clamped to 1.

  Luminance is kept exactly (`target · Y⁺` and `rgb − Y` both have zero
  luminance), hue moves only towards the surroundings', and outputs stay
  non-negative. The band's radius `R = 0.5 + max amount / 4` developed
  pixels (so the band widens with the amount, up to 5.5), scaled by the
  level and capped at 6 (`MAX_BAND_RADIUS`); the kernel reads up to 8
  (`MAX_DEFRINGE_RADIUS`, the protection's window).
- **Object protection, revised in review.** The first version gated on
  the fraction of fringe-coloured pixels in the band itself (`0.7–0.95`),
  which greyed the outer two or three pixels of purple and green objects
  at high amounts (the colour checker's patches in the K10D fixture got a
  grey outline at 20, the X-Pro2 fixture's painted leaves lost colour at
  their edges). The wider window and lower gate keep those rims; on real
  fringes (backlit branches, a dark frame against a window) the removal
  is about the same at 10, and a fringe as wide as the band needs a
  higher amount than before (a 6-pixel rim: mostly at 10, fully at 20).
- **Levels, tiles and export.** Radii are in developed pixels and scale
  with the level like the spatial kernels, so Fit, 1:2 and 1:1 look alike
  (a coarse level's taps keep a minimum weight of 1/64). The pre-pass
  widens the stage's reach by its protection's radius: `SpatialKernel::full_reach()`
  is what render-core develops around regions and strips and what
  `develop_view.rs` uses, and `TILE_HALO` grew from 16 to 24 (const
  asserts keep `MAX_KERNEL_RADIUS + MAX_DEFRINGE_RADIUS + SAMPLE_REACH`
  within it), so a tile's core still equals the same rectangle of the
  whole level. The halo costs about 6 % more developed pixels per tile;
  core pixels are unchanged. render-core streams the pre-pass row by row
  (`DefringeRow`) into the spatial rows.
- **CPU and GPU.** `defringe.wgsl` mirrors `DefringeKernel` through an
  RGBA32F row pass (rows plus moments) and a column pass writing an f16
  plane that the spatial passes read. On f16 input they agree within
  2e-3 relative alone and 3e-3 through the whole stage (`tiled_gpu.rs`,
  levels 1, 1/2 and 1/4, wrapped ranges), and a 1:1 Develop view frame
  with Defringe 20/20 matches a CPU regional develop within one display
  code (`develop_view.rs`).
- **UI and commands.** Lens ▸ Defringe is a fourth group under Lens, a
  disclosure (`lens_defringe`, collapsed by default) with six compact
  rows; closed, it names the non-zero amounts ("Purple 5, Green 2", "(hue)"
  after a changed range) and so does the collapsed Lens heading.
  `develop.defringe` sets any of the six as one step (`reset` first
  restores the defaults); `develop.set` and `pwl --set` take the ids;
  `ui.inspect`'s `lens.defringe` reports availability, whether it applies,
  the values, the full-size radius and the summary.
- **Limits.** Hue ranges that take in most colours turn the object gate on
  almost everywhere, so they do little rather than greying the photo. A
  fringe wider than about a third of the protection's window (very soft,
  large-aperture bokeh rims) looks like an object and is only partly
  removed; so are thin purple or green objects (a wire, a twig), which
  look like fringes and lose colour near strong edges. There is no eyedropper or fringe-mask preview yet.
- **Measured** (with the revised protection; MacBook Air M2, load
  average 20–45, so upper bounds). `stage_bench` at 2560x1600, 30 ticks:
  a Defringe drag tick (`defringe_drag_frame`, Purple Amount changing
  with Green 8 on, the whole spatial stage re-run on every plane) has a
  median of 27 ms on the X-Pro2 at Fit (1:2, 24 planes per tick) and
  15 ms on the GFX 50R (binned k=4, one plane), against 15 ms and 9 ms
  for a sharpening tick (`sharpen_drag_frame`, the stage without the
  pre-pass) and 22 ms and 15 ms for a Clarity tick; no source or linear
  stage runs. Export with Purple 10 and Green 10: `export_defringe`
  develops in 3.28 s against 2.64 s (X-Pro2, 137 against 110 ns per
  pixel) and 6.88 s against 4.62 s (GFX, 135 against 90 ns per pixel),
  three exports each; whole `pwl render`s alternated three times cost
  0.7 s more on the X-Pro2 (3.2 → 3.9 s) and 1.1 s more on the GFX
  (4.4 → 5.4 s), about 20–30 ns per pixel. The CPU twin skips the
  column sums of pixels in neither range, as the shader does. At 0
  nothing runs.
