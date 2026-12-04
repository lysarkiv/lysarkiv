# Synthetic JPEG XL tiles (#290)

Codestreams for `raw_loader::samples::JpegXlLinearRawDng`'s synthetic JPEG
XL compressed LinearRaw DNGs. They are generated, not photographed, so they
carry no licence or provenance beyond this repository.

- `tile-N.jxl` (`JpegXlLinearRawDng::tiles()`): a 200×150 frame in four
  128×128 tiles (tile N is column `N % 2`, row `N / 2`). Each encodes
  `samples::jpeg_xl_tile_ppm(column, row)`, a 16-bit PPM of
  `samples::jpeg_xl_tile_source` (a logarithmic ramp from 2⁻¹² to 1.0
  across, bands of neutral, red, green, blue, yellow and cyan down), as
  Apple's ProRAW is encoded: lossy, XYB, a header of linear RGB with
  Rec. 2100 (BT.2020) primaries and a D65 white, and a 1000-nit intensity
  target, so jxl-oxide tone maps it unless decoded scene-linear.
- `lossless-tile-N.jxl` (`JpegXlLinearRawDng::lossless_tiles()`): the same
  PPMs and header, lossless (`-d 0`, not XYB), so they decode to the PPMs'
  values exactly. `cjxl` wraps a 16-bit lossless codestream in a container
  (it adds a level 10 box); the file is the bare codestream from its
  `jxlc` box.
- `strip-half.jxl` (`JpegXlLinearRawDng::overlapping_strips()`): a
  128×64 codestream encoded as `tile-N.jxl`, of the top 64 rows of
  `jpeg_xl_tile_ppm(0, 0)`. With `tile-0.jxl` it makes a hostile 128×128
  frame of two 64-row strips whose first codestream covers both.
- `srgb-lossless.jxl` (`JpegXlLinearRawDng::srgb_lossless()`): a 16×16
  lossless tile with an sRGB header (non-linear transfer), whose samples
  are not scene-linear. Its PPM is a 16-bit pattern,
  R = (x·4000) mod 65536, G = (y·4000) mod 65536, B = 30000, row by row;
  the bare codestream as above.

Encoded with libjxl's `cjxl` v0.11.2:

```sh
cjxl tile-N.ppm tile-N.jxl -d 1 -e 7 --intensity_target=1000 \
  -x color_space=RGB_D65_202_Rel_Lin --quiet
cjxl tile-N.ppm lossless-N.jxl -d 0 -e 7 --intensity_target=1000 \
  -x color_space=RGB_D65_202_Rel_Lin --quiet   # then take the jxlc box
cjxl small.ppm srgb.jxl -d 0 -e 7 -x color_space=RGB_D65_SRG_Rel_SRG --quiet
```

To regenerate, write each tile's PPM from a scratch test or program
(`std::fs::write("tile-N.ppm", raw_loader::samples::jpeg_xl_tile_ppm(column, row))`)
and run the commands above. A different libjxl may encode different bytes;
the tests compare the lossy decode with the source values within lossy
tolerances, and the lossless one with the PPMs exactly, not with these
bytes.

| File | Bytes | SHA-256 |
|---|---|---|
| `tile-0.jxl` | 1073 | `3f57eb52129227fedcde4fb3781907fe58a580a7775ea5b14a108ea2210c803b` |
| `tile-1.jxl` | 1583 | `1fbb3c15426b44eb9f6aa920e172acdb5d7319d56d17fd61c56192961f603d05` |
| `tile-2.jxl` | 800 | `245a4d33f67a549e1bc64c533eaf75657f9f8d294e09d4faa503a63e835afed3` |
| `tile-3.jxl` | 1207 | `baf6588aee389f81c197c91783ab005cab0aa4ecdf20b546861c0d5282c6e946` |
| `lossless-tile-0.jxl` | 841 | `a011a7cd0b8d27c5c03325ca4e5934907161c0e1e8ea194f50bfdc5e59521d0d` |
| `lossless-tile-1.jxl` | 1066 | `dc2d3afece4cb271d1b552cceb732c859696d670aec0b3e4e589de350e42c476` |
| `lossless-tile-2.jxl` | 863 | `8c53e2f2e43f4da53892fb5265e82eeb510090a72c23704672c7131f4538cfcc` |
| `lossless-tile-3.jxl` | 1280 | `e162cd40c21c0c7f6fbc474425cdf36c9c4f7775c3e5b64667d41e0d3a8ed9fc` |
| `strip-half.jxl` | 454 | `4db203c3fb3e7eabe3e1725442789000c3c2ee0817b93e762e02afa553eb84d3` |
| `srgb-lossless.jxl` | 117 | `5fa7c284d3914af846edcf592963c8cf8f311ad4488173de984a5f95749029b9` |
