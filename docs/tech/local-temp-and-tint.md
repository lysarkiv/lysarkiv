### Local Temp and Tint (#198, step 3)

> Historical note: this page refers to the former `pwl` tool, removed in #503.

Step 3 of [the design](../design/local-adjustments.md): a mask's **Temp** and
**Tint** (`mask.temperature`, `mask.tint`, −100…100, in the panel's Colour
group before Saturation) shift its white locally, for warming a sunlit face
or cooling a shadow.

- **The model.** A von Kries adaptation in the Bradford cone space, on the
  exposed scene-linear pixel in the final pass's working space (linear
  sRGB primaries, D65), just before local Exposure:
  `rgb' = LMS_TO_RGB · diag(g / Y(g)) · RGB_TO_LMS · rgb`, where
  `RGB_TO_LMS` is the Bradford matrix times IEC 61966-2-1's RGB to XYZ and
  `Y(g) = Σ WHITE_LUMINANCE·g` is white's luminance under the gains, so a
  grey keeps its luminance and only its chromaticity moves.
- **The scale.** `g = 2^(t·TEMPERATURE_LOG2 + n·TINT_LOG2)`, with `t` and
  `n` the summed controls over 100, clamped to ±1. The two vectors are the
  cone log2 gains that render D65's neutral (6504 K on Krystek's Planckian
  locus) as a white 40 mired warmer (Temp +100) or 0.01 Duv below the
  locus, towards magenta (Tint +100), each half the difference between the
  shift and its opposite so ±100 is symmetric. Positive Temp warms,
  positive Tint turns magenta, like the global sliders. By eye, ±100 is a
  strong but not garish shift and 25–50 a natural local warm-up.
- **Combining masks.** The design's `Π gᵢ^wᵢ` is `exp2(Σ wᵢ·log2 gᵢ)`, and
  since the log gains are linear in the controls it is the same as summing
  `wᵢ·Tempᵢ` and `wᵢ·Tintᵢ` in control units, clamped to ±100 like the
  other edits. The luminance normalisation is applied once, per pixel,
  after combining.
- **Constants.** `image_domain::local` holds `RGB_TO_LMS`, `LMS_TO_RGB`,
  `WHITE_LUMINANCE`, `TEMPERATURE_LOG2` and `TINT_LOG2` as `f32`;
  `tiled.wgsl` writes them out by hand. A test re-derives them in `f64`
  from their sources (the matrices, Krystek's polynomial, uv → xy, the
  locus's normal) within 1e-6, and another checks that the shader holds
  the Rust values digit for digit.
- **GPU and CPU.** Temp and Tint ride in slots 21 and 22 of each mask's
  24 floats (`masks[base + 5].yz`), which were zero, so the uniform did
  not grow. `LocalEdits::adapt` is the CPU twin, used by the CPU final
  pass, the reference and exports; `tiled_gpu.rs` compares them within one
  code with Temp and Tint alone, stacked with Exposure, and clamping.
- **Exact no-op.** With both sums 0 the step is skipped on both paths, so
  photos without masks, and masks without Temp or Tint, render byte for
  byte as before (the pinned hashes and step 1's no-op tests are
  unchanged).
- **No schema bump.** `MaskEdits.temperature` and `.tint` are omitted
  while 0 and default to 0 when absent, so schema 17 holds them and a mask
  without them writes what step 1 wrote. A build from before step 3
  ignores them on load and drops them when it saves that photo's edits.
- **Not the source white balance.** It acts after highlight reconstruction,
  so highlights reconstructed for the global neutral stay as they are; the
  user guide says so.
- **Commands and CLI.** `develop.mask.set {temperature?, tint?}` ("Mask
  Temp", "Mask Tint"), `ui.inspect`'s mask edits, and `pwl render`/`pwl
  export --mask …,temperature=…,tint=…` come from the mask registry.
- **Cost.** Frames without masks are unchanged (0.17 ms for the final pass at
  2560×1600 on the M2 Ultra, 300 composes, `wait_idle`). With sixteen
  masks the pass goes from 0.823 ms to 0.869 ms without Temp and 0.886 ms
  with it on every mask. The 46 µs comes from the adaptation block being
  in the shader at all: a body that does nothing under the same condition
  costs the same, and neither a uniform flag nor gating the sum inside
  the loop helps, so it is register pressure rather than the maths. A
  separate pipeline for Temp/Tint would win it back; at under 5% of a
  worst-case frame it was not worth the second permutation. On the CPU
  (export, single thread) a masked pixel with Exposure costs 42 ns, with
  Exposure, Temp and Tint 65 ns; exports with masks are within the
  Studio's run-to-run noise.
- **Tests.** Engine: identity at 0, a grey keeps its luminance, the signs,
  linearity, the sums and clamps, the uniform slots, the constants'
  derivation; GPU against the CPU twin. Settings: written only while set,
  step 1's JSON loads as 0, Amount scales them, clamping. Desktop: the
  panel's Temp and Tint rows (13" fit), `develop.mask.set` labels and
  ranges. `pwl render`: a Temp mask warms the top and leaves the bottom
  byte for byte. The control demo's masks step sets Temp 80 on its mask
  and checks the export's top gains red against blue and the bottom does
  not change.
