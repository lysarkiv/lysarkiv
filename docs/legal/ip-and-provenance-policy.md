# Intellectual Property and Provenance Policy

## Purpose

Lysarkiv is intended to be an independent, original photo-management and nondestructive image-development application.

This policy establishes practical engineering hygiene for code, algorithms, dependencies, assets, profiles, fixtures, generated material, and agent-assisted contributions. It is not legal advice, a freedom-to-operate opinion, or a guarantee that the project does not implicate third-party rights.

## Core rules

1. Use original work, public specifications, published research, or appropriately licensed material.
2. Do not copy proprietary source code, presets, profiles, icons, text, documentation, screenshots, test data, or other assets.
3. Do not reproduce another product’s distinctive visual design, branding, or exact screen layout.
4. Product names such as Adobe Lightroom and Apple Aperture may be used only for truthful, secondary reference and never as the project, package, domain, or product name.
5. Record meaningful technical and content provenance as the work is introduced.
6. Apply the same review standard to agent-generated and human-written work.
7. Escalate uncertainty instead of making unsupported legal conclusions.

## Algorithm and implementation provenance

For each material image-processing, codec, metadata, profile, archive, or rendering component, identify at least one appropriate basis:

- a public standard or specification;
- a published paper, book, or technical article;
- a documented and appropriately licensed dependency;
- an original design documented by the contributor;
- broadly established mathematical or engineering practice.

Record the decision in the [technology register](technology-register.md) when the component is significant, specialized, externally sourced, or likely to warrant later review.

References should be specific enough for another contributor to understand the implementation’s origin. A statement such as “works like Product X” is not sufficient provenance.

## Established implementations

Prefer mature, documented, appropriately licensed implementations for specialized codecs, metadata parsing, color management, camera and lens data, and other complex formats when doing so is technically suitable.

Selection should consider:

- clear copyright and license information;
- identifiable upstream maintainers;
- release and maintenance history;
- tests, fuzzing, and security practices;
- documented behavior or public specifications;
- compatibility with the project’s intended license and distribution model;
- the ability to isolate native or unsafe behavior behind a narrow adapter.

Using an established dependency improves traceability but does not by itself grant rights under unrelated third-party patents.

## Assets, profiles, and fixtures

Every externally sourced asset should have recorded provenance and redistribution terms. This includes:

- sample photographs and RAW files;
- ICC, DCP, camera, development, and lens profiles;
- icons, fonts, illustrations, and screenshots;
- presets and sidecar examples;
- benchmark corpora and malformed-input fixtures;
- generated or converted variants of third-party material.

When redistribution rights are uncertain, store only acquisition instructions, checksums, or local fixture metadata rather than committing the material.

Do not redistribute proprietary application profiles, presets, UI assets, or documentation merely because they are available on an installed system or public website.

## Agent-assisted development

Agent-generated output must be treated as untrusted proposed work until reviewed.

Contributors must:

- avoid prompts that request copying or close recreation of proprietary implementations or assets;
- inspect generated code for suspicious attribution, comments, identifiers, or unexpectedly specific implementation details;
- verify dependencies and citations suggested by an agent;
- ensure tests do not merely encode the same unsupported assumption as the implementation;
- record the actual technical sources used for material algorithms;
- apply normal security, quality, and licensing review.

An agent’s statement that material is open source, public domain, patent-free, compatible, or safe to use is not evidence by itself.

## Patent-related handling

This repository does not attempt to provide a public patent clearance process.

Contributors should:

- describe technology neutrally and accurately;
- record public technical sources and implementation choices;
- avoid asserting that a feature is “patent-free,” “patent-safe,” or cleared;
- privately notify maintainers if they become aware of a potentially relevant patent concern;
- avoid publishing claim charts, infringement conclusions, legal opinions, or speculative accusations in issues and pull requests;
- cooperate with targeted review or design changes if maintainers escalate a concern.

Higher-risk or commercially important features may require qualified counsel to conduct a targeted freedom-to-operate review before release.

## Dependencies and contribution terms

Dependencies must follow the [dependency policy](dependency-policy.md).

Commits to the project carry a `Signed-off-by` trailer (`git commit --signoff`)
certifying the [Developer Certificate of Origin](https://developercertificate.org/).
Project code is licensed under [GPL-3.0-or-later](../../LICENSE). GPL-3.0
section 11 includes a patent license for contributors' essential patent
claims as defined there. It does not grant rights under patents held by
unrelated third parties.

## Review checkpoints

Revisit provenance and IP review when:

- changing the project license;
- accepting outside code contributions;
- adding a specialized codec, reconstruction, denoising, masking, object-removal, HDR, panorama, or machine-learning feature;
- adding third-party camera, development, or lens-profile data;
- changing the plugin or extension model;
- preparing a public alpha or binary distribution;
- introducing monetization or commercial support;
- entering a new distribution jurisdiction.

## Reporting concerns

Raise ordinary provenance gaps in the relevant pull request. Raise sensitive patent, trade-secret, or infringement concerns privately with the repository owner or designated maintainers.

Do not include confidential legal advice or privileged communications in repository files, issues, discussions, agent logs, or pull requests.
