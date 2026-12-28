### Floating-point and very large LinearRaw DNGs (#285)

> Historical note: this page refers to the former `pwl` tool, removed in #503.

#279 left two kinds of LinearRaw DNG unsupported: float samples (HDR
merges) and frames over rawler 0.7's allocation limits (500 million
samples, 50,000 a side). The second is the case that matters: about 200 of
a set of local Epson V700 and LS-50 film scans are LinearRaw DNGs, and the
largest V700 ones, 13920×14095 RGB 16-bit, are 588 million samples
(1.2 GB uncompressed, no embedded preview).

- **Float.** `linear.rs` reads `f32` samples beside `u16`: white 1.0 and
  black 0 as in the DNG SDK, never clipped (values past white are scene
  highlights) and so never reconstructed: process 13's hue-keeping
  reconstruction, which starts at 0.9 of white, would neutralise them (the
  demo's synthetic merge showed hard edges where a channel crossed white).
  A sample that is not finite reads as black. Integer frames
  are read exactly as before (the same arithmetic, the same clip
  thresholds); every pinned develop is unchanged.
- **Reduced decoding** (`raw_loader::large`). rawler cannot decode part of
  a frame, and maps the whole file, so a frame over its limits is read
  around it. rawler reads the metadata from a proxy (the file's bytes
  except the raw strips, which stay zero and unallocated, with the raw
  IFD's size patched to 1×1 and its crop tags hidden), and the frame is
  read from the file in 4 MiB runs of rows into k×k block means, the
  active area and default crop scaled by k. k is the smallest from 2 that
  fits rawler's limits and 400 MB of decoded samples. The archive and the
  develop both see the reduced size, so edits, crops and exports are of
  that frame; `CameraMetadata::decode_reduction` records k. Tiling the
  develop over the full-resolution frame would keep every pixel, but
  rawler would still need to read the frame, and the export of a
  13920×14095 frame alone is 2.4 GB of working RGB; a film scan at half
  its scanned resolution (6960×7048, 49 MP for the V700) keeps more than
  the film resolves at that scale.
- **What is read reduced.** LinearRaw, one or three samples a pixel,
  uncompressed chunky strips of 8- or 16-bit integers or 32-bit floats,
  one black level per channel, no linearization table: what film scanners
  write. Every `.dng` is probed (its header and IFDs only; other formats
  are never read reduced), since a frame can be over 50,000 samples a row
  in a file under 500 MB. Any other frame over the limits stays
  unsupported, with the reason in the message. The probe and the reduced
  read run inside the decoder's panic containment, like rawler.
- **Measured** (release, M-series laptop, a copy of the largest local V700
  scan): inspect 0.28 s and 40 MB peak (it decoded the whole frame
  before, and panicked); `pwl render` at full size 3.7 s and 0.94 GB peak,
  at 2048 px 1.4 s and 0.54 GB. His smaller V700 and LS-50 DNGs, under the
  limits, take the old path.
- **Re-read.** `library_index::SUPPORT_VERSION` 3 reads every photo indexed
  as Unsupported again once, so these open without a rescan by hand.
