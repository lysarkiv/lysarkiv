### Film stage: rendering a film look (#479)

Part of film simulation (#336); the design is
[Film simulation](../design/film-simulation.md), sections 4 and 7. The
edit model is [Film look](film-look.md#film-look-the-edit-model-478), the
CPU model `crates/film-model` and the GPU stage `crates/film-gpu`. This
step makes a film look render in previews and exports.

**Where it runs.** After white balance, exposure, highlight recovery,
the tone and colour controls, masks and the camera profile's matrices and
HueSatMap, on scene-linear Rec. 709 (clipped to non-negative up to
process 18; from process 19 negative channels are kept). It replaces
the base tone curve and the profile's look table and tone curve. After it
come the LUT (a camera-log LUT reads the film's display values, as a
Display LUT), the Tone Curve, Colour Grading, the post-crop vignette,
grain (#265) and the overlays. The Exposure-style post-crop vignette darkens
the film's display output (in linear light) rather than the scene.

**Slides are brightened as a scanner does.** spektrafilm shows a scanned
slide as it is: clear film just below white. To reach the photo's
brightness the match then gives the film more camera exposure, which puts
skies and other highlights on the flat end of the slide's curve, where
they turn grey and lose their colour. A slide scanner brightens the slide
instead. With the look's `slide_view_gain` on (new slide looks; Film ▸
Brighten like a slide scanner), the stage sets
`film_model::Scanner::view_gain` to `SLIDE_VIEW_GAIN` (1.5, about 0.6
stop), a gain on the scanned light applied through the scan's XYZ to RGB
matrix, so the CPU and the GPU both have it. The match then needs about
0.4 stop less camera exposure, and the ColorChecker's greys come within
about 1 to 4 L* of Fotufilm's slide view (see
[Film check](film-check.md)). Negatives and prints, and looks saved before
the setting existed, are unchanged.

**New slide looks use grey-referenced couplers.** With the look's
`grey_referenced_couplers` on (new looks), the stage calls
`film_model::Look::develop_grey_referenced`. In real film each colour
layer holds back the others as it develops (interimage), which is where
much of a slide's saturation comes from; spektrafilm's couplers shift each
layer's exposure and give slides much less of it. For a colour slide whose
layers record red, green and blue (printed or scanned), the couplers then
act on how far each layer's exposure lies from the others', so greys stay
on the published curves and no curve can fold at any strength.

The strengths come from the film's dyes unless the pack gives them:
spektrafilm's coupler gammas for positives, times a level of 1.52, times
how much the film's dyes absorb outside their own band compared with
Provia 100F's (`couplers::grey_referenced_gammas`). Dyes that absorb more
on the side need more interimage for the same colour, so Velvia 50 gets
about 0.9 times Provia's strength and Velvia 100 and Astia 100F about 0.4
times. The level was fitted on Fujifilm's published colour differences
between Provia 100F, Velvia 50, Velvia 100 and Astia 100F. A pack can give
its own strengths instead: a stock whose `couplers.toml` table (or the
defaults section it falls under) sets `grey_referenced = true` keeps that
table's gammas as they are.

Looks saved before the setting existed load with it off and render as
they did. Choosing the stock again in the Film panel makes a new look,
which has it on. There was no model version step: the setting is left
out when off, so earlier documents keep their shape and their cache
keys. Negatives, black and white and colour infrared films are
unchanged. More in `crates/film-model/README.md`.

**Slides are placed as metered.** Settings › Develop › Film exposure
(preference `develop.film.exposure`: `meter`, the default, `match` or
`off`) decides the exposure the app sets when a film is chosen, its output
changes or Film is turned on (`apps/desktop/src/film.rs`, `matched`).
`match` is the brightness match above, `MatchFrame::matched`: the film's
centre-weighted median about as bright as the photo's. `meter` places a
slide scan as a careful photographer with a light meter would,
`MatchFrame::metered` in `crates/render-core/src/film_match.rs`:

- The film's speed points come from ISO 2240 (reversal films): on its
  neutral ISO visual density curve (`film_model::Plan::neutral_visual`;
  ISO 5-3 visual density, V(lambda) times CIE illuminant A), in the
  model's log exposure under the profile's reference light,
  `H_x` where the density is `D_min + 0.2` and `H_s` where it is
  `D_min + 2.0`; the speed point `H_m` is their geometric mean, and the
  speed is `10 / H_m` (`SlideSpeed`).
- A reflected-light meter (ISO 2720, K 12.5; lens factor q 0.65 from ISO 12232) set to
  that speed puts the scene's average at `q K / S = 0.8125 H_m`, 0.09
  below `log H_m`.
- The scene's average is the centre-weighted mean of the film's linear
  input luminance (an averaging meter that favours the centre), with the
  same weights as the match.

It reads the film's input, not the photo's rendering, so the slide view
gain does not move it, and grey-referenced couplers keep greys on the
film's published curves, so they don't move it either. Prints, negatives,
black and white films and black photos have no slide speed: `metered`
returns `None` and they are matched. On the sunny park test photo, Velvia
50 is metered at +0.24 EV, 0.92 EV below the match (+1.16), and Kodachrome
64 at -0.13 EV, 1.21 EV below the match (+1.08). Velvia agrees with real
rolls; Kodachrome 64 comes out about 0.15 EV darker than real rolls
suggest. A snowy scene comes out darker still, as it would on film.
Differences of up to about 0.3 EV between two careful placements are a
photographer's taste, and the Exposure slider covers them.
The 0.2 and 2.0 densities above `D_min`, the geometric mean and `10 / H_m`
are checked against the published preview of ISO 2240:2003 (sections
5.6.3 and 6.1.1). The 1982 edition took `H_s` at a tangent point instead.
The density is ISO visual density as the standard asks. Two choices
differ from the standard. The light is the profile's reference light, not
ISO 7589's; on the lab's slide stocks ISO 7589's light moves the meter by
at most 0.01 EV. The standard also expects the slope
between the two points to fall between -1.4 and -1.8; the app does not
check it (on visual density 10 of the 20 slide profiles fall inside, 8 are
flatter, Kodachrome 64 among them at about -1.35, and the 2 colour infrared
films are steeper). Some slide profiles leave the dyes unknown at the ends
of the spectrum (Kodachrome 64 from 700 nm up); the meter counts those
bands as adding no density, so a reading sees the rest of the film, while
the renderer treats them as opaque. Reading visual density rather than
green Status A places most slides 0.05 to 0.17 EV darker, and the
Kodachromes 0.18 to 0.29 EV darker. K 12.5 is the common choice within ISO 2720's range of
10.6 to 13.4 (Canon, Nikon and Sekonic use 12.5, Minolta and Kenko 14),
and q 0.65 is the typical value from ISO 12232. Both come from
Wikipedia's Light meter and Film speed articles rather than the standards'
text. Across that range of K, the placement moves by -0.24 to +0.16 EV.
The model's exposure has no lux-seconds, so only the
placement relative to the speed points is used, never a speed in ISO.

The old switch, `develop.film.match`, is read once: `on` becomes `meter`
and `off` becomes `off`, and only the new key is written. The setting acts
only when a film is chosen, so saved edits keep their exposure.

**How it is built.**

- `render_core::film_stage::FilmAdapter` is the film stage. It implements
  `develop_settings::film::FilmStage` (whether a look can render) and
  `viewport_renderer::film::FilmRenderer` (render a window of a frame on
  the GPU or the CPU). `render_core::film_stage::install` installs both at
  startup. It is behind render-core's `film` feature, which the desktop
  app turns on by default (`apps/desktop`, feature `film`).
- It finds data by SHA-256 through a resolver, `Fn(&str) ->
  Option<PathBuf>`. Profiles and tables resolve to files; a stock's
  presets pin resolves to its pack folder. Without a presets pin it uses
  the paper's pack: the nearest folder above the paper with a `pack.toml`.
  Every file is checked against its hash when read. The print needs the
  pack's heat-absorbing filter curve
  (`filters/heat_absorbing/schott/KG3.csv`); a pack without it fails the
  look rather than printing with another filter. In the app the resolver
  is the film store's `FilmStore::resolve` (#481), so a pack added in the
  Film panel renders at once; tests and `look-drift` index a folder of
  packs (`folder_resolver`).
- The look travels through the pipeline as a 64-bit key
  (`develop_settings::film_key`, a hash of the look) in
  `EditParameters::film` and `FinalParams::film`. The film stage looks the
  key up again (`film_look_for_key`). The registry keeps every look for
  the life of the process, because a key can wait in an export job or a
  cache for any length of time. A look is about 1 KB, so 10,000 different
  Film slider values take about 10 MB. A look renders only when its status
  is Ready; any other status renders exactly as before, without the film.
- Plans (`film_model::Plan`) are cached per look and pitch (8 of them);
  profiles, tables and packs per hash.

**Settings.** Exposure scales the film's exposure, Print exposure the
print's. Yellow and magenta filtration shift the enlarger's filters from
the neutral ones the look records. Couplers, Halation and Grain amount
scale the stock's own values (0 turns the effect off); Grain size scales
the grain particles; Development time sets the profile's time. Diffusion
adds a Black Pro-Mist-like camera filter (the glow around lights) in
proportion to its strength; see "Camera diffusion" below.

**Size and grain.** The film frame is the cropped output. Its pixel pitch
is 35 mm across the developed frame's long edge, so cropping does not make
the grain bigger, and the grain's seed is the RAW's grain seed (#265).
Grain is drawn at positions in the frame, so a preview window, a tile or
the whole frame draws the same grain in the same place. A preview has a
coarser pitch than the export; it draws its grain as the export's grain
looks when shrunk (`Plan::match_preview_grain`).

**Previews.** The compositor composes the final pass in two passes
around the film. The first renders the film's input for the visible part
of the frame plus the film's margin, one pixel per screen pixel (one per
photo pixel past 100 %), into a float texture. The film's grid starts on
a whole screen pixel even when the photo does not (most Fit views), so
each screen pixel reads one film pixel rather than a blend of four. The margin reaches past
what is visible, so when zoomed in the session also asks for and draws
the tiles under it (`viewport_renderer::film::film_reach`), and keeps the
coarse plane underneath until they are all there. Otherwise the film
would read black past the visible tiles, and the edges would change with
the pan. Those margin tiles must fit the GPU cache beside the visible
ones: when they do not, they come from a coarser level, or the film reads
its margin from the plane (`develop_pyramid::film_margin`). Once all of
them are there, the frame draws only the visible and margin tiles, not
other resident ones (overscan, or 1:2 tiles Fit left under the visible
ones): nothing protects those, so their stage outputs could be evicted
and made again under new ids, and the film's input would change at every
compose. A frame whose drawn plane the cache did not keep is not retained
either, so a running film job of the same layout is reused (#513).
film-gpu renders it on the compositor's own device without it
leaving the GPU (#336): a small pass turns the float texture into a
storage buffer (and counts the pixels no plane covered),
`FilmGpu::render_window_on_gpu` renders from that buffer into another,
and a small pass stores the result in a half-float preview texture.
The film render itself and exports still use full precision. A film
renderer without that entry point gets the window read back and its
output uploaded, as before (`FilmRenderer::render_on_gpu` refuses by
default); so does film-model on the CPU when the GPU refuses
(`GpuError::Device`, or a window too big for the device). A window whose
buffers are bigger than the device can bind
(`max_storage_buffer_binding_size`, `max_buffer_size`) takes the copied
path before anything is made or bound, and film-gpu then renders it in
tiles; the buffer setup also runs in a validation error scope, so a
device that rejects it falls back too instead of panicking. Both paths
give the same pixels. The second pass is the normal final pass with the film's
output in place of the display step. The CPU compositor
(`compose_on_cpu`) does the same two steps with film-model, without
keeping the output. The crop tool shows the photo without the film.

**Keeping rendered views.** Develop keeps a whole-frame Fit render as
its base and also keeps recent settled windows from closer views. During
a pan or zoom, it shows the finest window that covers the view, or the
scaled Fit base. If there is no suitable window, it renders a draft.
When a view settles, it skips the film render if a kept window has the
same scale and film grid and covers the view and its blur margin.
Matching the grid keeps grain in the same place. Otherwise it renders
the new window and keeps it once the source tiles are ready.

After a film change in a close-up, Develop shows the new window first.
Once the GPU is free, it makes a new whole-photo Fit base from the
current Fit plane. Panning can then use that base without a round trip
to Fit. That base is softer than a settled Fit on a large display,
which draws a finer level: going back to Fit renders the sharp one,
and it replaces the warmed base. A held slider never starts a warm-up,
even while the pointer rests. The GPU compositor reads the coverage
count before submitting the film, so it can take new gesture input
while the settled window is still rendering.

The cache is shared across the compositor's visible panes. It keeps at
most the smaller of 512 MiB and 1/32 of physical RAM (128 MiB if RAM size
is unknown). All kept textures are `Rgba16Float` (8 bytes per pixel),
including the Fit base: that is the whole photo at Fit size, not a
full-resolution 8-bit copy. A close-up keeps only its rendered window
and its blur margin.
On a 5K display the Fit base and one 1:1 window take about 266 MiB, so
going back and forth between Fit and 1:1 never renders again, and there
is room for a second 1:1 window, so panning back to the last 1:1 area
does not render either.
Each view's newest output is kept outside the cap, so a still view or a
slider after the film can always reuse it, even where one output is
bigger than the cap (an 8 GB Mac at 1:1 on a 5K display). A Fit base
made in the background never takes the last-output allowance. The rest share
the cap: drafts and partial outputs go first, then least recently used
windows, and the Fit base last. This budget counts only retained film outputs, not the
renderer and its working buffers. A photo switch, an edit the film
reads, a change to the film look or stage parameters, or leaving
Develop and the Loupe drops that view's outputs. A slider after the film
(LUT, Tone Curve, Colour Grading, post-crop vignette, grain) does not
change the film's input, so it keeps the kept windows, does not draft and
reuses the output. The same unchanged inputs can still reuse a result without
reading pixels back: the cache remembers the input plane IDs, not the
textures themselves.

**Drafts while dragging (#336).** A slider before the film (Exposure,
the tone and colour controls), or a Film slider, runs the film again on every move. At Fit on a 5K display that is
a 13-megapixel window and about 210 ms a move. So while a control is
being dragged, the film renders as a draft: its pixels are 2, 3 or 4
screen pixels wide, the fewest that keep the window within 1.2 megapixels
(`viewport_renderer::film::draft_factor`, `DRAFT_PIXELS`), and the
compositor stretches it to the screen. The pixel pitch grows with the
pixels, so halation, diffusion and the other blurs reach as far across the
photo, and the plan is the same one the full frame uses. The draft looks
the same apart from fine detail.

- The app says when the edits are live input (`Change::Preview`: a drag,
  a preset or LUT hover) with `DevelopView::set_edit_drag`. The film
  drafts while such input keeps changing the edits. On release (a
  committed step) the frame settles at once; if the pointer rests, it
  settles `SETTLE_DELAY` (150 ms) after the last change. Pan, zoom and
  white balance drags draft the film too, as they already draft the
  frame. A frame with a draft film is reported as a draft, so the
  presentation gate and the control channel wait for the settled frame.
- Slider and white balance drags do not use the film from an older
  edit, even if the view is moving. The content generation
  (`FilmField::content`) also changes for a detail preview or a camera
  profile bound when the photo opens.
- Grain stays in the draft. It is drawn at film-pixel positions in the
  frame with the photo's seed, and the draft's grid does not move while a
  slider moves, so it does not flicker or swim; it is the full grain as it
  looks shrunk (`Plan::match_preview_grain`), stretched. Hiding it would
  make the photo jump between grainy and clean on every press and release.
- The settled frame is the same as a frame that never drafted, to the
  byte. Exports never draft.
- Moves are not queued: the app composes on its next pump, with the newest
  edits, so a move that arrives while a frame renders replaces any older
  one.

**Yielding to the live viewport.** Develop and the Loupe share a GPU
queue with the interface. A large, uncached settled Film window runs on
a worker that submits up to eight compute dispatches at a time and waits
for that batch before sending another. This leaves gaps
for the interface and a new pan to submit their work. If the view or the
Film input changes, the worker stops between batches and the partial
result is discarded. The interface can still draw from the kept Film
outputs while it waits; a complete window follows the same cache rules
as a synchronous render. Small windows and offline renders use the
existing path.

On the fallback path the film's input is read back and its output
uploaded in row bands on several threads, straight from the mapped buffer.

Measured on an M2 Ultra (`preview_timing`, Portra 400, a 6000-pixel
photo, Fit), median of 7 moves, on screen without reading the frame back.
The last two sizes are Fit on a 5K-class display at 2×: a 3:2 photo in the
viewport of a 2560 × 1440 and a 3008 × 1692 window. "Before" is main
before #336's faster film-gpu and GPU-resident film (after its drafts).

| Frame on screen | Exposure | Exposure, dragged | Film slider, dragged | Colour Grading | Settled on release |
|---|---|---|---|---|---|
| 1920 × 1080 | 33 → 16 ms | 11 → 5 ms | 15 → 9 ms | 0.9 → 0.8 ms | 32 → 15 ms |
| 2560 × 1600 | 58 → 26 ms | 19 → 9 ms | 22 → 12 ms | 1.1 → 1.0 ms | 57 → 25 ms |
| 3720 × 2480 | 150 → 58 ms | 20 → 10 ms | 23 → 13 ms | 1.8 → 1.6 ms | 151 → 57 ms |
| 4476 × 2984 | 218 → 90 ms | 18 → 9 ms | 21 → 12 ms | 2.2 → 2.1 ms | 218 → 90 ms |

At 4476 × 2984 the settled frame was the pass before the film and its
readback (22 ms), film-gpu (155 ms: 18 ms copying the input in, 131 ms on
the GPU, 3 ms reading it out), uploading the output (26 ms) and the pass
after it. Now the copies are gone and film-gpu takes about 80 ms on the
GPU (see film-gpu's README for how the blurs got faster). Planning a new
look takes 2–3 ms.

Panning and zooming (`pan_zoom_timing`: a 6000 × 4000 photo in a
4476 × 2984 viewport, gesture frames as drafts, then the settled frame).
1:1 is a photo pixel a device pixel, 100 % a photo pixel a point.

| Gesture | Frames while moving, median | Settled frame |
|---|---|---|
| Pan at 1:1, 40 px a frame | 25 → 2 ms (12 of 20 frames reuse the film, the rest draft in 12–18 ms) | 302 → 138 ms |
| Pan at 1:1, 8 px a frame | 25 → 2 ms | 325 → 153 ms |
| Pan at 100 %, 40 px a frame | 20 → 2 ms | 120 → 61 ms |
| Zoom Fit → 1:1 (12 frames) | 23 → 2 ms | 323 → 149 ms |
| Zoom 1:1 → Fit (12 frames) | 21 → 2 ms | 214 → 91 ms |
| Scroll zoom in from Fit (10 steps) | 22 → 2 ms | 132 → 58 ms |

The settled frame after a pan still renders the film for the new window.
Rendering a window bigger than the view, so a pan within it never
renders, would also need the session to develop and draw the tiles under
it; that is left for later.

**Exports.** `render_core` gathers the whole output's film input (12 bytes
a pixel: 720 MB at 60 MP) and renders the film once, on its own headless
GPU device in tiles with margins, or on the CPU when the GPU refuses. Tiles
give exactly the whole frame's pixels. A look the film stage cannot plan
(its data missing or unreadable) stops the export with
`RenderError::Film`, never an export without the film; a preview shows it
without the film, and the photo's film status says why.

**Camera diffusion.** The filter is four Gaussian lobes on the film plane
(σ 15, 44, 128 and 346 µm). Lobes of 6 px or wider are blurred on a
quarter-resolution grid, lobes from 3 to 6 px on a half-resolution grid
and narrower ones at full resolution (`film_model::diffusion::GRIDS`);
each grid is aligned to the frame, so tiles and windows agree. On the GPU
the full-resolution blurs and the expand back from each grid only cover
the pixels the later steps read (`Diffusion::fine_reach` around the
output), not the whole margin.

Its margin is not added in full on top of the later steps' margins
(halation, couplers, grain, sharpening): diffusion's reach is
`max(D − rest, ⌈D/2⌉)`, where D is seven σ of the widest lobe plus the
grid's sampling reach, and rest is the later steps' reach
(`Plan::diffusion_reach`). The outer half of the widest lobe's reach
changes the drawn pixels by under 0.001 ΔE00 even with lights 400× white;
cutting more costs up to 0.4. A smaller margin means a smaller film
window at 1:1 and fewer full-resolution tiles to develop around it.

film-gpu's scratch budget counts the input and output buffers only when it
copies them; `FilmGpu::render_window_on_gpu` uses the caller's buffers, so
a GFX-sized window at 1:1 with diffusion now fits in one tile. Timings on the
development Mac (`diffusion_timing` below, Gold 200, 4476 × 2984 viewport),
sharp frame after a Diffusion change:

| Photo, zoom | Diffusion 0 | Diffusion 100, before | Diffusion 100, after |
|---|---|---|---|
| 5184 × 3456, Fit | 88 ms | 100 ms | 97 ms |
| 5184 × 3456, 1:1 | 121 ms | 131 ms | 132 ms |
| 8256 × 6192, Fit | 78 ms | 90 ms | 87 ms |
| 8256 × 6192, 1:1 | 193 → 181 ms | 392 ms (2 tiles) | 231 ms (1 tile) |

Draft frames while dragging the slider take 12–25 ms, and pans reuse the
kept film output (about 2 ms), before and after.

**GPU limits.** The app asks the GPU for the biggest buffers every adapter
allows (`slint_render_bridge`, 4 GB on Apple silicon rather than the
default 256 MB), so film-gpu needs fewer tiles. Texture limits are
unchanged.

**Without the `film` feature** nothing installs a film stage: a photo
with a film look opens, says "Film simulation is not available in this
build", renders without it and keeps its settings.

**Tests.** `crates/render-core/tests/film.rs` needs the starter pack in
the folder `FILM_PACKS` names and a GPU; it skips without them, and fails
instead with `FILM_MODEL_REQUIRE_DATA=1` and `FILM_GPU_REQUIRE_ADAPTER=1`.
It checks three stocks on the three fixture RAWs against film-model's
whole-frame render (ΔE00 under 0.5), tiles against the whole frame, the
CPU fallback, an export after 300 newer looks, and preview timing;
`diffusion_timing` (with `FILM_DIFFUSION_TIMING=1`) times a Diffusion
drag, the sharp frame and a pan at Fit and 1:1;
`a_look_that_cannot_plan_fails_the_export` needs no data. `viewport-renderer`'s
`the_film_stage_matches_the_cpu_reference_in_every_view` checks the GPU
and CPU compositors against each other with a stand-in film, and
`the_film_reads_its_margin_and_reports_pixels_no_plane_covers` checks
`film_reach` and the uncovered count. `preview-service`'s
`a_zoomed_film_reads_its_margin_from_tiles_at_every_pan` zooms to 100 %
with a stand-in film that reaches past a tile: nothing is uncovered, and
each visible pixel is the same at three pan positions.
`a_film_margin_that_fills_the_gpu_cache_never_starves_the_visible_tiles`
pans a wide 100 % view whose margin does not fit beside the visible
tiles: every pan settles with all visible tiles drawn and nothing refused.
`a_wide_crop_with_a_film_settles_after_each_zoom` uses a 65:24 crop whose
Fit is 1:2 tiles: at 1:1 the frame draws only its plan, also after Fit
and after a film change, and gliding back to Fit settles.
`viewport-renderer`'s `a_film_draft_is_cheaper_and_the_settled_frame_is_unchanged`
checks that a draft renders a quarter of the window and looks close to
the full frame, that the settled frame after it is byte for byte what a
compositor that never drafted composes, and that a draft of a slider
after the film keeps the full output, and
`a_moving_view_shows_the_film_output_moved_or_scaled` that a pan or a
zoom draft shows the full-quality output moved or scaled (a pan the same
pixels), and renders when the look or the content changed, when the
output does not cover the view, and with the view still when a white
balance correction or a plane developed again changed what the film reads.
`a_film_window_too_large_to_bind_goes_through_the_cpu` composes a window
over an 8 MB storage binding limit: it goes through the CPU, with the same
pixels, instead of panicking. render-core's `the_film_on_the_gpu_matches_the_copied_film`
checks that the GPU-resident film gives the copied path's frame, in one
tile and in 16, and `pan_zoom_timing` times pans and zooms.
`preview-service`'s
`a_dragged_slider_drafts_the_film_and_settles_at_full_quality` drags
Exposure at a 5K-class Fit: every frame is a draft within the draft's
budget, the view settles on its own after the settle delay or at once on
release, and the settled frame equals the one before the drag; a white
balance drag after it renders a draft rather than the old film. `a_pan_after_a_detail_preview_shows_the_photos_film`
pans just after a Sharpening mask preview is turned off: the film renders
again and the frame is the settled frame of that view.
`look-drift`'s `film` recipe renders the film when `FILM_PACKS` is set.
