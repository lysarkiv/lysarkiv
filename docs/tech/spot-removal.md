### Spot removal (#131)

Spot removal heals or clones circular spots, typically sensor dust. It is
a **source-side stage**: it runs on the demosaiced planes after decode and
before white balance, tone, colour and the spatial stage, so every later
stage (and the histogram, export and thumbnails) sees the healed image.

**Coordinates.** A spot (`image_domain::Spot`) is kept in the *stored*
(sensor) frame: its centre and its source's centre are fractions of the
developed frame's width and height, its radius a fraction of the frame's
long side. Dust sits on the sensor, so this is where it is on every frame
of a shoot whatever the EXIF orientation, crop, straighten or warp; it is
also what paste and sync carry. Guides (#136) are kept as shot too, but in
the oriented frame of the photo they describe and never travel; spots do.
`Spot::on_level` maps a spot onto any level (the developed frame or a
binned or reduced plane) at that level's scale and origin, so the draft,
Fit, 1:1 tiles, export strips and thumbnails all heal the same place.

**Heal and clone.** Clone copies the source disc. Heal copies it and adds
a *membrane*, the harmonic function inside the disc whose boundary values
are the destination's surround minus the source's surround; the sum solves
Poisson's equation with the source's gradients inside and the
destination's values on the edge (Pérez, Gangnet and Blake, "Poisson Image
Editing", SIGGRAPH 2003; the membrane form is Farbman et al., "Coordinates
for Instant Image Cloning", SIGGRAPH 2009). On a disc the harmonic
interpolant has a closed form, the Poisson integral, so there is no
iterative (Jacobi or multigrid) solve: with `N = clamp(⌈2π(r + 1)⌉, 16,
256)` boundary samples `b_k` at `p_k` on the circle of radius `r + 1`,
`M(q) = Σ b_k / |p_k − q|² / Σ 1 / |p_k − q|²` (weights floored at
`1e-4`). Each `b_k` averages bilinear samples at `r + 0.5` and `r + 1.5`,
so a dust speck's own soft edge is not the boundary. It is per pixel and
independent, so the GPU (`spots.wgsl`) evaluates it in one pass and the
CPU twin (`image_domain::spots`) in one loop with the same samples in the
same order. Opacity is 1 inside `1 − feather` of the radius, falls to 0 at
the edge with a smoothstep, and is scaled by the spot's opacity. Every spot
reads the image as it was before any spot; patches blend in list order
(`spot_blend.wgsl`).

**Automatic source.** A spot placed without a source gets the candidate
with the least boundary mismatch (`image_domain::find_source`): 16
directions on rings at 2.2, 3 and 4 radii, starting to the right and
turning clockwise, kept only when their disc and surround are inside the
frame and clear of the spot; for a heal the mismatch is taken about its
mean (the membrane removes a constant offset), plus a penalty for texture
inside the candidate so neighbouring dust is not copied in. It searches,
as shot, the coarsest binned level on which the spot still spans 6 pixels
(`render_core::auto_source`), and ties keep the first candidate, so the
same spot on the same photo always finds the same source. While a click
is held the tool shows a provisional source at 2.2 radii (right, left,
down or up, whichever fits); the search runs on release.

**Develop view: only the affected tiles rerun.** The decoded planes
(`source` runs) are cached without spots. A spot change re-heals each
changed spot once per level (`runs.heals`), keyed by the spot's bits, the
level and the white balance (`viewport_renderer::tiled::spots`), and
re-blends only the planes or tiles whose `LinearKey.spots` hash changed,
i.e. those under a changed spot's old or new place (`runs.spots`); their
linear and spatial stages then rerun, and nothing else. A tile is drawn
only once the contexts of the spots over it are resident. `ui.inspect`
reports `render.stage_runs.{spots, heals}` beside the others, and the
`spot_drag_frame` bench measures a spot drag tick. Render-core
(`render_core::spots`) heals every spot once on the plane its strips read
and blends the patches into each strip before any later stage; export,
developed thumbnails and Library looks (#137) follow, and the CPU twin
matches the GPU within the spatial stage's parity tolerance.

**The tool.** Q (or Photo ▸ Spot Removal, `develop.spot.toggle`) opens
it (`apps/desktop/src/spots.rs`, overlay and toolbar `ui/spots.slint`); Q
or Return closes it keeping the spots and Esc (`develop.spot.cancel`)
undoes every step it made. One tool is open at a time: R from the spot
tool opens the crop tool and Q from the crop tool the spot tool, each
finishing the other. A click places a spot at the brush size, a drag
places and sizes it; a click on a spot selects it and shows its source
with a line to it, and either circle drags. Circles are the spots, so they
follow the zoom, but never draw smaller than 5 logical px; lines, labels
and the hit reach (4 px) keep their screen size (#147). Where circles
overlap at Fit the nearest centre wins. Backspace or Delete removes the
selected spot; H and C set Heal or Clone; `-` and `+` (or `=`) resize it
by 0.8 and 1.25, as do `[` and `]` where they need no modifier (on the
Danish layout they need Alt, so `-` and `+` are the keys there); the
toolbar's Size (log scale), Feather and Opacity sliders edit the selected
spot, or the brush new spots use when none is selected. Each operation is one undo step ("Add Spot", "Move
Spot", "Move Spot Source", "Resize Spot", "Spot Mode", "Spot Feather",
"Spot Opacity", "Remove Spot", "Reset Spot Removal"), a slider drag
previewing and committing on release; undo and redo keep the tool open.
The Before view shows the photo without spots. Reset All and the
section reset (`develop.spot.reset`) clear them.

*Visualise spots.* A (or the Visualise button, `develop.spot.visualise`)
replaces the photo with a grey edge view to find dust: each pixel's
luminance code against the mean of its 5 × 5 neighbourhood, times a gain
of `1 + t²/40` from the Threshold slider `t` (0…100), as grey. It is exact
integer arithmetic on the presented RGBA8 frame (`spot_visualise.wgsl`,
twin `apply_spot_visualise`), replaces the clipping overlay while on, and
is never exported, counted in the histogram or kept.

*Control channel.* `develop.spot.add` (`x`, `y`, optional `source_x`,
`source_y`, `radius`, `mode`, `feather`, `opacity`; without a source the
automatic one), `develop.spot.move` (`index`, `x`/`y` and/or
`source_x`/`source_y`), `develop.spot.remove`, `develop.spot.set`
(`mode`, `radius`, `feather`, `opacity` of `index` or the selected spot),
`develop.spot.select`, `develop.spot.resize` (`factor`),
`develop.spot.reset`, `develop.spot.visualise` (`enabled`, `threshold`),
`develop.spot.toggle`, `develop.spot.done` and `develop.spot.cancel` work
with the tool open or (the editing ones) closed. `ui.inspect` reports the
open photo's `spots` (stored-frame fractions plus `output`, where each
lands in the developed frame an export shows) and, while the tool is
open, `spot_tool` (`selected`, `dragging`, `brush`, `visualise`,
`on_screen` circles in physical viewport pixels).
