### Nikon in-file distortion (#274)

> Historical note: this page refers to the former `pwl` tool, removed in #503.

NEF support starts with the Nikon Z 50 (12- and 14-bit lossless). Its
NIKKOR Z DX 16-50mm kit lens relies on software distortion correction
("On (Required)"), so without it every kit-lens photo is visibly barrelled.
Nikon mirrorless bodies record that correction in the raw SubIFD's
`NikonNEFInfo` (0xC7D5): `DistortionInfo` (0x0005) holds a polynomial and
0x0008 the optical centre's offset (where in-body stabilisation left the
sensor). `raw-loader`'s `nef.rs` reads both into
`EmbeddedLensData::distortion_polynomial`, and process 7's
`DistortionCorrection` turns it into the same `image_domain::LensDistortion`
as a Fujifilm profile, so everything downstream (Framing, the Develop view,
`pwl render`, export, thumbnails, the Lens checkbox) is unchanged.

- **Model.** From a point of the corrected image at radius `r` from the
  optical centre to where it was recorded:
  `r · (1 + c₃ρ² + c₂ρ⁴ + c₁ρ⁶) / (1 + q)`, `ρ = r / half-diagonal` of the
  image area, `c₁…c₃` the signed rationals at bytes 20, 28 and 36 (highest
  power first) and `q` the camera's zoom at 64. Tag ids and names follow
  ExifTool's published Nikon table; the byte layout was read from
  exiftool's verbose dumps as a black box; LightCraft's notes described the
  model (facts only, see the technology register).
- **Validation.** Our uncorrected render of nine NEFs from six bodies,
  matched against each camera's own corrected JPEG (normalised
  cross-correlation of log-luminance detail, 1,500 to 8,800 patches per
  file): the Z 50 fixtures, a Z 30 at 40 mm and a Z fc at 50 mm (the Z 50's
  DX sensor, so the FX-style 21.6 mm normalisation radius maps to the DX
  half-diagonal), a Z 6II and a Z 8 with a −25.7 px sensor shift. Outside
  zooms' wide end the corrected median error is 0.4 to 1.1 px at full size;
  every other coefficient order or radius unit is 2 to 25 times worse, and
  `1 / (1 + q)` matches a free-fitted zoom to within 0.0001.
- **Residual on the fixtures.** The Z 50 fixtures are at 20 mm, close to
  the zoom's wide end, where Nikon's native Z zooms keep a smooth edge error
  that the recorded terms do not describe (LightCraft reports the same on
  the Z 24-70 at 24 mm). Measured through `pwl render` against the embedded
  JPEG, signed radial error in full-size pixels (negative: our detail sits
  closer to the centre):

  | Fixture | Uncorrected at 0.5 / 0.7 / 0.9 | Corrected at 0.5 / 0.7 / 0.9 | Median shift |
  |---|---|---|---|
  | 12-bit | −5.8 / −20.7 / −32.5 | +2.4 / +8.5 / +11.2 | 6.1 → 2.3 px |
  | 14-bit | −5.8 / −20.5 / −32.2 | +2.4 / +8.5 / +11.1 | 6.6 → 2.3 px |

  About two thirds of the barrel is removed and the remainder slightly
  over-corrects at the edge. The control demo's NEF step checks this at a
  1024 px long edge with a looser gate than Fujifilm's (`NEF_LENS`).
- **Scale.** The camera's `1 / (1 + q)` (1.0055 on the fixtures), capped at
  the fill scale so no corner can be empty, rather than the fill scale
  itself: it is what the camera's JPEG framing uses.
- **What is applied, conservatively.** Only validated bodies (`NIKON Z 50`
  at its full 5568×3712 image area, so not after an in-camera 1:1 or 16:9
  crop), the known record layout (version `"0100"`, mode 1 or 3, the
  21.6 mm radius, four terms with the last zero, `|q| ≤ 0.2`) and an
  optical centre within 1 px of the frame's, since our warp is centred.
  Other Nikon bodies rawler decodes open without the correction until
  each is validated. Vignetting (0x0006) and 0x0007 (perhaps lateral
  colour) are not read: their models are unknown.
- **High Efficiency NEFs.** `NEFCompression` 13 and 14 (maker note
  0x0051, byte 10: the TicoRAW modes) are refused up front by `decode` and
  `inspect` as `UnsupportedCamera` ("High Efficiency NEF (TicoRAW)
  compression is not supported"), so the Library shows the unsupported
  camera or mode message rather than a decoder error.
- **Binning.** The Z 50's 2×2 draft levels sit slightly outside the
  generic Bayer draft gate (pooled 0.041, display 12.2, chroma 0.063 on the
  12-bit file), from fine detail and noise rather than bias (mean channel
  bias under 2.2e-4); `region.rs` gives the Z 50 its own documented gate.
  At k = 4 both files meet the generic one.
