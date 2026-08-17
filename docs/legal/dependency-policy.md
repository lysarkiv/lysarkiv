# Dependency Policy and Review Record

## Purpose

This policy governs third-party code, native libraries, Rust crates, data sets, profiles, fonts, tools, and generated artifacts used by Photo Workflow Lab.

The goals are to maintain clear provenance, compatible distribution terms, narrow trust boundaries, and a dependency set that agents and humans can understand and test.

## Selection principles

Prefer dependencies that have:

- clear copyright and license information using recognizable SPDX identifiers where possible;
- identifiable maintainers and an authoritative upstream source;
- active maintenance or a well-understood stable status;
- documented releases and security reporting practices;
- tests and, for untrusted input parsing, preferably fuzzing;
- an API that can be isolated behind a project-owned interface;
- no unnecessary network service, telemetry, or cloud requirement;
- behavior grounded in public specifications or documentation.

Avoid or escalate dependencies that have:

- missing, ambiguous, custom, or conflicting license terms;
- unclear provenance or unofficial repackaging;
- bundled profiles, models, fixtures, fonts, or assets with separate unknown terms;
- abandoned parsers exposed directly to untrusted files;
- invasive platform hooks or unnecessary privileges;
- a large transitive graph for a narrow use case;
- terms incompatible with the intended project or distribution license.

## Established implementations

For complex codecs, metadata formats, color management, RAW parsing, camera profiles, and lens databases, prefer evaluating established implementations before writing a replacement.

This preference is based on engineering maturity, test coverage, and traceability. It is not a representation that an established dependency eliminates third-party patent risk.

Use narrow adapter crates for:

- native C or C++ libraries;
- unsafe Rust;
- parsers of untrusted or malformed files;
- platform-specific APIs;
- components that may need replacement;
- libraries with complex object-lifetime or threading rules.

Objects owned by a native dependency should not escape its adapter unless the ownership and safety contract is explicit and tested.

## Required review information

Record the following before accepting a material runtime dependency:

| Field | Required information |
|---|---|
| Package/component | Exact package and upstream project name |
| Purpose | Capability it provides and why it is needed |
| Version policy | Pinning, semver range, update strategy, or system-library policy |
| Upstream | Authoritative repository or website |
| License | SPDX expression plus any separate notices or exceptions |
| Bundled material | Data, profiles, models, fonts, fixtures, or generated code with separate terms |
| Maintenance | Release history, maintainers, and known support status |
| Security | Advisory process, parser exposure, fuzzing, and sandbox considerations |
| Alternatives | Reasonable options evaluated |
| Boundary | Adapter crate/module and unsafe/native containment |
| Distribution | Required notices, source obligations, relinking concerns, or platform conditions |
| Decision | Proposed, approved, conditional, rejected, or needs review |

Material technology decisions should also appear in the [technology register](technology-register.md).

## License direction

The repository does not yet have a selected project license. The tentative direction is Apache-2.0, subject to review before outside contributions or binary distribution.

Apache-2.0’s contributor patent terms apply only within their defined scope and do not grant rights under patents held by unrelated third parties.

UI-framework and application-distribution terms require explicit review. In particular, the selected Slint licensing option must be documented before distributing builds.

## Dependency categories

### Runtime libraries

Require full review, including transitive dependencies that affect distribution or attack surface.

### Build and development tools

Record their license and source. Distinguish tools that merely run during development from code or assets embedded into distributed artifacts.

### Test-only dependencies and fixtures

Review licenses and redistribution rights even when material is not shipped to end users. Private test use and public repository redistribution are different permissions.

### System libraries

Document supported versions, platform availability, linking model, and packaging assumptions.

### Data, profiles, and models

Review separately from the code that reads them. A library’s software license may not cover its database, profile collection, model weights, training data, or sample files.

## Automation plan

When the Rust workspace is created, add automated checks where practical:

- `cargo-deny` for license, advisory, source, and duplicate-dependency policy;
- `cargo-about` or an equivalent tool for third-party attribution generation;
- Dependabot or Renovate for controlled updates;
- GitHub dependency review where available for the repository’s plan and configuration;
- CI verification that required notices can be generated;
- checks that prohibit unreviewed Git or path dependencies in release builds.

Automation supports review but does not replace reading license terms or inspecting bundled material.

## Initial review record

| Component | Purpose | License | Decision | Notes/action |
|---|---|---|---|---|
| Slint | Desktop UI | Select among applicable upstream options | Proposed | Document the chosen option and distribution obligations before shipping builds |
| wgpu | GPU viewport and processing | Verify current package and transitive licenses | Proposed | Isolate renderer integration and review platform backends |
| SQLite and Rust adapter | Local catalog | Verify adapter; SQLite core is public domain | Proposed | Select adapter and bundled/system strategy |
| RAW decoder | RAW parsing and embedded previews | TBD | Needs review | Compare RawSpeed, LibRaw, and alternatives; review code and bundled data separately |
| Metadata library | EXIF/IPTC/XMP | TBD | Needs review | Compare Exiv2 and alternatives; prioritize malformed-input handling |
| Color-management library | ICC transforms | TBD | Needs review | Evaluate Little CMS and alternatives |
| Lens correction and database | Lens models and profile data | TBD | Needs review | Review implementation and data licensing separately |

## Updating dependencies

A dependency update should include:

- release and security notes for material changes;
- changed license or notice files;
- changes to bundled data or generated artifacts;
- relevant compatibility and performance tests;
- updated lockfiles and attribution output;
- review of newly introduced transitive dependencies.

## Removal and replacement

Design adapters so a dependency can be replaced when it becomes unmaintained, insecure, incompatible, or unsuitable. Remove unused dependencies promptly and update attribution and technology records accordingly.
