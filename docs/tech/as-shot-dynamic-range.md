### As-shot dynamic range (#174)

Fujifilm cameras have a dynamic range (DR) setting of 100 %, 200 % or
400 %, set by hand or chosen by DR Auto. At 200 % and 400 % the camera
exposes the RAW one or two stops below the metered exposure and its JPEG
engine lifts the picture back with a highlight-protecting curve. Until
process 8 we ignored it, so those photos rendered one or two stops dark.

- **Parsing (clean-room, bounded).** `raw_loader` reads three maker-note
  tags from the RAF's embedded JPEG: `DynamicRangeSetting` (0x1402, 0 Auto,
  1 Manual), `DevelopmentDynamicRange` (0x1403, the percentage set by
  hand) and `AutoDynamicRange` (0x140B, the percentage DR Auto chose), each
  a single SHORT. The path is RAF header → embedded JPEG → APP1 Exif (at
  most 32 segments, stopping at the scan) → IFD0 → Exif IFD → MakerNote
  ("FUJIFILM" plus a little-endian IFD offset relative to the note, at
  most 1024 entries); every offset and count is checked against the
  buffer, and any malformed, truncated or unexpected value reads as no
  setting. `CameraMetadata::dynamic_range` is an `AsShotDynamicRange
  {mode, development, auto}`; its `percent()` is the auto percentage under
  DR Auto and the manual one otherwise, and only 200 and 400 imply a
  baseline (1 or 2 stops). The tag numbers and names come from ExifTool's
  published tag table and black-box `exiftool` dumps of our own files;
  what they mean was derived from observation (below), not from any
  decoder's code. See the technology register.
- **What the values mean.** On 15 private photos (GFX 50R, X-Pro2 and XF10
  at DR 100 %, X-Pro2 DR Auto choosing 200 %, XF10 at DR 400 %), our
  process 7 render's mid-tones (camera JPEG luma 64–192) sat within 0.1
  stop of the camera's JPEG at 100 %, 1.4 display stops below it at 200 %
  and 2.2 at 400 % (the base curve's mid-tone slope is about 1.2), and +1
  or +2 EV brought each group to within a third of a stop. The cameras also
  record a minimum ISO of 400 (DR 200 %) and 800 (DR 400 %), consistent with
  one and two stops of headroom.
- **Process 8.** `DynamicRangeCompensation::for_process` is `AsShot` from
  V8 and `Off` before; `ProcessVersion::LATEST` was V8 (V9 since #172, which
  keeps the baseline). As in #84 and #168,
  new imports and full resets get V8; edited photos keep their process
  until **Photo ▸ Update to Current Process** (one undo step), and
  copy/paste never carries a process. The baseline is a
  `raw_loader::BaselineExposure`, applied in the develop right after the
  vignetting gain (whole frame, regions and binned draft blocks alike) and
  so before exposure, the tone controls, the spatial stage and the base
  curve. Auto white balance reads the mosaic, and the eyedropper samples
  the develop without the baseline, so neither changes. Every pixel is
  multiplied by `2^stops`, then the largest channel `m` above a knee
  `k = 0.35` (about a stop above mid grey) is compressed to
  `k + a·ln(1 + (m − k)/a)` with the channels scaled together, keeping hue
  and saturation; `a` is solved so that `2^stops`, the brightest level
  the sensor kept unclipped, lands at 0.9, just under the base curve's
  white. The curve has slope 1 at the knee, keeps rising (reconstructed
  highlights above the clip stay ordered), and below the knee the result
  is the exact gain. It is our own design, tuned on the photos above.
- **Byte-identity.** DR 100 % photos, PEFs and RAFs without the tags get no
  baseline, so their process 8 source is process 7's (the same source key,
  tiles and caches); every older process is unchanged and the pinned
  hashes did not move. Tests: the fixtures (both DR 100 %) render the same
  checksum under V7 and V8, and a test copy of the X-Pro2 fixture whose
  maker notes are rewritten to DR 200 % (`set_development_dynamic_range`)
  renders at V8 exactly `BaselineExposure::apply_pixel` of its V7 pixels;
  regions and binned levels match the whole frame; a paste between the DR
  100 % fixture and the DR 200 % copy keeps each file's own baseline.
