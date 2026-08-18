# RAW fixture provenance

`pentax-k10d-iso100.pef` is the exact file published by the DNGLab RawDB
`Pentax/K10D` set as:

```text
raw_modes/PENTAX K10D_RAW_ISO_100.PEF
```

- Source set: <https://rawdb.dnglab.org/api/sets/Pentax/K10D>
- Download:
  <https://rawdb.dnglab.org/api/download/Pentax/K10D/raw_modes/PENTAX%20K10D_RAW_ISO_100.PEF>
- Published license: CC0 1.0
- Published size: 9,561,139 bytes
- Published and verified SHA-256:
  `e35ae4154a468be3154f5f462e884ba5941f010d3e8f23d347fbec14809f44d3`
- Acquired: 2026-08-18

DNGLab's [sample contribution
policy](https://github.com/dnglab/dnglab/blob/main/CONTRIBUTE_SAMPLES.md)
requires submitted sample sets to use CC0 and requires submitters to state that
they own the images. The public set record does not identify this fixture's
uploader, so this repository does not make a more specific authorship claim.

Verify the committed bytes with:

```sh
shasum -a 256 fixtures/raw/pentax-k10d-iso100.pef
```

This fixture is shared by the disposable RAW evidence and the durable PEF
adapter tests. It tests one PEF decoder path and does not establish multi-vendor
compatibility or production RAW quality.
