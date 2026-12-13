### Tone and colour controls (#56)

Contrast, highlights, shadows, whites, blacks, vibrance and saturation are
final-pass controls: `image_domain::ToneAdjustments` evaluates them per pixel
on exposed scene-linear RGB, after exposure and before the base tone curve
and the sRGB encoding, in `display.wgsl`'s `adjust()` on the GPU and in
`ToneAdjustments::apply` on the CPU (`final_pass_rgb8`, so render-core and the
viewport reference too). Both read the same packed uniform
(`ToneAdjustments::uniform`, two `vec4`s appended to the frame and viewport
parameters) and the same constants; `tests/tiled_gpu.rs` checks the GPU
against the CPU reference within one 8-bit code over several settings and
processes. Each control is −100…100 with neutral 0, step 5 in the panel, a
Light (the five tone controls, after Exposure) or Colour section, and
double-click reset; a drag is one undo step.

The model is the project's own, written in stops so that every control is a
smooth, strictly increasing curve (no tone inversion at any setting):

- Intensity is `n = (Y + max) / 2`, the mean of BT.709 luminance and the
  largest channel, and `s = log2(n / 0.18)` its stops from scene mid grey.
  Using luminance alone would leave saturated blues almost untouched by
  highlights and shadows; the largest channel alone would treat a dark
  saturated colour like a bright one.
- Contrast: `s + k·2.5·tanh(s / 2.5)`, `k = 2^(c/100) − 1`. Mid grey is
  fixed, the slope there is 2 at +100 and ½ at −100, and it fades to 1 a few
  stops away, so the ends do not run away.
- Highlights, shadows and whites: `s + A·σ(±(s − centre) / width)` with a
  logistic mask σ. Highlights centre at +1.25 stops (±1.5 stops at ±100),
  shadows at −2 stops with the mask rising towards black (±1.5 stops),
  whites at +2.5 stops (±1 stop), each 0.6 or 0.4 stops wide. Applied as a
  gain `2^(s' − s)`, so chromaticity is kept: −100 highlights pulls bright
  sky down without greying it, +100 shadows lifts dark areas without
  washing them out.
- Blacks moves the black end within 0.02 scene-linear: a positive value adds
  a neutral lift `½·b·0.02·e^(−n/0.02)`, a negative one maps intensity to
  `max(0, n − |b|·0.02·e^(−n/0.02))`, crushing the darkest tones.
- Saturation scales each pixel's distance from its luminance by
  `1 + sat/100`; vibrance multiplies that by `1 + vib/100·(1 − S)²·(1 − ½·skin)`,
  with `S = (max − min) / max`, so it boosts weak colours most and only half
  as much on skin-like hues (R ≥ G ≥ B, G 30–70 % of the way from B to R).
  −100 saturation is greyscale by luminance.

Because they are per-pixel functions with no neighbourhood, the final stage
key carries them (`FinalParams.tone`) and a change only recomposes: no tile
is re-developed at any zoom, and the drag tick's median is within about
1.3 ms of the exposure tick's (see "Durable Develop view" below).

Highlights and shadows are *global* in v0.1: the mask depends on the
pixel's own intensity, so a large bright or dark area is flattened along
with its local contrast at strong settings. A local version is the proposed
follow-up: a mask from an edge-aware, heavily blurred intensity image (for
example a guided filter over the log-intensity of a low-resolution level) as
a spatial-stage input, so the tone shift follows regions rather than pixels.
It needs a spatial key (the process 6 spatial stage now provides one) and a
draft-level equivalent, and it lands as a new process, since it changes what
existing highlights and shadows values render.
