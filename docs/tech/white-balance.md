### White balance (#59)

`adjustments.white_balance` is `{ mode, temperature_k, tint }`. The mode is
As Shot (default), Auto, a preset (Daylight, Cloudy, Shade, Tungsten,
Fluorescent, Flash) or Custom. As Shot and Auto are per-photo: they store
neutral numbers and are resolved against the file when it is developed, so
copying them to another photo means that photo's own as-shot or auto balance.
Presets store their rounded temperature and tint and develop like Custom.
Temperature is 2000–15000 K and tint ±150; the Temp/Tint sliders show the
resolved values of the current mode (the As Shot values are the sliders'
reset position), and moving either one switches the mode to Custom.

The model (`image_domain::white_balance`, `raw_loader::CameraWhiteBalance`)
uses published colourimetry only, cited in the technology register:

- A temperature and tint name a chromaticity: the Planckian locus point for
  the temperature in CIE 1960 uv (Krystek's rational approximation), moved
  along the locus normal by `tint / 3000` Duv. Positive tint is greener
  (towards +Duv), so +10 is about 0.0033 Duv.
- A chromaticity becomes multipliers the way the DNG specification's
  camera-neutral works: its XYZ goes through the camera's colour matrix to
  the camera-RGB response of that neutral, and the multipliers are the
  reciprocals, normalised so green matches the as-shot green multiplier.
  That keeps the exposure of a neutral grey the same as As Shot. Responses
  are floored at 2 % of green, so an extreme setting cannot divide by zero.
- The reverse, multipliers → temperature and tint, inverts the same chain and
  finds the nearest locus point (a 1-mired scan, then a golden-section
  refinement), so the
  as-shot temperature and tint shown are exactly what reproduces the camera's
  multipliers within rounding.
- Presets are CIE 15:2004 illuminant chromaticities: Daylight D55, Cloudy
  D65, Shade D75, Tungsten A, Fluorescent F2, and Flash 5500 K on the locus.
- Auto is a shades-of-grey estimate (Finlayson and Trezzi, Minkowski p = 6)
  of the illuminant's camera response over up to 256 × 256 whole CFA periods
  of the mosaic, skipping periods with a sample near clipping and near-black
  ones; it is neutralised like a picked patch and cached per open photo.
  Grey-world estimates fail on scenes dominated by one colour (foliage reads
  as a green illuminant and Auto went magenta on a private garden shot), so
  an estimate outside 2500–10000 K or ±20 tint is moved to the nearest of
  those limits: about the ±0.006 Duv band ANSI C78.377 allows white lamps.
- Up to process 18 only the single D65 colour matrix is used. From process
  19 a camera with two calibration illuminants (usually Standard A and D65)
  gets the DNG-style interpolation: the colour matrix is mixed by inverse
  temperature of the white balance, and the camera-to-working matrix is
  rebuilt with a Bradford adaptation for each white balance. Temperature and
  tint then read through the interpolated matrix, so the same multipliers can
  show a slightly different temperature under process 19 than under 18.

White balance is a *source calibration* parameter: custom multipliers replace
the camera's where raw-loader applies them today, before highlight
reconstruction, the camera matrix and lens vignetting, so clipped highlights
reconstruct towards the new neutral. `MosaicSource::white_balance_multipliers`
returns `None` for As Shot, and the develop then takes the unchanged
`develop_region` / `bin` path, so an As Shot photo is byte-identical to
before and no process was added. Otherwise `develop_region_with`,
`bin_with` and `develop_with_white_balance` take the multipliers; a region is
still bit-identical to the same rectangle of the whole frame. The Develop
view's `DevelopKey` and every cache key include the resolved multipliers.

The eyedropper (Pick button or W, Escape cancels, crosshair cursor) samples
the clicked point in the left (or only) pane: a square of developed pixels,
`ceil(2 × screen pixel size)` clamped to 2–32 pixels of radius, is developed
as shot and mapped back to scaled camera RGB; samples near clipping are
skipped (a patch with no usable sample is refused with a status message), and
the mean of the rest becomes the neutral. The result is converted to
temperature and tint, clamped, and committed as one undo step labelled "White
Balance Picker".

Holding Option (Alt) while picking (#381) samples the patch under the
pointer the same way on every pointer move and shows it as a live,
unrecorded preview, the path a Temp drag takes: the resident planes are
corrected while composing and redeveloped once the pointer rests. Temp and
Tint show the previewed values, dimmed. Releasing Option, leaving the photo
or Esc drops the preview, so no undo step is added; a patch that cannot be
picked (clipped, not neutral) keeps the last preview. A click picks the
value shown, as before. Like a preset's preview, any other edit drops it
first, so it is never committed by another control. Option is free here:
in Develop it otherwise only means something while dragging a slider
(the detail and mask previews) or in the Masks tool, and neither is
active while the eyedropper takes the pointer.
