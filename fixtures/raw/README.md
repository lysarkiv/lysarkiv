# RAW fixture provenance

These six files are exact samples published by the DNGLab RawDB under CC0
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
| `nikon-z-50-iso250-12bit-lossless.nef` | [`Nikon/Z 50`](https://rawdb.dnglab.org/api/sets/Nikon/Z%2050): `raw_modes/NIKON Z 50_Large_ISO_250_12bits_Lossless.NEF` | 26,472,394 | `b25081cf9adcd51fec020b6d227ff094bc0327cbd26d76bad7e1dee3fb4c034a` |
| `nikon-z-50-iso250-14bit-lossless.nef` | [`Nikon/Z 50`](https://rawdb.dnglab.org/api/sets/Nikon/Z%2050): `raw_modes/NIKON Z 50_Large_ISO_250_14bits_Lossless.NEF` | 31,261,568 | `5e93735923229117abee2779d81f114f180f361e8ae553c9dd9bdaaedb0d9e02` |
| `canon-eos-10d.crw` | [`Canon/EOS 10D`](https://rawdb.dnglab.org/api/sets/Canon/EOS%2010D): `raw_modes/EOS 10D.CRW` | 7,787,330 | `b0730eb3a67cc2281a32e0b2ee104199246928d954a68b7e5b72366514c73d02` |

Download endpoints:

- <https://rawdb.dnglab.org/api/download/Pentax/K10D/raw_modes/PENTAX%20K10D_RAW_ISO_100.PEF>
- <https://rawdb.dnglab.org/api/download/Fujifilm/X-Pro2/compressed/X-Pro2_ISO_500_Bitdepth_14_26%20MiB.RAF>
- <https://rawdb.dnglab.org/api/download/Fujifilm/GFX%2050R/compressed/GFX%2050R_ISO_100_Bitdepth_14_50%20MiB.RAF>
- <https://rawdb.dnglab.org/api/download/Nikon/Z%2050/raw_modes/NIKON%20Z%2050_Large_ISO_250_12bits_Lossless.NEF>
- <https://rawdb.dnglab.org/api/download/Nikon/Z%2050/raw_modes/NIKON%20Z%2050_Large_ISO_250_14bits_Lossless.NEF>
- <https://rawdb.dnglab.org/api/download/Canon/EOS%2010D/raw_modes/EOS%2010D.CRW>

The Pentax and Fujifilm files were acquired on 2026-08-18, the Nikon Z 50
files on 2026-12-01 (#274), and the Canon EOS 10D file on 2026-12-01 (#275).
The Z 50's set record is `nikon-z-50-rawdb-set.json` and the 10D's
`canon-eos-10d-rawdb-set.json`. Verify the committed bytes from
this directory with:

```sh
shasum -a 256 -c SHA256SUMS
```

The fixtures exercise the durable loader with Pentax Bayer PEF, Fujifilm
X-Trans RAF, Fujifilm Bayer RAF and Nikon Bayer NEF (the Z 50's two bit
depths, both lossless, shot on the NIKKOR Z DX 16-50mm kit lens at 20 mm,
whose in-file distortion polynomial the loader applies) inputs. They do not establish broad camera
compatibility or production RAW quality.

The first five are the validated bodies (`raw_loader::VALIDATED_BODIES`,
#275). The Canon EOS 10D CRW (ISO 200, 3088x2056 developed) is the one
fixture of the **Opens** tier: a camera rawler decodes as a Bayer mosaic that
develops fully with rawler's colour matrix and no in-file lens corrections
(Canon's are not read; of the makers whose are, only Fujifilm's apply to
bodies that are not validated), and that the Info panel marks "Camera not validated". Its develop is pinned too
(FNV-1a `df1fa24b00b09dbb`, process 4) so a change to the generic path is
seen, but that does not make the body validated.

The isolated `spikes/raw-region/` experiment also uses the first three sources for
LibRaw 0.22.2 metadata/full-half discovery, exact cropbox core/seam evidence,
scene-linear range, decoder/demosaic cancellation, and accounted memory. It
writes no region, readback, tile, or derived image.

Durable as-shot development (process 3: highlight reconstruction and the
residual X-Trans demosaic) pins the complete finite RGB-f32 output, not only
the source bytes. The X-Pro2 frame is the 6000x4000 RAF crop
(`RawImageCropTopLeft` 21,16), not rawler's 5920x4038 active area. Its process
2 (nearest-shell X-Trans) checksum, `38dbfa6d9d98c5be`, stays pinned by
`earlier_processes_keep_their_development`; Bayer output is the same under
processes 2 and 3. The Z 50 frames are the maker note's CropArea (16,8
5568x3712), the camera JPEG's image area:

| Fixture | Developed dimensions | FNV-1a RGB-f32 checksum | Per-channel minimum | Per-channel maximum |
|---|---:|---:|---|---|
| Pentax K10D | 3872x2592 | `3a98ecacccbbbccc` | `[-0.053466164, 0.000095111114, -0.008226205]` | `[1.149774, 1.1652029, 1.1561121]` |
| Fujifilm X-Pro2 | 6000x4000 | `8831a71f3749e65d` | `[-0.04773248, 0.0029939609, -0.2781525]` | `[0.6354682, 1.4542991, 0.6488439]` |
| Fujifilm GFX 50R | 8256x6192 | `1b76efc6e88a8d1b` | `[-0.24397561, -0.07089579, -0.114919856]` | `[2.0662582, 1.9839982, 2.2406652]` |
| Nikon Z 50, 12-bit | 5568x3712 | `8f04d0917f842801` | `[-0.08700316, -0.053651363, -0.030907221]` | `[2.273182, 2.4644115, 2.3053136]` |
| Nikon Z 50, 14-bit | 5568x3712 | `3ec5fa87ae43457d` | `[-0.18608917, 0.00032047252, -0.09735006]` | `[2.3702285, 2.4536746, 2.1114872]` |

Tests pin the exact IEEE-754 bit patterns for these minima, maxima, their
per-channel ranges, the checksums, and repeat development. These are developed
working-space results after decode, scaling, interpolation/demosaic, as-shot
white balance, and calibration, not untouched sensor mosaic data. Every reviewed
fixture has at least one channel maximum above `1.0`; the fixture test asserts
that recoverable highlight headroom explicitly.
