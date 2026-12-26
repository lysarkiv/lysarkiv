### Perspective and lens distortion (#121)

> Historical note: this page refers to the former `pwl` tool, removed in #503.

Vertical and Horizontal (keystone) perspective and a manual Distortion
(barrel/pincushion) slider extend the geometry above from an affine map to
one *inverse* map, output → source, that every consumer samples through:

```text
output/screen ─affine─▶ canvas ─P⁻¹ (homography)─▶ lens-corrected ─radial─▶ oriented ─orientation─▶ stored
               crop + straighten                   (perspective)           (distortion, #92)
```

- **Spaces.** A new *canvas* space sits between output and oriented: the
  corrected frame, the oriented frame's size. The crop and straighten angle
  are now defined on the canvas (identical to the old oriented frame when
  there is no correction), and the tool square shows the canvas.
- **The map.** `image_domain::Warp` holds the chain as
  `out(radial(project(H · p)))`: a 3×3 homography `H`, the radial
  polynomial and a 2D affine `out`, so an affine before it (output or
  screen pixels → canvas) folds into `H` and one after it (oriented →
  stored) into `out`. `image_domain::SourceMap` is either a plain affine or a
  `Warp`; `Framing::output_to_stored`, `tool_to_stored` and
  `canvas_to_stored` return it. With every slider at 0 `Geometry::warp`
  returns `None`, the map stays `SourceMap::Affine`, and every consumer runs
  its old code path unchanged, so default output is byte-identical.
- **Perspective.** Coordinates are normalised about the frame centre by the
  half-diagonal `s`, and the camera is a pinhole of focal length `s`.
  Correcting converging lines is a virtual rotation of the camera about its
  centre of projection, the textbook rotation-induced homography `K R K⁻¹`
  (`K = I` in these units): `P = T · R(ω)`, `R` by Rodrigues' formula from
  `ω = (ω_x, ω_y, 0)` (Vertical tilts about the horizontal axis,
  Horizontal about the vertical), `T` re-centres the image of the frame
  centre and keeps the local scale there. `P⁻¹ = Rᵀ · T⁻¹`. Points with
  `w ≤ 0` (behind the virtual camera) have no source. Sliders are linear
  in angle, ±100 = ±40°. Signs follow Lightroom: Vertical below 0 widens
  the top (fixes a camera tilted up), Horizontal above 0 widens the right.
  Because `ω` lies in the image plane, quarter turns and the flip turn or
  mirror it exactly: `Geometry::rotate_clockwise` maps `(V, H) → (H, −V)`
  and the flip negates H, so turning a corrected photo turns its
  correction with it.
- **Radial distortion.** The lens-corrected point `n` is recorded at
  `n · (1 + k₁r² + k₂r⁴ + k₃r⁶)` (the Brown–Conrady radial polynomial,
  centred on the frame). Distortion sets `k₁ = −D/100 · 0.25`: positive
  corrects barrel distortion (the corners are drawn from nearer the
  centre). Past the first radius where `r(1 + …)` stops increasing the
  polynomial folds back, so points there have no source.
