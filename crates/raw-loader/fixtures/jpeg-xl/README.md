# Synthetic JPEG XL tiles (#290)

The four tiles of `raw_loader::samples::JpegXlLinearRawDng::tiles()`, a
200×150 JPEG XL compressed LinearRaw DNG in 128×128 tiles (tile N is
column `N % 2`, row `N / 2`). They are generated, not photographed, so
they carry no licence or provenance beyond this repository: each encodes
`samples::jpeg_xl_tile_ppm(column, row)`, a 16-bit PPM of
`samples::jpeg_xl_tile_source` (a logarithmic ramp from 2⁻¹² to 1.0
across, bands of neutral, red, green, blue, yellow and cyan down), as
Apple's ProRAW is encoded: lossy, XYB, a linear Rec. 709 / D65 header and
a 1000-nit intensity target, so jxl-oxide tone maps it unless decoded
scene-linear.

Encoded with libjxl's `cjxl` v0.11.2:

```sh
cjxl tile-N.ppm tile-N.jxl -d 1 -e 7 --intensity_target=1000 \
  -x color_space=RGB_D65_202_Rel_Lin --quiet
```

To regenerate, write each PPM from a scratch test or program
(`std::fs::write("tile-N.ppm", raw_loader::samples::jpeg_xl_tile_ppm(column, row))`)
and run the command above; a different libjxl may encode different bytes,
and the tests compare the decode with the source values within lossy
tolerances, not with these bytes.

| File | Bytes | SHA-256 |
|---|---|---|
| `tile-0.jxl` | 1073 | `3f57eb52129227fedcde4fb3781907fe58a580a7775ea5b14a108ea2210c803b` |
| `tile-1.jxl` | 1583 | `1fbb3c15426b44eb9f6aa920e172acdb5d7319d56d17fd61c56192961f603d05` |
| `tile-2.jxl` | 800 | `245a4d33f67a549e1bc64c533eaf75657f9f8d294e09d4faa503a63e835afed3` |
| `tile-3.jxl` | 1207 | `baf6588aee389f81c197c91783ab005cab0aa4ecdf20b546861c0d5282c6e946` |
