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
