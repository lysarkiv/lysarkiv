## Implemented first durable slice

> Historical note: this page refers to the former `pwl` tool, removed in #503.

The first durable implementation narrows the tentative workspace to
`image-domain`, `raw-loader`, `viewport-renderer`, `preview-service`,
`slint-render-bridge`, and `apps/desktop`, plus the pure-logic
`develop-pyramid` for the Develop view (#51). It decodes one supported NEF,
PEF or RAF off-thread, retains the finite developed scene-linear range (including
negative and greater-than-one channels) in RGBA16F level planes and tiles on
Slint's shared wgpu device, and renders revisioned exposure changes into
immutable imported textures. (The original whole-frame RGBA32F path remains in
`preview-service` for the browse-to-edit adapter and `render-cli`; the desktop
Develop view no longer uses it.) The final display conversion alone maps negative values to black and
clips values above the display range.

This is a deliberate vertical boundary, not a commitment to collapse the later
archive, pipeline, scheduler, or color-management architecture into these six
packages. See [Durable RAW exposure vertical slice](../raw-exposure-vertical-slice.md)
for ownership, copy behavior, spike disposition, and limitations.

The edit model is now promoted ahead of the second develop control:
`develop-settings` owns the typed settings document, the declarative control
registry, process-version policy, and snapshot undo history, and
`catalog-sqlite` persists per-photo develop state and history. See
[Develop settings, controls, and process versions](develop-settings.md#develop-settings-controls-and-process-versions).

The archive spike now contains a deliberately isolated application adapter over
those durable crates. It keeps the spike's one SQLite/cache implementation,
maps a stable archive asset plus selection generation onto a process-local
`ImageId`, uses the shared `FrameSession` for revision/sequence creation, and
imports a developed texture only after both selection admission and durable
`AdmissionGate` admission succeed. This proves the seam without prematurely
promoting the spike UI or schema into the workspace.

The spike's proven library schema and incremental indexing design have since
been rewritten durably: `catalog-sqlite` is one archive for the library and
develop state (roots, scans, file identity, availability, metadata,
preview-cache index, culling, settings and history, with backed-up
per-component migrations), and `library-index` indexes folders in the
background into it, making thumbnails from embedded previews read through
`raw-loader`. Neither depends on experiment code. See
[The durable archive](../library-and-catalog.md#the-durable-archive).
