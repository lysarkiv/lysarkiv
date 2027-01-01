### Film look: the edit model (#478)

Part of film simulation (#336); the design is
[Film simulation](../design/film-simulation.md), section 7. This step adds
only what an edit stores. Rendering is
[Film stage](film-stage.md#film-stage-rendering-a-film-look-479) (#479),
the GPU stage #480 and the Film panel and film store #481.

**What an edit stores.** `adjustments.film` (`develop_settings::FilmLook`,
settings schema 29) holds one film look, or nothing:

- `enabled`: `false` when Film is switched off; omitted when on. An off
  recipe is kept in the edit and excluded from the render settings and key.
- `model`: the film model the look was made with, the spektrafilm commit
  our port matches and the `film-model` crate's version
  (`{"spektrafilm": "28bf883", "version": "0.1.0"}` today,
  `FilmModel::current()`).
- `stock`, `paper` and `table`: each `{sha256, name}`. The paper is left
  out for a scanned negative or slide. The table is pinned by its `.npy`
  file's SHA-256.
- `presets`: the stock's presets from its pack (couplers, grain, neutral
  print filters, the enlarger's curves) as one `{sha256, name}`, or left
  out for spektrafilm's defaults (a profile added from a file).
- `neutral_filters`: the enlarger's neutral C, M, Y filters (Kodak CC) the
  look prints with, as the film store found or solved them. Left out
  without a paper, or until the store fills them in.
- `print_grade`: optional calibrated Ilford Multigrade FB Classic grade,
  stored as a string (`"00"`, `"0"` through `"5"`). An explicit grade
  sets absolute C/M/Y filtration instead of adding offsets to neutral,
  and a fixed print exposure offset for that grade that keeps mid grey
  at its grade 2 density. The offset is not stored in
  `print_exposure_ev`. If absent, the saved filter settings still apply.
- The Film settings, each left out at its default: `exposure_ev`
  (−5…5), `print_exposure_ev` (−3…3), `filtration_y` and `filtration_m`
  (−100…100 CC), `couplers`, `halation` and `grain_amount` (0…200 % of
  the stock's own, default 100), `diffusion` (0…100, default 0),
  `grain_size` (25…400 %, default 100) and `development_time` (the
  profile's own units, left out for the stock's default).
- `slide_view_gain`: `true` when a scanned slide is brightened as a slide
  scanner does ([Film stage](film-stage.md)). New looks write it on;
  a look without it (saved before it existed, or turned off) renders as
  spektrafilm does. Negatives and prints ignore it.
- `grey_referenced_couplers`: `true` when a colour slide film develops
  with grey-referenced couplers, with a strength that follows its dyes
  ([Film stage](film-stage.md)). New looks write it on; a look without it
  (saved before it existed) develops as before, with spektrafilm's
  couplers. Negatives, black and white and colour infrared films ignore
  it. Neither setting needed a schema step: each is left out when off, so
  earlier documents keep their shape.

Diffusion works like a Black Pro-Mist filter in front of the lens. It
softens detail and spreads light from bright areas before the film's
halation. A value of 50 is grade ½ and 100 is grade 1 (about 41% of light
is redistributed). Below 12.5 the effect fades smoothly to off, rather
than jumping straight to the first grade. Zero leaves the render and its
cache key unchanged. If a photo already had a nonzero value saved before
diffusion was available, it now renders with that value.

A film look never names a pack, a pack version or a path. A newer pack
doesn't change an existing photo. The photo keeps rendering with the data
and model it names, or shows that the data is missing.

The store computes a pack's preset pin by hashing `film-pack-v1` and a
NUL byte, then the raw SHA-256 digests of `pack.toml` and `SOURCES.toml`,
in that order. The source list records each data file's hash. Resolving
this pin returns the pack directory; resolving a profile or table pin
returns that file inside its pack. A table's `.toml` sits beside its
`.npy` file. Packs can share a table if their descriptors have the same
TOML values. Comments and formatting can differ. Each descriptor still
has to match its own hash in `SOURCES.toml`.

On load a hash must be 64 hex digits (it is lower-cased) and the model
must name a commit and a version, or the document fails, like a LUT id.
Names are cut to 256 characters. Settings must be finite and are clamped
to their ranges. The ranges are wide on purpose: widening one later would
need another schema step.

**When it does not render.** `FilmLook::status()` (and
`DevelopSettings::film_status()`) says whether this build renders the
look:

| Status | When | Message (`FilmStatus::message`) |
|---|---|---|
| Ready | The build's film stage renders this model and has every file | none |
| Off | Film is switched off for this photo | none |
| Not available | No film stage (a build without the `film` feature) | "Film simulation is not available in this build." |
| Other model | The stage does not render the model the look names | "This film look was made with another film model (…)." |
| Missing | Some of the data is not installed | "Kodak Portra 400 is not installed.", naming every missing file |

Each message ends with "The photo shows without its film look; the film
settings are kept." In every case but Ready the photo renders without the
film stage and its settings stay untouched. The build's film stage is
installed with `develop_settings::film::install_stage`; the app installs
render-core's (#479) over the film store when built with the `film`
feature. The Film panel can also tell whether its pinned data is missing
from the local store.

The render key adds `film_skipped` (`not_available`, `other_model` or
`missing`) while a film look does not render. A build that renders it
gets a different key, so it never reuses a preview made without the film
stage.

**Copy, paste, sync and presets.** Film is its own section
(`Section::Film`, id `film`) with the look as one structured value.
Copy Settings, Sync and Save Preset tick it by default, like the LUT. A
preset keeps the look by its hashes and names. Unlike a LUT, a preset's
film look is applied even when its data is not installed, so the photo
gets the look as soon as the data is there. A preset's Amount switches the
film look at any Amount above 0 rather than fading it.

**Process version (#199).** A film look does not add a process. No film
look is an exact no-op under every process, and the look's own model
version pins the film maths. The film stage's place in the pipeline is
the same under every process: after the tone and colour controls, before
the LUT. Its input is clipped to non-negative up to process 18; process 19
keeps negative channels. It replaces the process's base tone curve
(`BASE_V4` from process 4; none in processes 1–3) and the camera
profile's look table and tone curve. The film and paper are the tone
curve. `look-drift` has a `film` recipe for this (see
[Process versions](process-versions.md#look-stability-199)).

**Lightroom and XMP.** Lightroom has no film simulation. Today nothing
writes develop settings to Lightroom or to XMP (sidecars carry metadata
only). When something does, it leaves the film look out and says so.
Image exports bake the look in (#479).
