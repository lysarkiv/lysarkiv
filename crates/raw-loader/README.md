# raw-loader

The only durable crate that owns `rawler` types. It decodes every camera RAW
format rawler reads (the registry in `photo_metadata::formats`, re-exported
as `raw_loader::formats`) and develops colour filter array mosaics at as-shot
or a custom white balance into `image_domain::WorkingLinearRgb`. No `rawler`
type is part of its public API.

On local macOS volumes, rawler memory-maps ordinary RAW files. On network
volumes, ordinary reads copy the file into memory instead: if a share drops
or a file is shortened mid-read, the loader can return an I/O error rather
than crash on a page fault. A decode can be cancelled between read chunks,
but not during a blocked read. Oversized linear DNGs still use the separate
reduced path.

## Formats, makers and support tiers (#275)

`formats::RAW_FORMATS` is the one list of RAW extensions: rawler's
`supported_extensions()` plus Sony's `srf` and `sr2`, each with the maker
family and its `SupportTier`. Every other crate (the Library walk, the
Lightroom import, smart collections, the CLI and desktop help) asks it; a
unit test checks it covers rawler's list, and an xtask test
(`xtask/src/format_drift.rs`, part of `cargo test --workspace`) fails on a
new hard-coded list of three or more extensions (silenced with a
`format-list: ok` comment).

`Maker` (`maker.rs`) is chosen from the file itself (the RAF magic, Sigma's
`FOVb`, Canon's CIFF heap, or the TIFF `Make`), never from the extension,
and is the one place maker-specific readers are dispatched from: the
Fujifilm FujiIFD (aspect, lens profile, dynamic range, film simulation), the
Nikon MakerNote (distortion, Picture Control, High Efficiency and film-scan
refusals), Canon's CRW embedded JPEG, capture time, orientation and
exposure (`crw.rs`, from the CIFF heap's `JpgFromRaw`, `TimeStamp`,
`ImageInfo` rotation, `ShotInfo` and `FocalLength`; rawler exposes no CRW
preview or EXIF) and Sigma's X3F refusal. `Other` makes use rawler alone.
In-file lens data reaches a body only when it is Validated, or its maker
`trusts_lens_data_for_all_bodies()`: Fujifilm, whose FujiIFD profiles were
applied to every RAF before the tiers and still are. Nikon's distortion is
applied to the validated Z 50 alone; `nef.rs`'s list of corrected bodies (with
the image area each record was checked at) is kept equal to the Nikon
entries of `VALIDATED_BODIES` by a test.

