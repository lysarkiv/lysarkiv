## Supported cameras and files

Lysarkiv opens the camera RAW files that
[rawler](https://github.com/dnglab/dnglab) decodes: Canon CR2, CR3 and CRW,
Nikon NEF, Fujifilm RAF, Pentax PEF, Sony ARW, Olympus ORF, Panasonic RW2,
DNG and others (the desktop app's `--help` lists every
extension). Each camera has a support tier:

- **Validated**: the camera has a pinned CC0 reference file and develop,
  in that file's format, checked by the test suite or by the RAW corpus
  (`cargo xtask raw-corpus`), and gets the lens corrections its maker
  records in the file where the app reads them (Fujifilm and Nikon; Canon's
  are not read yet). The same camera's DNG, converted or demosaiced, opens.
- **Opens**: any other camera or format whose file decodes to a colour
  filter array mosaic (Bayer or X-Trans), or a demosaiced (LinearRaw) DNG such as Apple
  ProRAW or a film scanner's DNG (#279). It develops fully, without in-file
  lens corrections except Fujifilm's (every RAF's embedded profile is
  applied, as before the tiers), and the Info
  panel says **Camera not validated**. A LinearRaw DNG develops with its
  colour matrix and its `BaselineExposure`, and from process 14 with
  Apple's ProfileGainTableMap and the DNG's embedded profile and tone
  curve (#284), which from process 15 also apply to JPEG XL-compressed
  ProRAW (iPhone 14 Pro and later), now decoded scene-linear rather than
  tone-mapped (#290); a monochrome scan develops in grey. Floating-point (HDR
  merge) DNGs open too, and a LinearRaw DNG over 500 megapixels, such as a
  large film scan, opens at an integer fraction of its size (#285). A
  file with no embedded preview (ProRAW, most scanner DNGs) shows its
  developed look in the grid, rendered when first shown rather than at
  index time, and keeps the last one made while its volume is away
  (#291).
- **Unsupported**: the Library lists the file and the photo says why it
  cannot be developed, such as Sigma X3F (Foveon, #280), Nikon Coolscan
  film scans saved as NEF, Canon sRAW and mRAW, other frames over 500
  megapixels, and High Efficiency NEFs.
  When the file carries a picture (an embedded JPEG, an X3F's preview, or
  a film scan's RGB image) the grid shows it marked **UNSUPPORTED**, and
  the Loupe and Develop show it read-only; it cannot be edited or exported
  (#282).

Canon CRW files have no EXIF that rawler reads; their capture time,
orientation and exposure (ISO, aperture, shutter speed and focal length)
come from the CRW's own (CIFF) records, so portrait frames stand upright,
sort by date and show their settings in Info. From process 16 the noise
reduction follows that ISO too (#288); before, a CRW is denoised as base
ISO.

Camera colour comes from the colour matrices rawler ships for each camera
(Adobe's published coefficients, usually one for Standard A tungsten light
and one for D65 daylight) or from a DNG's own ColorMatrix1 and 2. Up to
process 18 only the D65 matrix is used. From process 19 a camera with two
matrices, such as the Fujifilm GFX 50R and X-T3, mixes them by the white
balance's colour temperature as the DNG specification does, so colours
under warm indoor light keep their hue. A camera with only one matrix
develops as before. When a file has no D65 matrix, the one closest to
daylight is used, the same one on every run.

These cameras are validated:

| Camera | File | Sensor |
|---|---|---|
| Canon EOS-1D Mark III | CR2 | Bayer, APS-H |
| Canon EOS 20D | CR2 | Bayer, APS-C |
| Canon EOS 30D | CR2 | Bayer, APS-C |
| Canon EOS 5D | CR2 | Bayer, full frame |
| Canon EOS 5D Mark II | CR2 | Bayer, full frame |
| Canon EOS 5D Mark III | CR2 | Bayer, full frame |
| Canon EOS 6D | CR2 | Bayer, full frame |
| Fujifilm GFX 50R | RAF | Bayer, medium format |
| Fujifilm GFX 50S | RAF | Bayer, medium format |
| Fujifilm X-Pro1 | RAF | X-Trans |
| Fujifilm X-Pro2 | RAF | X-Trans |
| Fujifilm XF10 | RAF | Bayer, APS-C |
| Nikon Z 50 | NEF (12- and 14-bit lossless) | Bayer, DX |
| Pentax K10D | PEF | Bayer |

For Fujifilm files, the lens's embedded distortion and vignetting profile
and the as-shot dynamic range setting (DR 200 % and 400 %) are applied. For
the Nikon Z 50, the distortion correction the camera records in the NEF is
applied (its kit lens relies on it); other Nikon bodies open without it
until each is validated. JPEG, PNG, TIFF and HEIC are not supported yet; the
Library skips them. Export writes sRGB or Display P3 JPEGs.
