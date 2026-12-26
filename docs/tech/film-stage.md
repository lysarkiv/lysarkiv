### Film stage: rendering a film look (#479)

Part of film simulation (#336); the design is
[Film simulation](../design/film-simulation.md), sections 4 and 7. The
edit model is [Film look](film-look.md#film-look-the-edit-model-478), the
CPU model `crates/film-model` and the GPU stage `crates/film-gpu`. This
step makes a film look render in previews and exports.

**Where it runs.** After white balance, exposure, highlight recovery,
the tone and colour controls, masks and the camera profile's matrices and
HueSatMap, on scene-linear Rec. 709 clipped to non-negative. It replaces
the base tone curve and the profile's look table and tone curve. After it
come the LUT (a camera-log LUT reads the film's display values, as a
Display LUT), the Tone Curve, Colour Grading, the post-crop vignette,
grain (#265) and the overlays. The Exposure-style post-crop vignette darkens
the film's display output (in linear light) rather than the scene.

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
is not in the model yet and does nothing.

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
the pan. That is read back and
rendered with film-gpu on the compositor's own device, or film-model on
the CPU when the GPU refuses (`GpuError::Device`, or a window too big for
the device). The second pass is the normal final pass with the film's
output in place of the display step. The last film output is kept: a
slider after the film (LUT, Tone Curve, Colour Grading, vignette, grain)
reuses it and skips the film. The CPU compositor (`compose_on_cpu`) does
the same two steps with film-model, without keeping the output.

Measured on an M2 Ultra (`preview_timing`, Portra 400, a 6000-pixel
photo), median per slider change, two runs:

| Preview | Before the film | Film slider | After the film |
|---|---|---|---|
| 1920 × 1080 | 36–37 ms | 39 ms | 9.5 ms |
| 2560 × 1600 | 65 ms | 67–68 ms | 18 ms |

Most of a Film slider is film-gpu itself (28 ms and 50 ms); planning the
new look takes 2–3 ms. Reading the film's input back and uploading its
output costs a few milliseconds more; keeping it all on the GPU would need
a film-gpu entry point that takes and returns GPU buffers. The crop tool
shows the photo without the film.

**Exports.** `render_core` gathers the whole output's film input (12 bytes
a pixel: 720 MB at 60 MP) and renders the film once, on its own headless
GPU device in tiles with margins, or on the CPU when the GPU refuses. Tiles
give exactly the whole frame's pixels. A look the film stage cannot plan
(its data missing or unreadable) stops the export with
`RenderError::Film`, never an export without the film; a preview shows it
without the film, and the photo's film status says why.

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
`a_look_that_cannot_plan_fails_the_export` needs no data. `viewport-renderer`'s
`the_film_stage_matches_the_cpu_reference_in_every_view` checks the GPU
and CPU compositors against each other with a stand-in film, and
`the_film_reads_its_margin_and_reports_pixels_no_plane_covers` checks
`film_reach` and the uncovered count. `preview-service`'s
`a_zoomed_film_reads_its_margin_from_tiles_at_every_pan` zooms to 100 %
with a stand-in film that reaches past a tile: nothing is uncovered, and
each visible pixel is the same at three pan positions.
`look-drift`'s `film` recipe renders the film when `FILM_PACKS` is set.
