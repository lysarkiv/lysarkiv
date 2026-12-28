# Fixture Provenance Record

## Purpose

Fixtures are reviewed independently from the software that reads them. A
fixture may be committed only when its origin, redistribution terms, acquisition
method, checksum, and intended test scope are recorded.

The registered RAW test files are downloaded, not tracked in Git. See
[`fixtures/raw/README.md`](../../fixtures/raw/README.md) for setup.

## Registered fixtures

### Pentax K10D PEF

| Field | Record |
|---|---|
| Path | `fixtures/raw/pentax-k10d-iso100.pef` |
| Published path | `raw_modes/PENTAX K10D_RAW_ISO_100.PEF` in the DNGLab RawDB `Pentax/K10D` set |
| Authoritative set | <https://rawdb.dnglab.org/api/sets/Pentax/K10D> |
| Download | <https://rawdb.dnglab.org/api/download/Pentax/K10D/raw_modes/PENTAX%20K10D_RAW_ISO_100.PEF> |
| Published license | CC0 1.0 |
| Rights basis | RawDB's contribution policy requires submitters to own submitted images and license sample sets under CC0 |
| Attribution limits | The public set record has no uploader identity; the repository does not infer or claim a more specific author |
| Size | 9,561,139 bytes |
| SHA-256 | `e35ae4154a468be3154f5f462e884ba5941f010d3e8f23d347fbec14809f44d3` |
| Acquired | 2026-08-18 through the public RawDB download endpoint |
| Scope | One Pentax PEF decode, durable off-thread Bayer development/GPU exposure path, WB/exposure references, bounded spike ICC/JPEG comparison, and isolated LibRaw region/seam/reduction/cancellation evidence |
| Local records | `fixtures/raw/README.md` and `fixtures/raw/rawdb-set.json` |

### Fujifilm X-Pro2 RAF

| Field | Record |
|---|---|
| Path | `fixtures/raw/fujifilm-x-pro2-iso500-compressed.raf` |
| Published path | `compressed/X-Pro2_ISO_500_Bitdepth_14_26 MiB.RAF` in the DNGLab RawDB `Fujifilm/X-Pro2` set |
| Authoritative set | <https://rawdb.dnglab.org/api/sets/Fujifilm/X-Pro2> |
| Download | <https://rawdb.dnglab.org/api/download/Fujifilm/X-Pro2/compressed/X-Pro2_ISO_500_Bitdepth_14_26%20MiB.RAF> |
| Published license | CC0 1.0 |
| Rights basis | RawDB's contribution policy requires submitters to own submitted images and license sample sets under CC0 |
| Attribution limits | The public set record has no uploader identity; the repository does not infer or claim a more specific author |
| Size | 26,801,696 bytes |
| SHA-256 | `9502fddca2d32341999e52c9aa7f5f47b32a03468b26b8fe54880c72a496cf5a` |
| Acquired | 2026-08-18 through the public RawDB download endpoint |
| Scope | Fujifilm X-Trans RAF decode, exact metadata, deterministic as-shot development, durable off-thread exposure, and isolated LibRaw region/seam/reduction/cancellation evidence |
| Local records | `fixtures/raw/README.md` and `fixtures/raw/fujifilm-x-pro2-rawdb-set.json` |

### Fujifilm GFX 50R RAF

| Field | Record |
|---|---|
| Path | `fixtures/raw/fujifilm-gfx-50r-iso100-compressed.raf` |
| Published path | `compressed/GFX 50R_ISO_100_Bitdepth_14_50 MiB.RAF` in the DNGLab RawDB `Fujifilm/GFX 50R` set |
| Authoritative set | <https://rawdb.dnglab.org/api/sets/Fujifilm/GFX%2050R> |
| Download | <https://rawdb.dnglab.org/api/download/Fujifilm/GFX%2050R/compressed/GFX%2050R_ISO_100_Bitdepth_14_50%20MiB.RAF> |
| Published license | CC0 1.0 |
| Rights basis | RawDB's contribution policy requires submitters to own submitted images and license sample sets under CC0 |
| Attribution limits | The public set record has no uploader identity; the repository does not infer or claim a more specific author |
| Size | 52,148,704 bytes |
| SHA-256 | `35109fc20a849026c43c47674902431ef5a2d54b09b616995263dc75df17912f` |
| Acquired | 2026-08-18 through the public RawDB download endpoint |
| Scope | Fujifilm Bayer RAF decode, exact metadata, deterministic as-shot development, durable off-thread exposure, and isolated LibRaw region/seam/reduction/cancellation/memory evidence |
| Local records | `fixtures/raw/README.md` and `fixtures/raw/fujifilm-gfx-50r-rawdb-set.json` |

DNGLab's contribution policy is at
<https://github.com/dnglab/dnglab/blob/main/CONTRIBUTE_SAMPLES.md>. It states
that sample sets must be CC0 and that submitters explicitly state they own the
images. Every downloaded RAW was accepted only after its SHA-256 and size
matched its public set record.

These three files cover two makers, three cameras, Bayer and X-Trans mosaics,
and two file extensions. They do not support a broad compatibility claim. Any
additional RAW, ICC, DCP, camera-profile, metadata, or trusted-reference output
requires its own entry and redistribution review before it is committed.

### Cached Fujifilm X-T2 noise-reduction evaluation input (#321)

| Field | Record |
|---|---|
| Local storage | Corpus cache only, never committed; registered in `xtask/raw-corpus.json` |
| Published path | `compressed/X-T2_ISO_400_Bitdepth_14_22 MiB.RAF` |
| Authoritative set | <https://rawdb.dnglab.org/api/sets/Fujifilm/X-T2> |
| Published license | CC0 1.0; RawDB's contribution policy described above |
| Attribution limits | No uploader identity in the public set record |
| Size | 23,346,352 bytes |
| SHA-256 | `f756ad5be551a8b3e1b503a8a6f7e8e637fba519c0b0f8c79dd58e94b0287602` |
| Acquired | 2026-12-13; downloaded bytes matched the set's size and hash |
| Scope | Native ISO 400 and explicitly simulated higher-ISO comparisons of original classical noise-reduction candidates; no camera validation promotion |
| Record | [Noise reduction evaluation](../tech/noise-reduction-evaluation.md) |

Earlier experiments (since removed) also used generated in-memory pixels
and measured optional private local RAFs. Those were never registered
fixtures: only anonymous aggregate dimensions, timing, memory, queue/cache,
and pass/fail observations were recorded, and no private path, filename,
checksum, original, screenshot, readback, tile, or other derived image was
committed.

## Malformed fixtures

Malformed and unsupported-input tests generate short byte sequences in the
test process and remove them afterward. No external malformed corpus is
committed.
