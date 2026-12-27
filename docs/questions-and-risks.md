# Questions, Decisions, and Risks

This document is intended to provoke discussion rather than provide final answers.

## Product questions

1. Is this primarily a photo organizer with development features, or a RAW developer with organization features?
2. Should users import files into an archive, browse folders directly, or support both?
3. Should edits live in the archive, sidecar files, or both?
4. What is the minimum RAW workflow that would make the application genuinely useful?
5. Which operating system should receive the most polish first?
6. Is Windows a first-release requirement or a compatibility goal?
7. Should the application prioritize beginners, enthusiasts, or professional workflows?
8. How much interface density is desirable?
9. Which actions must be exceptionally fast from the keyboard?
10. What would make someone choose this over RawTherapee or darktable?

## UI questions

1. Should library and develop be distinct workspaces or two presentations of the same browser?
2. Is a permanent filmstrip valuable, or does it consume too much space?
3. Should panels use familiar photography terminology or introduce a simpler model?
4. How customizable should the workspace be?
5. Should the design follow the operating system theme or establish its own visual identity?
6. How should background rendering communicate progress without distracting the user?
7. How much information belongs directly on a thumbnail?
8. Can Slint support the desired polish without excessive custom control work?

## Technical questions

1. Which RAW decoder provides the best starting compatibility?
2. How much of the reference pipeline should be written internally?
3. Which stages benefit meaningfully from early GPU acceleration?
4. Can the viewport receive GPU textures without costly readback or copying?
5. What color-management behavior is required for the first useful release?
6. How should camera, ICC, DCP, and creative profiles be represented?
7. Should lens correction initially use Lensfun?
8. What is the smallest useful archive schema?
9. How portable are filesystem watching and removable-volume behaviors?
10. How will corrupted files and untrusted metadata be isolated?

## Major risks

### Scope

A Lightroom-class application includes several large products hiding inside one interface:

- asset management
- metadata processing
- RAW decoding
- color science
- GPU rendering
- export
- cross-platform desktop UI

Mitigation: define a narrow, useful vertical slice and resist broad feature parity.

### UI maturity

Slint may require substantial custom component work or expose desktop integration limitations.

Mitigation: run the mock UI spike before coupling application logic to it.

### Subtle image-processing errors

Generated processing code may be plausible and visually attractive while mathematically incorrect.

Mitigation:

- independent references
- curated test fixtures
- typed color domains
- CPU reference stages
- golden images
- human visual review

### Performance emerging too late

A correct pipeline can still feel unusable if caching, scheduling, and progressive rendering are added afterward.

Mitigation: prototype responsiveness and cancellation before implementing broad editing functionality.

### Excessive package fragmentation

Too many tiny crates can make routine changes difficult and increase build and dependency overhead.

Mitigation: use modules by default and create crates at meaningful ownership, testing, dependency, or safety boundaries.

### Plugin complexity

A premature external plugin ABI could constrain the pipeline before its contracts are understood.

Mitigation: begin with compile-time crate composition and defer external loading.

### RAW backend lock-in

A single decoder dependency may constrain camera support, output quality,
security response, packaging, or licensing. Running several active engines or
designing a runtime plugin ABI now would create a different form of complexity.

Mitigation: keep a project-owned compile-time decoder interface, evaluate
replaceable backends against the same fixtures/capabilities/performance/quality/
licensing evidence, and initially ship one default engine. Add another engine
only for focused comparison or a justified replacement.

### Licensing and provenance

Image libraries, profiles, fixture files, generated code, and copied assets may have incompatible terms.

Mitigation:

- record the origin and license of dependencies and fixtures
- use original icons and visual design
- avoid copying proprietary profiles, presets, layouts, text, or assets
- require review for generated code with unclear provenance
- obtain legal advice before significant public or commercial distribution

### Trademark confusion

Describing the repository primarily as “open-source Lightroom” could make another company’s trademark central to the project identity.

Mitigation:

- choose an original project name
- use product names only for truthful, secondary reference
- describe the project as independently implemented
- include a non-affiliation disclaimer
- avoid product names in repositories, packages, domains, and logos

## Suggested discussion prompts

When sharing the concept, ask reviewers:

1. Which part sounds most compelling?
2. Which part sounds unrealistic?
3. What is the smallest version you would personally use?
4. Which existing tool comes closest to what you want?
5. What frustrates you most about your current photo workflow?
6. Would local-only operation be a benefit or limitation?
7. Do you care more about organising photos, culling, or development?
8. What would immediately make the UI feel unprofessional?
9. Which features should explicitly not be built?
10. Would you contribute code, design feedback, test photos, or testing time?

## Near-term decisions

| Decision | Status |
|---|---|
| Product name | Lysarkiv, decided in #402 on 2026-12-25. “Photo Workflow Lab” was the working name. |
| Primary target user | Direction documented around photographers with large local libraries; validate with users |
| Primary operating system | Open; technical evidence is currently macOS/Metal only |
| Folder browsing versus managed archive | Direction selected: ordinary user-controlled originals indexed by a local archive |
| Cached-to-developed display | Validated for reviewed available RAWs with exact stable asset/selection/frame admission; cached and developed color are not claimed identical |
| Initial mock scope and visual direction | Completed in the disposable Slint UI spike |
| Slint prototype acceptance | Conditional: continue with a narrow boundary while validating grids, automation, platforms, recovery, and licensing |
| Fixture licensing policy | Established through provenance and dependency records |
| Repository license | Open |
| Contribution and agent-generated-code policy | Partially documented; complete before broader contribution |

## Remaining milestone boundary

The isolated browse-to-edit slice now persists stable asset/culling/exposure
state, extracts embedded previews, fills a versioned thumbnail cache, drives a
virtualized 1,000-record grid, remains useful with offline originals, opens
the exact selected reviewed RAW through the durable viewport, and indexes a
live source folder incrementally on a bounded worker pool off the UI thread
with generation-tagged cancellation/replacement safety. The remaining archive
boundary is visible cross-platform interaction review, filtering/metadata
breadth, cache repair/eviction, and representative private-corpus evidence.

Use its measured workload to set performance budgets and decide whether a
focused RAW-backend comparison is required. Then test resolution-pyramid and
tiled rendering before claiming scalable 100% full-resolution editing. The
detailed sequence and acceptance evidence are in
[Viability checkpoint and next milestones](viability-checkpoint.md).
