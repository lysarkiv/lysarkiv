## Desktop crate layout

The desktop executable remains in `apps/desktop`. Its thin `src/main.rs`
calls the app library in `src/lib.rs`; private unit tests stay with that
library. Headless UI checks live in the separate integration-test crate
`apps/desktop/tests/checks.rs`, with area modules in `tests/ui_check/`.

`crates/desktop-ui` owns the Slint sources and build script. The app library
and checks share its generated Rust instead of compiling it again under
`cfg(test)`. The UI crate excludes generated code from the empty lib-test
target that `clippy --all-targets` requests. Rust-only app edits reuse its
cached output. See [desktop build units](../development.md#desktop-build-units)
for commands and the checks' test mode (macOS, Linux/Android and Windows).

## Tentative wider workspace

```text
apps/
  desktop/              Application executable

crates/
  application/          User actions and high-level coordination
  ui-bridge/            Slint-facing application API
  ui-render-bridge/     Connection between UI and image viewport

  catalog/              Catalog domain model
  catalog-sqlite/       SQLite persistence
  metadata/             Normalized metadata types
  sidecar/              Nondestructive edit serialization

  image-types/          Pixels, dimensions, regions and color-domain types
  image-io/             Common decoding interfaces
  decode-jpeg/          JPEG decoding
  decode-png/           PNG decoding
  decode-raw/           RAW decoding and embedded previews

  pipeline/             Processing graph and stage contracts
  pipeline-cpu/         Clear, deterministic reference implementation
  pipeline-gpu/         Accelerated wgpu implementation

  transform-basic/      Exposure, contrast and simple color operations
  transform-geometry/   Crop, rotation and resampling
  transform-lens/       Distortion and vignetting correction
  transform-color/      Profiles and color-space transformations

  scheduler/            Priorities, cancellation and render revisions
  preview-cache/        Thumbnail and developed-preview cache
  export/               Output rendering and encoding

  test-support/         Shared assertions and fixture utilities
  test-corpus/          Test-case descriptions and fixture discovery
```

The exact number of crates should evolve. A component deserves its own crate when it has a meaningful interface, independent tests, optional dependencies, multiple implementations, or a distinct safety boundary.

Small arithmetic operations can remain modules rather than becoming tiny packages.
