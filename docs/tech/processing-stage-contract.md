## Processing-stage contract

A transformation should clearly define:

- accepted input domain
- produced output domain
- parameter types and valid ranges
- whether it changes image dimensions
- neighboring pixels required
- deterministic behavior
- CPU reference behavior
- GPU behavior, when available
- numerical tolerance
- benchmark scenarios

Examples of explicit domains might include:

- sensor mosaic
- normalized camera RGB
- scene-linear working RGB
- display-referred RGB
- encoded output RGB

These should not all be represented as interchangeable arrays of floating-point values.

The implemented working RGB boundary is downstream of sensor decode, scaling,
demosaic/interpolation, white balance (as shot, or the photo's custom white
balance), and camera calibration. Preserving
that developed range is not equivalent to retaining untouched sensor mosaic
samples; earlier stages can still lose or transform information.
