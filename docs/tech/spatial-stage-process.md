### Spatial stage (process 6, #55)

Process 6 adds the default detail as the first non-identity spatial
operator. It follows the processing-stage contract:

- **Domains.** Scene-linear working RGB in, scene-linear working RGB out, same
  dimensions. It runs after the linear stage and before exposure, so an
  exposure change never reruns it.
- **Operator.** Two separable passes. Rows, then columns: a joint bilateral
  average of the chroma `d = rgb − Y` (BT.709 `Y`) with a Gaussian spatial
  weight and a range weight on the difference of `log2(Y + 0.01)` (σ 0.35
  stops), and a Gaussian blur of `ℓ = log2(Y + 0.025)`. The output is
  `(Y + d̄) · 2^(1.2 · D')`, where `D = ℓ − blur(ℓ)` is soft-thresholded at
  0.03 stops (noise) and limited to 0.3 stops (halos). The chroma average has
  zero luminance, and sharpening scales the whole pixel, so luminance moves
  only by the sharpening and hue never does. The sharpening radius is
  0.9 developed pixels; the chroma radius is 1.0 at ISO ≤ 100 plus 0.75 per
  ISO stop, at most 4 (ISO from EXIF via `CameraMetadata::iso`; unknown is
  treated as base).
- **Resampling and halo.** Radii are in developed pixels. A level at scale
  `s` (1 at 1:1, 0.5 at 1:2, `1/k` binned) uses `σ · s` with sampled
  Gaussian taps whose discrete variance equals `(σ · s)²`, so coarse levels
  keep the response instead of collapsing to identity (decision record
  #4: on fixture regions the reduced 1:1 and the 1:4 level agree within
  p99 3–4 display codes, 8 on thin dark lines on a bright GFX wall, which
  1:1 sharpening lightens on average). The kernel reaches at most 12 level
  pixels, and a const assert keeps that plus the 4-pixel sampling reach
  within the tile halo (16 pixels; 24 since Defringe's pre-pass, #173), so a
  tile's drawn core equals the same rectangle of the whole level. Binned and
  Fit planes are whole levels; their edges see only the frame, as do the
  frame edges of every level.
- **CPU and GPU.** `image_domain::SpatialKernel` is the CPU reference
  (`apply`, or row by row via `row` and `finish_row`); `spatial.wgsl` mirrors
  it operation for operation through an RGBA32F row-pass intermediate. The
  GPU stage reads the f16 plane; on f16-rounded input the two agree within
  2e-3 relative (`tiled_gpu.rs`), and a 1:1 Develop view frame matches a CPU
  develop + spatial + final pass within one display code
  (`develop_view.rs`). render-core runs the CPU twin per output row at the
  output's scale, developing the kernel's reach around 1:1 regions, and is
  pinned bit-exactly to `SpatialKernel::apply` (`render_core.rs`).
- **Straighten (#61).** The stage runs in source orientation, before any
  geometric resample. The Develop view filters level planes and tiles and
  then rotates them in the compositor; a straightened render filters the
  developed pixels at 1:1 (each strip develops the kernel's reach around
  its rows) and then samples them through `Framing::output_to_stored`. So
  at 1:1 the detail is the same at any angle, and a test pins a
  straightened render to sampling an independently filtered region. A
  downsized straightened render averages 1:1-filtered samples, so it can
  differ from a level render of the same size by the decision-record #4
  residue (thin dark lines).
- **Measured.** On the GFX 50R fixture at 2560x1600 (`develop_bench … 6`
  against `… 5`, interleaved, same loaded M2), the exposure tick keeps its
  median of about 3.1 ms at Fit and 4.7 ms at 1:2 and 100 %, the draft and
  settled times are unchanged within run-to-run noise, and the spatial
  stage runs once per drawn plane or tile (25 runs to settle 1:2, none per
  tick). The pass itself costs about 14 ms on the 2064x1548 Fit plane and
  3 ms per 1:1 tile at the widest (ISO 3200) kernel. GPU residency grows by
  the spatial planes: 49 MiB at Fit (24), 195 MiB at 1:2 (117) and 254 MiB
  at 100 % (211).
- **Budget.** Spatial planes count against the same GPU budget as source
  planes, so the visible-tile budget is divided by the stage count. At very
  large viewports that sit just above a level's threshold, the view may
  settle one level coarser than process 5 would.
