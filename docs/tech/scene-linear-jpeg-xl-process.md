### Scene-linear JPEG XL, process 15 (#290)

ProRAW from the iPhone 14 Pro on may store its LinearRaw frame as JPEG XL
tiles. rawler 0.7.2 decodes them with jxl-oxide 0.12 into the header's
encoding (linear, Rec. 2100 primaries, D65), and for an XYB frame whose intensity target
is above 255 nits (Apple: 1000) jxl-color first tone maps it, Rec. 2408
from the target to 255 nits, then gamut maps it. The samples Lysarkiv
develops were therefore a display rendering: mid-tones about 2 EV
bright and highlights compressed, with the gain map and profile left off
under process 14 because they would apply on top.

- **Decode** (`raw_loader::jxl`). From process 15 the tiles are decoded
  again, asking jxl-oxide for the XYB samples, and inverted exactly as
  jxl-color inverts them (cube-root bias, cube, inverse opsin matrix),
  scaled by `255 / intensity_target`, then one 3×3 matrix (f64, D65)
  from sRGB to the header's primaries. Only frames whose header says
  linear RGB, D65, are taken this way; any other keeps rawler's decode,
  without the map and profile, under every process. A lossless (non-XYB)
  frame with such a header is scene-linear as rawler decodes it
  (jxl-oxide's transform to its own header is a no-op): it is not decoded
  again and keeps no tile bytes, and from 15 takes the map and profile. A
  fork or patch of rawler was not needed: the tiles are re-read from the
  raw IFD, decoded on every core, and the result replaces rawler's
  samples. This first cost +0.49 s and about +145 MB transient on the CC0
  iPhone 15 Pro; #296 removed it (below).
- **One decode (#296).** When the process is known
  (`RawDecoder::decode_as`: render-core, the Develop view, the preview
  worker), a process 15 open has rawler read a proxy of the file: the raw
  IFD's `Compression` set to 1 and every tile pointed at one appended
  block of zeros, so rawler reads every tag as from the file (geometry is
  exact, unlike #285's 1×1 proxy) and allocates the frame without
  decoding a codestream; `jxl.rs` fills it scene-linear, in bands of 64
  rows a tile. The fingerprint, which is archive identity and the grain
  seed, keeps rawler's tone-mapped samples: each of its 4,096 is
  tone-mapped beside the linear decode through jxl-color's transform on
  its 8-aligned block of 8 pixels, which jxl-color's SIMD steps (chunks
  of 8 and 4 from a plane's start, a scalar tail) take exactly as within
  the tile. A tone-mapped open stays rawler's, which is faster at it
  (0.47 s against 0.65 s here), so process 14 and earlier run main's code.
  `inspect` reads the proxy too. Strips, non-`LONG` tables and frames
  with a linearization table or interleave factors (which rawler applies
  after decoding) are not proxied. Such an XYB frame is no longer taken
  as a JPEG XL frame at all (#290's decode would have misplaced it); a
  lossless one still is, never decoded again, and keeps process 15's gain
  map and embedded profile. A codestream that does not fill its tile
  exactly (only the last strip may be short) fails the decode, as
  rawler's does, rather than leaving the proxy's zeros or writing over a
  neighbour's rows. On the 15 Pro: a scene-linear open 1.05 →
  0.48 s and about 690 → 585 MB peak; a 256–2048 px render 1.33–1.43 →
  0.78–0.88 s and 876–890 → 732–772 MB; the Develop view's first draft
  1.17–1.19 → 0.63 s and 979–984 → 880–899 MB; `inspect` 0.48 →
  0.05 s. Every develop is the same bytes (corpus pins at 14 and 15, and
  the corpus also decodes for each pinned process and requires the same
  checksum and fingerprint).
- **Precision.** u16, as the file: the step is 0.29 codes rms against
  2–7 codes of local noise in the darkest blocks. Negatives (lossy
  out-of-gamut) clamp to 0 and values above white to white; nothing
  wraps. The 15 Pro has neither.
- **Caching.** The decoding is part of `DevelopOptions`, so
  `MosaicSource::develops_as` fails across it and a tone-mapped frame
  never serves a process 15 render or the reverse (tested). The
  compressed tiles (about 8 MB for 48 MP) stay with an XYB frame, so a reused frame
  switches decoding in place; back to tone-mapped is rawler's bytes
  exactly. `CameraMetadata`'s gain map and embedded profile follow the
  decoding, so every caller that binds them from the source's metadata
  gets them only for a linear frame.
- **Accuracy.** At 1024 px, cube-root luminance correlation and mean
  ratio on the CC0 iPhone 15 Pro, the only JPEG XL ProRAW available
  (no local one exists):

  | Reference | Process 14 | Process 15 |
  |---|---|---|
  | Core Image (`CIRAWFilter`, local tone mapping on) | 0.970, −0.06 EV | 0.9995, +0.00 EV |
  | Apple's embedded preview | 0.966, −0.18 EV | 0.9987, −0.12 EV |

  Core Image against the preview is 0.9991, −0.12 EV.
- **Tests.** A synthetic JPEG XL LinearRaw DNG (four cjxl tiles of a
  known log ramp and colour bands, lossy and lossless, plus a lossless
  sRGB tile, `crates/raw-loader/fixtures/jpeg-xl`)
  checks the decode against the source values, the gain map and profile
  binding under 15 only, the region against the whole frame, and reuse
  across processes; the corpus pins the 15 Pro's develop at 14 and 15.
- **Look stability.** Process 14's develop of the 15 Pro is pinned and
  unchanged; existing edits keep their process until **Update to Current
  Process**.
