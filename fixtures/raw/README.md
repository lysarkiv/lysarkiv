# RAW fixture provenance

These three files are exact samples published by the DNGLab RawDB under CC0
1.0. The public set records are committed beside the fixtures, and RawDB's
[sample contribution policy](https://github.com/dnglab/dnglab/blob/main/CONTRIBUTE_SAMPLES.md)
requires submitters to own their images and license every sample set under CC0.
The set records do not identify the uploaders, so this repository makes no more
specific authorship claim.

| Local file | RawDB set/path | Published size | Published SHA-256 |
|---|---|---:|---|
| `pentax-k10d-iso100.pef` | [`Pentax/K10D`](https://rawdb.dnglab.org/api/sets/Pentax/K10D): `raw_modes/PENTAX K10D_RAW_ISO_100.PEF` | 9,561,139 | `e35ae4154a468be3154f5f462e884ba5941f010d3e8f23d347fbec14809f44d3` |
| `fujifilm-x-pro2-iso500-compressed.raf` | [`Fujifilm/X-Pro2`](https://rawdb.dnglab.org/api/sets/Fujifilm/X-Pro2): `compressed/X-Pro2_ISO_500_Bitdepth_14_26 MiB.RAF` | 26,801,696 | `9502fddca2d32341999e52c9aa7f5f47b32a03468b26b8fe54880c72a496cf5a` |
| `fujifilm-gfx-50r-iso100-compressed.raf` | [`Fujifilm/GFX 50R`](https://rawdb.dnglab.org/api/sets/Fujifilm/GFX%2050R): `compressed/GFX 50R_ISO_100_Bitdepth_14_50 MiB.RAF` | 52,148,704 | `35109fc20a849026c43c47674902431ef5a2d54b09b616995263dc75df17912f` |

Download endpoints:

- <https://rawdb.dnglab.org/api/download/Pentax/K10D/raw_modes/PENTAX%20K10D_RAW_ISO_100.PEF>
- <https://rawdb.dnglab.org/api/download/Fujifilm/X-Pro2/compressed/X-Pro2_ISO_500_Bitdepth_14_26%20MiB.RAF>
- <https://rawdb.dnglab.org/api/download/Fujifilm/GFX%2050R/compressed/GFX%2050R_ISO_100_Bitdepth_14_50%20MiB.RAF>

All three files were acquired on 2026-08-18. Verify the committed bytes from
this directory with:

```sh
shasum -a 256 -c SHA256SUMS
```

The fixtures exercise the durable loader with Pentax Bayer PEF, Fujifilm
X-Trans RAF, and Fujifilm Bayer RAF inputs. They do not establish broad camera
compatibility or production RAW quality.

The isolated `spikes/raw-region/` experiment also uses all three sources for
LibRaw 0.22.2 metadata/full-half discovery, exact cropbox core/seam evidence,
scene-linear range, decoder/demosaic cancellation, and accounted memory. It
writes no region, readback, tile, or derived image.

Durable as-shot development (process 3: highlight reconstruction and the
residual X-Trans demosaic) pins the complete finite RGB-f32 output, not only
the source bytes. The X-Pro2 frame is the 6000x4000 RAF crop
(`RawImageCropTopLeft` 21,16), not rawler's 5920x4038 active area. Its process
2 (nearest-shell X-Trans) checksum, `38dbfa6d9d98c5be`, stays pinned by
`earlier_processes_keep_their_development`; Bayer output is the same under
processes 2 and 3:

| Fixture | Developed dimensions | FNV-1a RGB-f32 checksum | Per-channel minimum | Per-channel maximum |
|---|---:|---:|---|---|
| Pentax K10D | 3872x2592 | `3a98ecacccbbbccc` | `[-0.053466164, 0.000095111114, -0.008226205]` | `[1.149774, 1.1652029, 1.1561121]` |
| Fujifilm X-Pro2 | 6000x4000 | `8831a71f3749e65d` | `[-0.04773248, 0.0029939609, -0.2781525]` | `[0.6354682, 1.4542991, 0.6488439]` |
| Fujifilm GFX 50R | 8256x6192 | `1b76efc6e88a8d1b` | `[-0.24397561, -0.07089579, -0.114919856]` | `[2.0662582, 1.9839982, 2.2406652]` |

Tests pin the exact IEEE-754 bit patterns for these minima, maxima, their
per-channel ranges, the checksums, and repeat development. These are developed
working-space results after decode, scaling, interpolation/demosaic, as-shot
white balance, and calibration, not untouched sensor mosaic data. Every reviewed
fixture has at least one channel maximum above `1.0`; the fixture test asserts
that recoverable highlight headroom explicitly.