- **How #92 plugs in.** The RAF's embedded distortion profile is another
  radial term in the same slot (see
  [Lens profile corrections](lens-profile-corrections.md#lens-profile-corrections-92)): its fitted
  `k₁…k₃` are added to the manual `k₁` and its fill scale goes into `out`,
  so the shader, the CPU twin, render-core and the planner need no new
  stage. Chromatic aberration would be a per-channel scale of the same
  radius.
  Guided perspective (#129, drawn lines) solves for a `Tilt` and writes the
  sliders through `Tilt::to_sliders`.
- **Guided perspective (#129).** `image_domain::solve_guides` takes guides
  (segments of the oriented frame tagged vertical or horizontal) and the
  current geometry, and returns the Vertical, Horizontal and straighten
  values that make them plumb and level. Each guide is mapped through the
  current radial correction (`undistort`, the inverse of the radial
  polynomial up to its fold) and normalised; under `P = T · R(ω)`, `T`
  keeps directions, so a guide from `a` to `b` points along
  `Rot(θ) · (π(R(ω)b) − π(R(ω)a))` in the result (`π` the perspective
  division). The residual of a guide is its angle from its axis there; a
  Levenberg–Marquardt fit of `(ω_x, ω_y, θ)` with a numerical Jacobian,
  every step clamped to ±40° of tilt and ±45° of straighten, is started
  from the current values and from no tilt, and keeps the better fit. In
  vanishing-point terms two guides of an axis fix that axis' vanishing
  point and the result has them along the axis exactly when the corrected
  rotation maps it there, two conditions. So one guide straightens only (a
  line cannot tell a tilt from a turn; the turn is the smaller change), two
  verticals solve Vertical and straighten, two horizontals Horizontal and
  straighten, two and one all three exactly, and two and two all three in
  the least-squares sense (the model's focal length is the half-diagonal,
  so two vanishing directions are orthogonal only when the photo's field
  of view matches). One vertical and one horizontal straighten only. What
  is not solved is kept. Guides on one line or shorter than 1 % of the
  half-diagonal are errors; a residual over 0.5° is reported as
  inconsistent. `Warp::to_canvas`, the exact inverse of `to_source`
  (inverse of the affine, then the radial polynomial by bisection, then
  `H⁻¹`), maps guides back to the screen for drawing. Tests project lines
  through a known keystone (and distortion) and recover it, check quarter
  turns and the flip, and the degenerate cases.
- **Constrain crop.** Always on. `Framing::new` shrinks the crop about its
  centre, keeping its aspect, until its outline (64 samples per edge, a
  `2·10⁻⁴`-of-half-diagonal margin, so the result does not depend on the
  resolution) shows only the oriented frame. A crop whose centre the
  correction pulled to an edge (less than half of the scale it would get at
  the canvas centre) first moves the least distance towards the centre.
  The stored crop is never rewritten, so returning the sliders to 0
  restores the framing exactly, and a slider change re-fits immediately.
  The crop tool's drags, presets and straighten use the same outline test.
  Not done this round: Lightroom's extra Rotate, Aspect, Scale and X/Y
  offset sliders and an unconstrained mode, and the crop is not the
  maximal inscribed rectangle.
- **Stages.** Geometry is not part of the source, linear or spatial stage
  keys, so a slider tick only re-frames: the GPU recomposes resident tiles
  through the new map and the planner requests just the newly visible
  tiles. The spatial stage (sharpening, noise reduction) keeps running in
  source orientation before the resample, like straighten.
- **GPU viewport.** `ComposeView::screen_to_stored` is a `SourceMap`. The
  frame uniform (now 192 bytes) carries the affine rows plus the
  homography, `k₁…k₃`, the fold radius and an enable flag; `tiled.wgsl`'s
  `stored_at` ports `Warp::to_source` (f32 on the GPU, f64 in the CPU twin,
  within one code). Points without a source map to `OUTSIDE`, far from
  every core, so they letterbox; supersamples without a source are skipped
  (on both twins) so a pixel at the edge cannot pick up whichever tile's
  clamped edge texel. Supersampling uses the largest local scale on a 5×5
  grid. A draw's scissor comes from a 48×48 grid of screen cells, each with
  the padded stored bounds of its corners; cells with a corner without a
  source can reach any tile.
- **Tile planner.** `plan_view_within` cuts the visible rectangle into
  16×16 cells and maps a 33×33 grid of it (each cell's corners, edge
  midpoints and centre). A cell's stored box is the bounds of its nine
  points grown by twice the largest midpoint sag plus a pixel (how far the
  curve can bow between samples), or by the cell's size when a point has no
  source; the footprint is their union, and only tiles under some cell's
  box (plus the sampling reach) are planned. The cells are built once per
  rectangle and shared by the bounds and the tile filter, and the plan
  carries the settled level (`ViewPlan::settled_target`) so a draft compose
  does not plan twice: a warped plan pair at 100 % costs about 1.5 ms in a
  debug build (it was about 40 ms with the earlier 64×64 grid, which a
  profile-corrected photo now pays on every pan, #92).
- **Renders.** render-core's warped path develops the crop's stored bounds
  (`develop_pyramid::map_bounds`, 256 samples per edge) and averages a
  sub-pixel grid sized by the largest local scale over the frame. Strips
  own samples exactly as for straighten (by the upper tap), and an 8-column
  cell index tells each strip which columns can reach it, so the pixels
  stay independent of the worker count. Export dimensions are the
  constrained crop's size.
- **Thumbnails and stand-ins** use `frame_preview`, which builds the same
  `Framing` on the embedded preview, so they show the same corrected crop.
- **Controls.** Three registry controls in `Section::Geometry`, each
  −100…100 in whole steps, default 0: `geometry.perspective_vertical`
  ("Vertical") and `geometry.perspective_horizontal` ("Horizontal") under
  a Transform heading, and `geometry.distortion` ("Distortion") under
  Lens, at the end of the Develop panel (sliders
  `slider.geometry.perspective_vertical`, ...). They are ordinary
  registry rows: a drag previews live and its release commits one undo
  step ("Undo Vertical"), double-clicking the label resets, `develop.set`
  and `develop.reset` and `pwl render --set
  geometry.perspective_vertical=-40` (or `distortion=40`) take them.
  Vertical and Horizontal travel with the Crop & Rotate section on
  copy/paste and reset; Distortion travels with the Lens section (#92),
  with the lens profile switch. They are not crop tool
  settings, but while the crop tool is open (#170) the panel's Vertical,
  Horizontal and Distortion (drag, double-click reset, `develop.set` and
  `develop.reset` with only these ids) and Profile corrections
  (checkbox, Photo menu, `develop.lens.profile`) change the tool's
  session instead of closing it (`CropTool::set_perspective`,
  `set_lens_corrections`): the crop view, overlay, ruler and guides
  follow the new warp, the crop refits inside it by the straighten
  constraint on the combined warp (a crop shrunk during one drag grows
  back if the drag returns; after the release it stays, as with
  straighten), Done commits them with the crop as one "Crop" step and
  Esc takes them back. Every other Develop control (tone, colour,
  detail, white balance, black & white, LUT, paste, the resets, Update
  Process, undo and redo) still commits the crop session and closes the
  tool before its own step, since Esc could not take a tone change back
  without mixing undo steps; the white balance menu and
  `develop.white_balance` used to drop the crop preview while leaving the
  tool open, and now close it the same way. The edit summary lists them
  only when non-zero.
- **Checks.** `ui.inspect` reports `framing` in Develop: the output size,
  the stored crop, its centre, the three sliders, `warped`, and
  `outline_outside`, how many of the output outline's samples (64 per
  edge) map outside the photo (0 means no empty corners).
  `export.start` takes an optional `size` (`original` or a long edge).
  `cargo xtask control-demo` sets Vertical −60 and Distortion +40 on the
  GFX fixture and checks that the stage runs do not change, the fitted
  crop shrinks with its aspect kept and shows no empty corners, an
  original-size export has the fitted size and differs from the
  uncorrected one, and that back at 0 the framing and the export are
  identical to before.

The maths is derived from first principles and textbook projective
geometry; see the technology register.