`support.rs` holds the tiers. **Validated** bodies (`VALIDATED_BODIES`) each
have a pinned CC0 reference develop in one format: either a fixture in
`fixtures/raw` with its develop checksum in `tests/raw_loader.rs` (a test
fails if it is missing from `fixtures/raw/SHA256SUMS`), or, keeping larger
samples out of git, a RAW-corpus entry in `xtask/raw-corpus.json` with a
`develop` pin that `cargo xtask raw-corpus` checks (#281). An xtask test
fails if a body has neither. A body is validated only in its format and never for a LinearRaw
frame (`camera_tier(make, model, format)`), so a Z 50 or 5D Mark II DNG
opens and gets no maker-note lens corrections. No body is validated on a
DNG (a test holds that), which lets the catalog's make, model and format
give a photo's tier without the photometric.
**Opens** is any other file that decodes to a 2×2 Bayer or 6×6 X-Trans
mosaic, or a LinearRaw DNG of one or three integer (#279) or float (#285)
channels;
`CaptureMetadata::support_tier(path)` and `CameraRaw::support_tier()` report
it, and the desktop Info panel shows "Camera not validated".
**Unsupported** files are refused with `UnsupportedCamera` and a reason:
Sigma X3F (Foveon, before rawler's unimplemented decoder can panic), Nikon
Coolscan film scans saved as NEF (RGB in IFD0 and no raw SubIFD), High
Efficiency NEFs, LinearRaw frames from a camera container (Canon sRAW and
mRAW), other non-CFA layouts, and frames over rawler's limits (500 million
samples, or 50,000 a side; rawler panics allocating them, and the panic is
contained) other than the LinearRaw DNGs `large.rs` reads reduced (#285).
`RawDecoder::unsupported_preview` reads the picture of a file `inspect`
refuses (#282), so the Library can show it: a maker's JPEG (a CRW's, or the
largest JPEG section of an X3F, `x3f.rs`), then rawler's full, preview or
thumbnail image, then the largest uncompressed 8-bit RGB strip image in
IFD0 or its SubIFDs (a film scan, `rgb_tiff.rs`, up to 200 M samples), with
panics contained. `samples::film_scan_nef` builds a synthetic film scan for
tests and the control demo, and `samples::LinearRawDng` a LinearRaw DNG of
integer or float samples.

### LinearRaw DNGs (#279)

Apple ProRAW and film scanner DNGs are demosaiced already: `linear.rs`
reads them as `CfaLayout::Linear`, one or three `u16` samples per pixel.
A developed pixel is its own samples, scaled like a mosaic sample (black
subtracted, divided by `white − black`) and calibrated: an RGB frame with
its D65 (else first) colour matrix and as-shot white balance, like a Bayer
mosaic, with the DNG's `AnalogBalance` folded into the matrix
(`AB · CM`, which rawler 0.7 leaves out; `CameraCalibration` is not read).
The develop's row-normalised matrix is unchanged by it, but the white
balance model's temperature and tint are: Apple stores AsShotNeutral
`1 1 1` after an AnalogBalance, which otherwise reads as about 2700 K and
tint −220. A monochrome frame, or an RGB one without a matrix, is working
RGB already (identity), so a monochrome scan stays exactly grey. There is no
demosaic margin and no chromatic aberration correction; regions, the whole
frame and binned levels (a per-channel box mean at k = 2 and 4, phase
`(0, 0)`) read the same samples. Auto white balance samples single pixels.

The DNG's `BaselineExposure` plus `BaselineExposureOffset` (`dng.rs`,
`CameraMetadata::baseline_exposure`, read for LinearRaw DNGs only) applies
in every process through `BaselineExposure::from_ev`: a negative one as a
plain gain, a positive one with the dynamic range baseline's highlight
roll-off. The CC0 iPhone 16 Pro Max fixture pins the develop
(`0xa4ae403e4d378c5f`, process 4) and region/bin agreement.

### Floating-point and very large LinearRaw DNGs (#285)

A LinearRaw frame of 32-bit float samples (an HDR merge; rawler decodes
uncompressed and Deflate-predicted ones) develops like an integer one:
`linear.rs` reads `f32` samples beside `u16` ones. Its white is 1.0 and its
black 0 (the DNG SDK's), whatever rawler derives from the bits; values past
white are highlights, never clipped (binning's clip threshold is infinite)
nor reconstructed (the calibration's highlight mode is `Unclipped`, so
they develop linearly and keep their hue), and a sample that is not finite
reads as black. A float frame of an
integer frame's samples ÷ 65,535 develops as the integer one does.

rawler 0.7 refuses (by panicking) to allocate a frame of more than 500
million samples or 50,000 samples a row or column, and maps the whole
file, so an Epson V700 scan of 13920×14095 RGB (588 million samples,
1.2 GB) could not open. `large.rs` reads such a LinearRaw DNG reduced. A
`.dng`'s header and IFDs are read first; when its raw frame is over the
limits (whatever the file's length: a 21165×7055 8-bit RGB scan is under
500 MB but 63,495 samples a row), rawler reads
everything but the samples from a proxy, a buffer of the file's length
holding every byte except the raw strips (left zero, untouched pages), with
the raw IFD's size patched to 1×1 and its crop tags hidden. The frame is
then read from the file in 4 MiB runs of rows, each output sample the mean
of a k×k block (fewer at the right and bottom edges; rounded for
integers), and the active area and default crop are scaled to it. k is the
smallest from 2 that fits rawler's limits and 400 MB of decoded samples
(`u16`, or `f32` for float). Catalog dimensions (inspect) and develop
dimensions are both the reduced ones, and `CameraMetadata::decode_reduction`
holds k. Only uncompressed, chunky strips of 8- or 16-bit integer or 32-bit
float samples, one or three a pixel, with one black level per channel and
no linearization table are read this way (what film scanners write); any
other frame over the limits stays unsupported, with the reason. On the
V700 scan, k = 2 (6960×7048): inspect takes 0.28 s and 40 MB, a full-size
render 3.7 s and 0.94 GB peak, a 2048 px one 1.4 s and 0.54 GB, against
1.2 GB and a panic before.

### Apple's local tone mapping and the embedded profile (process 14, #284)

From process 14 a LinearRaw DNG also renders through what Apple records
for it (`ProcessVersion::applies_dng_rendering`):

- **ProfileGainTableMap** (`gain_map.rs`; the DNG 1.6 tag in the raw
  IFD, or DNG 1.7's `ProfileGainTableMap2` in IFD0, preferred). A grid of
  gain tables over the active area, looked up per pixel by a weight of its
  linear ProPhoto RGB (`MapInputWeights`) scaled by `2^BaselineExposure`,
  and interpolated over the table and the grid at the pixel's centre. It
  scales all three channels after the lens vignetting gain and before the
  baseline, in the whole-frame develop, regions (exactly the same bytes)
  and binned levels (the gain at the block's centre). Under a map the
  baseline is a plain gain, as the DNG SDK applies it, not the roll-off.
- **The embedded camera profile** (`dng::embedded_profile`, parsed by
  `camera_profiles::parse_dng` and interned once per content): its colour
  matrices, forward matrices, HueSatMap and LookTable, and its
  `ProfileToneCurve` in place of the base curve, bound like a DCP
  (`CameraMetadata::embedded_profile_stage`) when the photo has no profile of
  its own. A profile the user chooses replaces it, and an explicit *None*
  (`EditParameters::embedded_profile` false, #293) leaves it off. Only for three-channel
  frames that embed a tone curve; `BaselineExposureOffset` is taken from
  the file's own baseline (above) rather than the profile, and a profile
  with forward matrices is skipped when the file has a non-unity
  `AnalogBalance`.

Process 13 and earlier render these files exactly as before (the V13
develop is pinned, `0xc308dd8f8be0265a`; V14 `0x391a98146cb21c62`). On the
CC0 iPhone 12 Pro corpus file and local iPhone 13 Pro ProRAWs the
render's luminance correlates 0.98–0.998 with Apple's embedded preview,
mean within ±0.1 EV (one file −0.44 EV, as Core Image itself renders it),
against 0.915–0.988 and up to +0.66 EV under process 13.

Under process 14 a JPEG XL frame (below) is left as process 13 renders
it: neither stage binds to its tone-mapped samples.

### Scene-linear JPEG XL ProRAW (process 15, #290)

ProRAW from the iPhone 14 Pro on may compress its LinearRaw frame as JPEG
XL tiles (compression 52546). rawler 0.7.2 decodes them through jxl-oxide
0.12 into the header's encoding (linear, Rec. 2100 primaries, D65), and for an XYB frame
with an intensity target over 255 nits (Apple writes 1000) jxl-color tone
maps it first: a Rec. 2408 map from the target down to 255 nits and a
gamut map. That is a display rendering, not the scene: mid-tones come
out about 2 EV too bright (×3.9 on the synthetic fixture) and highlights
compressed.

From process 15 (`DevelopOptions::jpeg_xl`, `JpegXlDecoding::Linear`)
`jxl.rs` decodes the tiles again, scene-linear: jxl-oxide hands back the
XYB samples, and each is inverted exactly as jxl-color does (the
opsin bias and cube, then the inverse opsin matrix) scaled by
`255 / intensity_target`, then taken from the XYB space's sRGB primaries to
the header's with one 3×3 matrix (f64, cast once). No tone map, no gamut
map. The re-decode uses every core, keeps the cancel token between tiles,
and contains a panic; a cancelled or failed one leaves the frame to be
decoded whole next time. The compressed tiles (about 8 MB for 48 MP)
stay with the frame, shared by clones, so a reused frame can switch back
(`CameraRaw::decode_jpeg_xl_as`), which runs jxl-color's transform on
the same samples and gives rawler's bytes exactly.

When the process is known (`RawDecoder::decode_as`: render-core's renders,
the Develop view and the preview worker), a process 15 open decodes the
tiles once (#296). `rawler` reads a proxy of the file whose raw IFD says
`Compression` 1 with every tile pointing at one block of zeros appended to
it (`JpegXlFrame::proxy`), so it reads geometry, levels, colour and EXIF as
from the file and allocates the frame without decoding a codestream; `jxl.rs`
then fills it scene-linear, streaming each tile in bands of 64 rows. The
fingerprint (catalog identity and grain seed) still reads rawler's
tone-mapped samples: its 4,096 are tone-mapped beside the linear decode,
each through jxl-color's transform on its 8-aligned block of 8 pixels,
which every SIMD step of the transform takes as it does within the whole
tile (tested at every index of awkward lengths, and field for field and
sample for sample against rawler's decode on the fixtures and the 15 Pro).
A tone-mapped open (process 14 and earlier, and `decode`) is left to
rawler, which is faster at it. `inspect` reads the proxy too, so a library
scan no longer decodes the tiles. Only tiled frames with `LONG` tables are
proxied; strips keep rawler's decode. An XYB frame with a linearization
table or interleave factors, which rawler applies after decoding, is not
taken as a JPEG XL frame at all, so its samples stay rawler's tone-mapped
ones and its DNG rendering never applies. A lossless frame with them stays
one: it is never decoded again nor proxied, and process 15 gives it its
gain map and embedded profile as before. A codestream must fill its tile
exactly (only the last strip may stop at the frame's last row), as
rawler's decode asserts, or the decode fails; no codestream writes over
another's rows.

- Samples are quantised to the frame's u16 white level, rounded and
  clamped: a negative (an out-of-gamut lossy sample) is 0 and nothing
  above the white level wraps. The CC0 iPhone 15 Pro has neither (minimum
  83 codes, maximum 0.9993 of white). The u16 step is 0.29 codes rms,
  against 2–7 codes of local noise in its darkest green blocks, so a
  float frame (585 MB instead of 292 MB) would buy nothing.
- The gain map and embedded profile bind only once the frame is linear:
  `CameraMetadata::gain_table_map` and `embedded_profile` follow the
  decode, so a tone-mapped frame never carries them and process 15 lifts
  process 14's JPEG XL exclusion.
- `MosaicSource::develops_as` compares the decoding, so a frame decoded
  for one process never serves another's develop; render-core re-opens.
- Lossless (non-XYB) JPEG XL frames decode the same under every process:
  jxl-oxide's transform to their own header is a no-op, so with a linear
  header `rawler`'s samples are already scene-linear. They keep no tile
  bytes and are never decoded again, but from 15 they take the map and
  profile too (tested on a lossless synthetic fixture). A frame whose
  header is not linear RGB with a D65 white, lossy or lossless, keeps
  rawler's decode, without either, under every process.
- Cost, on the CC0 iPhone 15 Pro (Apple M2, 8 cores): a scene-linear open
  decodes in about 0.48 s at about 585 MB peak, as rawler's tone-mapped
  one does (0.47 s, 585 MB); before #296 it was rawler's decode plus
  0.49 s and up to +145 MB. A render at 256–2048 px (the grid's, the
  offline pass's and an export's path) takes 0.78–0.88 s and 732–772 MB
  peak RSS under process 15 (process 14: 0.62–0.78 s, 728–767 MB; process
  15 before #296: 1.33–1.43 s, 876–890 MB); the Develop view's first
  draft 0.63 s and 880–899 MB (before #296: 1.17–1.19 s, 979–984 MB).
  `inspect` takes 0.04–0.06 s rather than 0.48 s.
- Against Core Image's `CIRAWFilter` (local tone mapping on) at 1024 px,
  the process 15 render correlates 0.9995 in cube-root luminance at
  +0.00 EV; against Apple's embedded preview 0.9987 at −0.12 EV (Core
  Image itself: 0.9991, −0.12 EV). Process 14: 0.966 at −0.18 EV
  against the preview. The develop is pinned in the corpus at processes
  14 and 15.

## Develop paths

| API | Output | Peak working memory | Status |
|---|---|---|---|
| `RawDeveloper::develop_as_shot(&CameraRaw)` | Whole developed frame | Mosaic plus several whole-frame RGB-`f32` buffers (GFX 50R: 2.2 GB process peak) | Reference path; current desktop callers |
| `MosaicSource::develop_region(PixelRect)` | Any rectangle of the developed frame | Mosaic plus the margin-expanded region in RGB `f32` | Durable regional contract (promoted from #36) |
| `MosaicSource::bin(k)` / `bin_region(grid, blocks)` | One scene-linear pixel per k×k CFA block, plus a per-channel `ClipMask` | Mosaic plus the output level | Durable coarse levels (promoted from #33) |

`MosaicSource::new(CameraRaw)` takes ownership of the decoded frame. It keeps
the `u16` mosaic, the CFA layout and the as-shot calibration, and allocates
nothing proportional to the frame. `into_camera()` gives the frame back for a
whole-frame develop.

## Inspecting without decoding

`RawDecoder::inspect(path, InspectOptions { embedded_preview })` reads capture
metadata (`CaptureMetadata`: make, model, lens, EXIF capture time and offset,
ISO, aperture, exposure time, focal length, `ExifOrientation`, and stored
dimensions from a sample-free parse) and, optionally, the largest embedded
preview the container exposes, without reading the sensor data. The preview
is returned as stored-orientation RGB8 (`EmbeddedPreview`); callers apply the
orientation. It is what `library-index` uses for grid thumbnails: about
25–50 ms per X-Pro2/XF10 RAF, 65–95 ms per GFX 50R RAF (4000×3000 preview)
and 24 ms per K10D PEF on Apple silicon. Panics inside the third-party parser
are contained and reported as `Malformed`, so one bad file cannot stop a
library scan. The file is opened read-only.

A decode reads the same `CaptureMetadata` (without a preview) from the file
it already has open, as `CameraRaw::capture`, so an export need not open the
file again. It also keeps the file's size and modification time;
`CameraRaw::file_unchanged` tells whether the file still matches them.

`CaptureMetadata::details` (#191) carries everything else the file records
as `photo_metadata::PhotoDetails`, read by the project's own bounded parsers
in `details/` rather than the third-party one: a generic TIFF/Exif IFD
reader (IFD0, Exif and GPS IFDs; NEF, PEF and the RAF's embedded JPEG), the
Fujifilm MakerNote recipe, the Nikon MakerNote's Picture Control (#274), JPEG APP1 Exif/XMP and APP13 IPTC-IIM segments,
and a minimal namespace-aware XMP/RDF reader. `read_jpeg_metadata(&[u8])`
reads a JPEG's, and `read_xmp_sidecar(path)` an existing `<name>.xmp`
sidecar's descriptive fields (read-only; `None` when there is none). Every
offset, count and length is checked against the data and capped (1024 IFD
entries, 4 MiB per value, 64 JPEG segments, 2 MiB of XMP at depth 64,
4096-byte texts, 1024-item lists); malformed or oversized data reads as
absent. Tag IDs come from the TIFF 6.0, Exif 2.32, IPTC-IIM 4.2 and XMP
specifications, and the Fujifilm ones from ExifTool's published tag table
checked against black-box exiftool dumps; see the technology register.
`cargo run --release -p raw-loader --example metadata_dump -- FILE...`
prints what is read as JSON lines, for cross-checking.

The same reader backs the sidecar writer (#191, A1; nothing in the app
calls it yet). `merge_xmp_packet` edits a packet in place: it removes the
descriptive properties it owns (`SidecarField`) from every top-level
`rdf:Description`, writes them again into the first one, keeps every other
byte, refuses a packet the reader cannot read, and checks the result
through the reader before returning it. `write_xmp_sidecar(photo, ...)`
picks the sidecar file, checks that it has not changed since the catalog
read it, refuses a read-only one, can keep a one-time `.lysarkiv-backup`, and
replaces it atomically (temporary file in the same folder, fsync, rename).
A JPEG or DNG paired with another photo of the same name writes only its
own `<name>.<ext>.xmp`; the reader keeps its old order for now. See
`docs/tech/xmp-sidecar-writing.md`.

## Frame geometry and in-camera aspect

The developed frame is the camera's recorded image area. For Bayer files it is
the default crop when that fits the active area (GFX 50R: 8256×6192 at 12,8),
otherwise the active area. For X-Trans RAFs it is the crop from the RAF tags
(`RawImageCropTopLeft`/`RawImageCroppedSize`) when that lies inside the decoded
mosaic: on the X-Pro2 that is 6000×4000 at 16,21, which matches the camera
JPEG. rawler's 5920×4038 active area at the origin would include five
unexposed rows at the top and one at the bottom, and drop 80 exposed columns.

Fujifilm cameras can record in a narrower aspect (1:1, 16:9, 65:24 and so on)
while storing the full sensor frame. `CameraMetadata::in_camera_aspect` carries
that ratio (`AspectRatio`, from RAF tag `RawImageAspectRatio`; `None` for other
formats or when the tag is missing). A NEF's developed frame is already the
maker note's `CropArea` (the Z 50: 5568×3712 at 16,8), so a photo taken at
1:1 or 16:9 has that shape; its `in_camera_aspect` is the frame's ratio when
it is within 1 % of 3:2, 1:1, 16:9, 5:4 or 4:3 (or their inverses), and the
aspect crop is the whole frame. `CameraRaw::in_camera_aspect_crop()` and
`MosaicSource::in_camera_aspect_crop()` turn it into the largest centred
`PixelRect` of the developed frame, in stored orientation. That matches the
camera JPEG's framing (a GFX 50R 1:1 frame gives 6192×6192 at 1032,0). The
crop is metadata only: nothing in this crate applies it, so the app can offer
it as a default nondestructive crop.

## Highlights

Sensors clip each colour at the white level. White balance then scales the
clipped values unequally, so without handling a clipped highlight comes out
magenta or pink. `HighlightMode` chooses what the calibration does, per
`image_domain::ProcessVersion` (`HighlightMode::for_process`):

- `Unclipped` (process 1): scaled camera RGB is white balanced and matrixed as
  it is.
- `Reconstruct` (processes 2 and 3, the default): a channel whose scaled value reaches
  `HIGHLIGHT_ROLLOFF_START` (0.9 of the black-to-white range) is blended
  towards the pixel's brightest white-balanced channel. The blend is a
  smoothstep that reaches full weight at `CLIP_FRACTION` (0.99), where binning
  also flags the channel as clipped. A fully clipped pixel becomes neutral at
  the brightest channel, which keeps highlight headroom above 1.0 for later
  exposure and tone decisions. Pixels with every channel below the roll-off
  are bit-identical to `Unclipped`.

The rule is per pixel and runs inside the shared calibration, so the
whole-frame develop, `develop_region` and `bin` all apply it the same way:
regions stay bit-identical to the whole frame, and binned levels apply it to
their block means.

## Process selection

`DevelopOptions` holds everything a process version changes in the raw
develop: the highlight mode, the X-Trans demosaic, the lens vignetting
correction and the as-shot dynamic range baseline (process 8). Process 6 changes nothing here: its sharpening and chroma noise
reduction run after the develop (`image_domain::SpatialLook`), and the decoder
reports the capture ISO they scale with in `CameraMetadata::iso`. A CRW has
no EXIF ISO; its CIFF ISO is kept in `CameraMetadata::maker_note_iso`, and
`DevelopOptions::maker_note_iso` (`MakerNoteIso::Fallback` from process 16,
#288) lets a `MosaicSource` copy it into `iso`, so a CRW is denoised by its
ISO only from process 16 and as base ISO before. It changes no develop, and
`MosaicSource::develops_as` ignores it for a file with an EXIF ISO.
`DevelopOptions::for_process`, `MosaicSource::for_process` and
`RawDeveloper::develop_for_process` select a stored process;
`MosaicSource::with_options` and `RawDeveloper::develop_as_shot_with_options`
take explicit options. `MosaicSource::new` and `RawDeveloper::develop_as_shot`
use the latest process. `MosaicSource::with_highlights` and
`RawDeveloper::develop_as_shot_with` still choose the highlight mode, with the
latest X-Trans demosaic.

## X-Trans demosaic

`XTransDemosaic::for_process` picks the X-Trans interpolation; Bayer files
always use rawler's PPG.

- `NearestShell` (processes 1 and 2): each missing colour is the mean of its
  nearest same-colour samples. It is fast but leaves chroma noise on fine
  texture and maze-like false colour on edges.
- `ResidualInterpolation` (process 3, the default), project-owned (#60):
  1. green at red and blue sites from four directional (horizontal,
     vertical, both diagonals) linear estimates between the nearest greens,
     weighted by the inverse square of the local green gradient along that
     direction;
  2. red and blue by residual interpolation: a 5×5 guided filter fitted on
     the measured samples with green as the guide, plus the nearest-shell
     interpolation of its residual, so measured samples are kept exactly;
  3. green refined at red and blue sites from the directionally interpolated
     colour differences, then step 2 again on the refined green.

  It was designed from published papers only (residual interpolation, guided
  filtering, edge-directed and successive-approximation demosaicing; see the
  technology register), with no dcraw, LibRaw, darktable or RawTherapee
  demosaic source. On 12 private X-Pro2 report crops it has 0.75× LibRaw
  `-q 3`'s chroma high-frequency energy (median; maximum 1.07) and 0.81× its
  false colour at strong edges (maximum 0.96), against 1.49× and 1.32× for
  nearest-shell, with no maze artefacts. On a synthetic zone plate its
  false colour is 0.47× nearest-shell's.

  It runs in tiles of 256×512 output pixels, each reading 24 samples of
  context, on up to 8 threads. Every output depends only on samples within 19
  (a unit test perturbs a sample just outside that radius),
  and buffer edges are treated as the interpolation rectangle's edges, so the
  result does not depend on how the frame is partitioned.

## Lens vignetting

Fujifilm RAFs carry the camera's lens-correction profiles in the Fujifilm IFD
of the RAF's CFA section (tag 0xF000's sub-IFD): `VignettingParams` (0xF010)
and `GeometricDistortionParams` (0xF00B), each `2n + 1` signed rationals: a
radius scale, `n` radii and `n` values. Scale × `n` is the half-diagonal of
the developed frame in pixels (GFX 50R 5160, X-Pro2 and XF10 3605); the
vignetting values are relative illumination in percent (100 = no falloff). A
bounded project parser reads them into `CameraMetadata::embedded_lens`
(`EmbeddedLensData`, `RadialProfile`): at most 1024 IFD entries and 64
samples, every offset checked, malformed data reads as absent.

`VignettingCorrection::for_process` turns the profile on from process 5
(`Embedded`). The gain `100 / v(r)` is interpolated linearly in r² between the
knots (from 100 % at the centre), held at the last knot beyond it, and applied
in scene-linear after the calibration (white balance, highlights, camera
matrix) at each pixel centre's developed-frame position. Profiles that are
flat (manual lenses record all 100), have values outside 20–200 % or a
reference radius more than 25 % off the frame's half-diagonal are ignored, as
are non-Fujifilm files, so those develop exactly as in process 4.
`MosaicSource::corrects_vignetting()` reports whether a gain is applied.

## Lens distortion

The distortion values are the radial displacement in percent: the corrected
point at normalised radius `r` was recorded at `r · (1 + v(r)/100)` (positive
corrects pincushion, negative barrel), derived clean-room by aligning our
render with the camera's corrected JPEG (#92).
`DistortionCorrection::for_process` is `Embedded` from process 7: it
interpolates `v` linearly in r² from 0 at the centre, rescales the radius to
the developed frame's half-diagonal, fits `k₁r² + k₂r⁴ + k₃r⁶` and returns an
`image_domain::LensDistortion` (with the fill scale that makes the corrected
frame just fill the canvas). Flat profiles, values beyond ±15 % or a
mismatched reference radius give none. `MosaicSource::lens_distortion()`
reports it for the source's process. It never changes developed pixels:
`develop_pyramid::Framing` applies it as part of the geometry warp, so the
develop, regions and binned levels are process 6's. See "Lens profile
corrections (#92)" in `docs/technical-direction.md`.
`cargo run -p raw-loader --example lens_probe -- FILE` prints a file's
embedded profiles and the fitted model.

### Nikon's in-file distortion (#274)

Nikon mirrorless bodies record a distortion polynomial in the raw SubIFD's
`NikonNEFInfo` (0xC7D5), entry `DistortionInfo` (0x0005), and the optical
centre's offset in entry 0x0008. `nef.rs` reads them with the bounded TIFF
reader into `EmbeddedLensData::distortion_polynomial`
(`DistortionPolynomial`): from a corrected point at `ρ = r / half-diagonal`
to where it was recorded, `r · (1 + c₃ρ² + c₂ρ⁴ + c₁ρ⁶) / (1 + q)`, with the
coefficients at bytes 20, 28 and 36 (highest power first) and `q` the
camera's zoom at 64. `DistortionCorrection::for_process` turns it into the
same `image_domain::LensDistortion` as a Fujifilm profile from process 7,
with `1 / (1 + q)` as the scale (capped at the fill scale, so no corner is
ever empty). It is applied only to validated bodies (the Z 50) at their full
image area, in the known record layout (version `"0100"`, mode 1 or 3, a
21.6 mm radius, four terms with the last zero) and with the optical centre
within 1 px of the frame's. Vignetting (0x0006) and 0x0007 are not read.

On the Z 50 fixtures (kit lens at 20 mm), measured against the camera's
JPEG at 0.5, 0.7 and 0.9 of the half-diagonal: uncorrected, detail sits
5.8, 20.6 and 32.5 px (full size) closer to the centre; corrected, 2.4, 8.5
and 11.2 px farther, and the median shift over the frame drops from 6.1–6.6
to 2.3 px. The rest is the native Z zooms' wide-end residual, which no
field we read describes. See "Nikon in-file distortion (#274)" in
`docs/technical-direction.md`.

High Efficiency NEFs (`NEFCompression` 13 and 14 in maker note 0x0051, the
TicoRAW modes) are refused by `decode` and `inspect` with
`UnsupportedCamera` before rawler sees them.

## Lateral chromatic aberration

`ChromaticAberrationParams` (0xF00F) is `3n + 1` signed rationals: the radius
scale, `n` radii, then `n` red and `n` blue values, read into
`EmbeddedLensData::chromatic` (`ChromaticProfile`). A value is that channel's
radial magnification relative to green, as a fraction, derived clean-room by
measuring each channel's edge position at the corners (#167).
`ChromaticCorrection::for_process` is `Embedded` from process 12, and
`DevelopOptions::chromatic` turns it off (the photo's Profile corrections).
`MosaicSource::with_options` then corrects the mosaic in place before any
demosaic: each red or blue sample moves by its channel's local level change
between its position and the profile's scaled one (a σ 1 px Gaussian of the
channel's own samples), green is untouched, and an X-Trans mosaic takes
`X_TRANS_GAIN` (0.65) of the profile, as measured against the X-Pro2's own
JPEGs. The corrected mosaic replaces the decoded one, so regions, tiles and
binned levels stay exact. Profiles that are zero (manual lenses), above 1 % or
with a mismatched reference radius are ignored.
`MosaicSource::corrects_chromatic_aberration()` and
`has_chromatic_profile()` report it, and `develops_as` says whether a source
can serve other options. See "Lateral chromatic aberration, process 12 (#167)"
in `docs/technical-direction.md`. `cargo run --release -p raw-loader --example
ca_probe -- FILE OUT.bin [corrected|time]` writes the per-channel planes the
measurement used, or times the correction.

## As-shot dynamic range

`CaptureMetadata::dynamic_range` and `CameraMetadata::dynamic_range` hold a
Fujifilm RAF's dynamic range setting (`AsShotDynamicRange`: Auto or Manual,
the percentage set by hand and the one DR Auto chose), read by a bounded
parser of the embedded JPEG's maker notes (tags 0x1402, 0x1403, 0x140B; see
the technology register for provenance). At DR 200 % and 400 % the camera
exposed the RAW one or two stops darker. `DynamicRangeCompensation::for_process`
is `AsShot` from process 8: the develop multiplies every pixel by `2^stops`
right after the vignetting gain, then rolls the highlights off
(`BaselineExposure`: identity below a scene-linear knee of 0.35, then
`k + a·ln(1 + (m − k)/a)` on the largest channel, channels scaled together,
`2^stops` landing at 0.9). It reads only the pixel, so regions and binned
levels stay bit-exact with the whole frame. DR 100 % and files without the
tags develop exactly as in process 7. `MosaicSource::baseline_exposure()`
reports it for the source's process; white balance sampling ignores it. See
"As-shot dynamic range (#174)" in `docs/technical-direction.md`.
`cargo run -p raw-loader --example dynamic_range_probe -- FILE...` prints
each file's setting and baseline. `set_development_dynamic_range` rewrites the
setting in a copy's bytes, for tests and the control demo only.

## Regional develop contract

- Coordinates are developed-frame pixels, half-open, with
  `MosaicSource::developed_dimensions()` equal to the whole-frame develop's
  dimensions. Empty or out-of-frame rectangles return
  `DevelopError::InvalidRegion`.
- The result is **bit-identical** to the same crop of `develop_as_shot`. The
  region reads its rectangle plus `demosaic_margin()` mosaic samples on each
  side, clipped to the interpolation (active) rectangle exactly as the
  whole-frame develop clips its demosaic:
  - Bayer: `BAYER_DEMOSAIC_MARGIN` = 8. rawler 0.7.2's PPG demosaic reaches
    4 samples; it runs per region with the CFA phase shifted to the region.
  - X-Trans, process 3: `XTRANS_RESIDUAL_DEMOSAIC_MARGIN` = 24. The residual
    demosaic reaches 19 samples; regions run the same tiled function as the
    whole frame.
  - X-Trans, processes 1 and 2: `XTRANS_DEMOSAIC_MARGIN` = 6. The
    nearest-shell interpolation reaches 3 samples; it runs per region with
    the shared neighbourhood table.
- The vignetting gain (process 5) is position-only, so it needs no margin
  and keeps regions bit-identical.
- Overlapping regions agree on their overlap, so tiles need no seam handling.
- Spatial operators that run before a tile cache must add their own halo on
  top of the demosaic margin.

## Binned levels contract

- Supported factors are `CfaLayout::bin_factors()`: Bayer 2 and 4, X-Trans 3
  and 6. Others return `DevelopError::UnsupportedBinFactor`.
- `bin_grid(k)` fixes the block phase: blocks hold every colour in identical
  counts over a common CFA period, with the smallest worst colour-centroid
  offset. Grid origins are below `k`; partial edge blocks are dropped.
- Bayer uses a bilinear-registered kernel (each output is the mean, over the
  block, of a bilinear CFA interpolation), which removes plain block
  averaging's half-sample red/blue misregistration. X-Trans 3/6 grids are
  centroid-symmetric, so a plain per-colour mean is used. Taps outside the
  interpolation rectangle are dropped and the weights renormalised.
- The calibration is the whole-frame develop's, including its highlight mode,
  which acts on the block means. Values are not clamped; `ClipMask` flags each
  channel with any contributing sample at or above
  `black + CLIP_FRACTION · (white − black)` (`CLIP_FRACTION` = 0.99), the
  level where highlight reconstruction reaches full weight.
- The vignetting gain (process 5) multiplies each block by the gain at the
  block's centre in developed-frame coordinates, after the calibration.
- Output is deterministic: independent of the thread count, and
  `bin_region` tiles reproduce `bin` bit for bit.

## Tests and gates

`tests/region.rs` runs on all three reviewed fixtures under the latest
process, and on the X-Pro2 under process 2 as well:

- the whole frame developed as 1031×769 regions, at every CFA phase and
  touching every edge, has **0 differing values** against
  `develop_as_shot`; so do 1×1 corner and odd-offset regions;
- 3×3 grids of 257-pixel tiles with 16-pixel halos agree bit for bit on every
  overlap, in the interior and at the bottom-right corner;
- binned levels repeat bit for bit, four uneven `bin_region` parts reproduce
  `bin`, and the levels pass the #33 draft gates against the whole-frame
  develop box-reduced on the same grid:

| Fixture | k | Pooled p99 | Display p99 (8-bit codes) | Chroma p99 | Gate |
|---|---|---|---|---|---|
| Pentax K10D | 2 | 0.0119 | 5.4 | 0.0166 | Bayer ≤ 0.025 / 10 / 0.04 |
| Pentax K10D | 4 | 0.0078 | 3.2 | 0.0111 | Bayer |
| Fujifilm GFX 50R | 2 | 0.0187 | 7.9 | 0.0302 | Bayer |
| Fujifilm GFX 50R | 4 | 0.0113 | 4.6 | 0.0186 | Bayer |
| Fujifilm X-Pro2 | 3 | 0.0085 | 4.3 | 0.0113 | X-Trans ≤ 0.015 / 6 / 0.02 |
| Fujifilm X-Pro2 | 6 | 0.0029 | 1.5 | 0.0037 | X-Trans |

`tests/region_memory.rs` installs a largest-allocation tracking global
allocator (a forwarding `unsafe impl GlobalAlloc`, test-only) and asserts:

| Fixture | Mosaic | Whole-frame RGB-`f32` | Largest after decode | `MosaicSource::new` | 544² region | Largest bin |
|---|---|---|---|---|---|---|
| Pentax K10D | 20.7 MB | 120.4 MB | 20.7 MB (= mosaic) | 8 B | 3.76 MB | 30.1 MB (k=2 output) |
| Fujifilm X-Pro2 | 48.8 MB | 286.9 MB | 48.8 MB (= mosaic) | 2.6 KB | 3.55 MB | 31.8 MB (k=3 output) |
| Fujifilm GFX 50R | 114.5 MB | 613.5 MB | 114.5 MB (= mosaic) | 8 B | 3.76 MB | 153.4 MB (k=2 output) |

A region's largest buffer is exactly `(w + 2m)(h + 2m) · 12` bytes; a level's is
its output. Neither path allocates a whole-frame RGB buffer.

**Gate for any `rawler` bump:** `tests/region.rs` must stay at 0 differing
values. A change in PPG's reach or border handling shows up there first; widen
`BAYER_DEMOSAIC_MARGIN` or replace the per-region PPG with a project-owned
demosaic if it fails.

## Benchmark

```sh
cargo run --release -p raw-loader --example region_bench -- \
    fixtures/raw/fujifilm-gfx-50r-iso100-compressed.raf --whole-frame [--process N]
```

It prints decode time, cold-region medians and p95 for 512- and 1024-pixel
cores with 16-pixel halos, every binned level's time and checksum, and the
whole-frame develop for comparison.

Measured on an Apple M2 (8 cores) with other work running (load average
11–15), so they are observations, not budgets:

| Fixture | Decode | Whole-frame develop | 544² region (median / p95) | 1056² region | Binned levels (median of 5) |
|---|---|---|---|---|---|
| GFX 50R | 373 ms | 995 ms | 3.8 / 5.5 ms | 13.2 / 19.4 ms | k=2 169 ms, k=4 94 ms |
| X-Pro2 | 174 ms | 669 ms | 7.9 / 8.2 ms | 30.4 / 31.3 ms | k=3 27–29 ms, k=6 22 ms |
| K10D | 134 ms | 157 ms | 3.9 / 4.6 ms | 12.4 / 28.6 ms | k=2 36 ms, k=4 21 ms |

These X-Trans rows are process 2 (nearest-shell). Process 3 (the residual
demosaic) against process 2 on the same host at load average 11, alternating
processes, two runs each:

| X-Pro2 | Whole-frame develop | 544² region (median / p95) | 1056² region (median / p95) | Bench CPU (user + sys) | Peak RSS |
|---|---|---|---|---|---|
| Process 2 (nearest-shell, 1 thread) | 0.50 s | 5.8 / 6.0 ms | 22.0 / 22.1 ms | 3.0 s | 564 MB |
| Process 3 (residual, ≤ 8 threads) | 1.31–1.33 s | 19.9–20.2 / 20.5 ms | 56–57 / 59–60 ms | 15.1–15.4 s | 655–666 MB |

So a 1:1 tile costs about 3.4× (544²) and 2.6× (1056²) as long, and about
5× the CPU; a 544² region runs on 3 threads (one per 256-row band). For the
whole private X-Pro2 RAF, the former `pwl render` took 2.0–2.2 s against 2.5 s
(15.5 s CPU) for LibRaw 0.22.2 `dcraw_emu -q 3`. About 17 % of the CPU time is
system time from fresh per-tile buffers, so reusing per-thread scratch
buffers is the first lever if 1:1 tiles become latency-critical.

Regions match the #36 spike (3.1 ms Bayer, 7.9 ms X-Trans per 544² tile).
Bayer binning matches the #33 spike (GFX k=4 94 ms); X-Trans binning is about
2× the spike's 10–12 ms on this busy host. Per-class specialisation of the
tap loop is the obvious lever if coarse levels ever become latency-critical.

## Known limits

- `RawDecoder::decode` still decodes the whole compressed mosaic and cannot be
  cancelled; the mosaic is the memory floor of both paths.
- White balance is the only edit applied inside the develop
  (`CameraWhiteBalance`, `develop_region_with`, `bin_with`; see "White
  balance (#59)" in `docs/technical-direction.md`). Only the D65 colour matrix
  is used for temperature and tint; other edits apply downstream.
- RAW frames are developed without rotation. `CameraMetadata::orientation`
  carries the file's EXIF orientation (missing or unreadable tags are `Normal`)
  so the caller can apply it.
