### How the slide film work was checked against real slides

Part of [film simulation](../design/film-simulation.md). This explains how the slide film changes
were tested: what they were compared with, how, and what is still open.
The [film stage](film-stage.md) and [film check](film-check.md) describe
the code. This page is about the evidence.

The work was done as a lab notebook kept outside this repository: about 70
numbered entries, each with a question, predictions written down and
committed before measuring, the measurements, and what held and what
didn't. The numbers below come from it.

#### What we compared with

- **Real slides.** My own slides, scanned on a Nikon LS-50 with VueScan to
  linear DNG (raw scanner values, no auto levels). The main reference is a
  roll of Velvia 50 shot in 2009 on a Leica M6 at ISO 50, metered by hand.
  Other rolls (more Velvia, and Kodachrome 64) were used to check that the
  findings repeat.
- **Scanner calibration.** Scans of IT8 slide targets with published
  measurements were used to correct the scanner's own colour. Without it,
  this scanner and pipeline read slides at about 0.75 of their real
  colourfulness, which would make any model look over-saturated. The
  target data has no licence to share, so the values derived from it stay
  out of this repository.
- **Manufacturer data.** Fujifilm's and Kodak's data sheets: characteristic
  curves, spectral sensitivities, dye densities, and Fujifilm's
  same-subject saturation comparisons between its slide films. These fix
  the order the films should come in: Velvia 50 about 1.12 times as
  colourful as Provia 100F (the published figure is against Fujichrome 50,
  so the range is about 1.06 to 1.19), Velvia 100 similar, and Astia 100F
  about 0.9.
- **Sourced rules.** The checks in [film check](film-check.md), each tied
  to a published source.
- **Digital photos of similar scenes**, rendered through the model, for the
  model side of the comparison. A set of 32 frames covers daylight, skies,
  foliage, dusk and night.

#### How we measured

- **Slide colour, not screen colour.** Colourfulness is measured on the
  slide itself (its dye densities seen under the viewing light), not on the
  sRGB image, which clips saturated colours and would hide differences.
- **One number for "how colourful".** The 90th percentile of chroma over a
  frame or a roll, so a few extreme pixels don't decide it. Real over model
  is that number for the real slides divided by the model's. 1.0 means the
  model is as colourful as the real film.
- **Two exposure conditions.** Real slides turned out to be about 0.6 EV
  denser than a straight brightness match puts the model, and exposure
  alone moves the ratio a lot. So each comparison is made twice: with the
  model metered as a light meter at box speed would (the slide meter), and
  with the model's exposure set so its density matches the real slides'.
- **Uncertainty.** Ratios come with 90 % intervals from resampling frames.
- **One change at a time.** To find what causes a difference, parts of a
  film profile (curves, dyes, sensitivities, coupler strengths) were
  swapped one at a time between films, and each change was measured alone.
- **Predictions first.** Each test wrote down its expected numbers and a
  decision rule before running. Several predictions failed, and those
  results are kept, not dropped.

#### What it found, in short

- **On the Velvia 50 roll, real over model was about 1.35** with the
  shipped profiles and engine.
- **The missing layer effect was the main contributing factor.** In real
  development, each colour layer holds back the others, which is where much
  of a slide's colour comes from. spektrafilm models this with DIR couplers
  plus a pre-correction that keeps greys neutral. That pre-correction makes
  the curve steeper without limit in dense tones, so turning the effect up
  folds dense tones towards violet.
- **Grey-referenced couplers** apply the same effect as a shift that is
  zero on greys, so no pre-correction is needed and nothing folds. Each
  film's strength is set by one rule from its own dyes' side absorption,
  relative to Provia 100F, times one level.
- **The level, 1.52, was chosen on the evidence.** At 1.52, Velvia 50
  matches Fujifilm's comparison (1.007 of the target) and the real roll
  (real over model about 1.05 at metered exposure, and 0.98 at matched
  exposure, with an interval of 0.84 to 1.21). Fujifilm's film order holds at any level. Above about 2.0,
  Velvia 50's shadows turn violet, so the evidence allows no more than that.
- **Exposure and viewing matter as much as colour.** A slide placed by a
  meter at box speed and shown about half a stop brighter, as a slide
  scanner shows it, is much closer to the real slides than a straight
  brightness match.
- **Clipping was not a large contributing factor.** Removing the clip in
  front of the film changed nothing on these frames. Natural daylight
  scenes almost never leave sRGB after the camera matrix. Saturated deep
  blues do get clipped at the output, which is what Display P3 export
  helps with.

#### What is still open

- **Cool hues.** Real slides still carry somewhat more colour in blues and
  cyans than the model, and slightly less in warm colours.
- **Velvia 100 and Astia 100F** use template dye spectra that are purer
  than the real films'. That makes Velvia 100's dark greens duller than
  Velvia 50's. The fix is measured dyes for all slide films, which needs a
  data set we can ship. It is profile data, not code.
- **Kodachrome 64** is still about 20 % less colourful than the real roll,
  and needs a Kodachrome target to settle.
- **Few references.** One main roll, and different scenes on the real and
  model sides. Same-scene pairs (a slide and a digital photo of the same
  view) would be stronger evidence.