- **Visibility.** A read-only note right-aligned in the Light heading
  (`develop.light.dynamic_range`, role text): "DR 200 %: +1 EV", "DR Auto
  400 %: +2 EV", or "DR 200 %: needs process 8" under an older process.
  Its accessible description and hover hint explain it ("The camera
  exposed this RAW 1 stop darker to keep its highlights …"). It takes no
  row of its own and shows while Light is collapsed (the panel is at its
  13" limit). We chose this over making Exposure's default and reset +1 or
  +2 EV: the baseline is the file's, so Exposure keeps meaning "relative
  to the camera's brightness" on every photo. A pasted +0.5 EV is +0.5 EV
  on a DR 100 % and a DR 400 % photo alike, Reset gives the camera's
  brightness, and the roll-off, which a plain Exposure gain would not
  get, stays tied to the metadata. `ui.inspect` reports `dynamic_range`:
  `setting` (`auto`, `manual`, `other:N`, or null), `development_percent`,
  `auto_percent`, `percent`, `baseline_ev` (what the setting implies),
  `applied` and `applied_ev` (what the photo's process applies), and the
  note's text and `description`. There is no command: it is not a control.
- **Results against the camera JPEGs** (1600 px renders; mid-tones are
  pixels the camera JPEG has at luma 64–192, as log₂ of our luma over
  the camera's, median per photo, then the median of the group; clipped is
  max channel ≥ 250, the group mean; "kept → clipped" is the share of
  pixels the camera kept at 200–245 that we clip; "upper" is the median
  luma difference where the camera has 192–245):

  | Group | Process 7 | Process 7 + plain +1/+2 EV | Process 8 |
  |---|---|---|---|
  | DR 100 % (6) | mid +0.03 st, clip 1.45 % (camera 1.98 %), kept → clipped 2.4 %, upper +12 | — | identical to process 7 |
  | DR 200 % (5) | mid −1.40 st (−41 codes), clip 8.57 % (camera 8.90 %), upper −18 | mid −0.28 st, clip 10.81 %, kept → clipped 17.0 %, upper +20 | mid −0.28 st (−9 codes), clip 9.12 %, kept → clipped 0.0 %, upper +15 |
  | DR 400 % (4) | mid −2.20 st (−67 codes), clip 0.71 % (camera 0.59 %), upper −72 | mid +0.04 st, clip 4.69 %, kept → clipped 29.0 %, upper +22 | mid +0.04 st (+2 codes), clip 1.25 %, kept → clipped 0.0 %, upper +14 |

  The DR 200 % photos are all X-Pro2s, which already sit 0.1–0.2 stop
  under the camera at DR 100 %, so the remaining −0.28 is that camera's
  offset, not the baseline. The knee and white were chosen on a grid
  (knee 0.25, 0.35, 0.5 × white 0.8–1.2) for the mid-tones, clipping
  close to the camera's and upper tones close to our DR 100 % renders.
- **Control demo.** No committed fixture was shot at DR 200 % or 400 %, so
  `cargo xtask control-demo` writes a copy of the X-Pro2 fixture with DR
  200 % in its maker notes beside a plain copy, both seeded at process 7
  in a third launch; it shows the note before and after Update to Current
  Process, checks `ui.inspect` and that the export brightens, and checks
  the DR 100 % copy exports byte-identically at process 7 and after the
  update. The copies are seeded with Sharpening Amount 0: the fixture is
  ISO 500, above the noise model's base ISO 100, where process 11 masks
  default sharpening (#176), a look change the comparison is not about.
- **Not done.** Newer bodies' D-Range Priority was not seen on the
  reviewed files and is not read; nor is any other maker's equivalent.
  The F-Log LUT inputs (#81) read the pixel after the baseline and its
  roll-off. Re-checked with Fujifilm's CLASSIC CHROME F-Log2 LUT against
  the camera's own Classic Chrome JPEGs: the group median of the mid-tone
  difference is DR 100 % −0.00 stop under both processes, DR 200 % −2.14
  under process 7 and −0.27 under process 8 (the X-Pro2's plain offset),
  and DR 400 % −3.67 and +0.06. `log_input_gain` was left unchanged; it
  still looks right once the baseline is applied.
