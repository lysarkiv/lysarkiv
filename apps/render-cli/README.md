# render-cli (`pwl render`)

A headless render of one RAW through the app's develop path, for window-free
verification, reproducible bug reports and behavioural render tests (#31).

```sh
cargo run --release --locked -p photo-workflow-render-cli -- render \
    fixtures/raw/fujifilm-x-pro2-iso500-compressed.raf \
    --set exposure=0.5 --size 2048 -o /tmp/x-pro2.png --timings
cargo run --release --locked -p photo-workflow-render-cli -- render \
    fixtures/raw/pentax-k10d-iso100.pef --crop 1200,800,512,512 -o /tmp/k10d-1to1.png
```

| Option | Meaning |
|---|---|
| `--set KEY=VALUE` | Develop-control override through the `develop-settings` registry (`exposure` or `light.exposure`). Out-of-range values are rejected, not clamped. Repeatable |
| `--size N` | Fit the image, or the crop, inside `N` pixels on its long edge. Never upscales |
| `--crop X,Y,W,H` | Render only this rectangle of the full-resolution displayed frame, 1:1 unless `--size` is smaller |
| `--no-orient` | Ignore the EXIF orientation; `--crop` is then in developed-frame coordinates |
| `--timings` | Print camera, orientation, frame and output sizes, and decode/develop/display/encode times to stderr |

Exit status is 0 on success, 2 for usage errors and 1 for decode or render
failures.

## Pipeline

1. `raw-loader` decodes the file and keeps its mosaic in a `MosaicSource`.
2. 256-row strips of the requested rectangle are developed in parallel with
   `MosaicSource::develop_region`, which is bit-identical to the same rectangle
   of `RawDeveloper::develop_as_shot` (the develop the desktop app runs). No
   whole-frame RGB buffer is needed for a fit or crop render.
3. A fit render area-averages the strips in scene-linear light (each output
   pixel is the exact area-weighted mean of the developed pixels it covers). A
   1:1 render passes the developed values through untouched.
4. The EXIF orientation (read by `raw-loader` into `CameraMetadata::orientation`)
   is applied. `viewport_renderer::render_reference`, the CPU reference of the
   app's viewport pass, then applies the settings' exposure, the process's
   base tone curve (process 4, #55; `--process 3` renders without it) and the
   sRGB display conversion. The output is an 8-bit sRGB PNG.

The one intended difference from the app's window is resampling: the app's
viewport samples its source nearest-neighbour, the CLI's fit averages areas,
so fit renders do not alias.

## Tests

`tests/render.rs` runs on the reviewed fixtures and prints `SKIPPED:` for any
fixture that is absent:

- +1 EV is brighter and −1 EV darker than 0 EV, and never the reverse for any
  pixel;
- fit dimensions are exact for all three fixtures, 1:1 crops have the
  requested size, and a crop past the frame is rejected;
- a 1:1 crop is byte-identical to the same pixels of the full-frame render;
- a fit render keeps the full render's brightness;
- the binary renders a PEF and a RAF with `--set exposure=0.5 --size 200`,
  and rejects `exposure=9` with status 2 and no output.

## Limits

- Only the develop controls in the `develop-settings` registry exist, so only
  exposure can be set.
- The develop is the requested process (default the latest): as-shot white
  balance, highlight reconstruction, the embedded lens-vignetting correction
  (process 5) and the base tone curve; no distortion correction, sharpening or
  noise reduction.
- Output is 8-bit sRGB with values clipped at the display conversion; no ICC
  display or export profile is applied.
