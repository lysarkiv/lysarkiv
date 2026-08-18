# Contributing

Thank you for considering a contribution to Photo Workflow Lab.

This project is currently exploratory. Contributions should favor clear provenance, focused scope, independent testing, and an original implementation over rapid feature breadth.

## Intellectual property and provenance

By contributing, you confirm that you have the right to submit the contribution and that it complies with [the IP and provenance policy](docs/legal/ip-and-provenance-policy.md).

In particular:

- Do not copy proprietary source code, profiles, presets, icons, text, documentation, screenshots, or other assets.
- Do not ask an agent to reproduce proprietary code, assets, or a distinctive interface.
- Identify the public specification, publication, original analysis, or appropriately licensed dependency behind nontrivial algorithms.
- Record the source and license of fixtures, sample images, profiles, generated files, and other imported material.
- Treat agent-generated code exactly like human-written code: review it, test it, and verify its provenance.
- Do not describe a contribution as “patent-free,” “patent-safe,” or legally cleared unless qualified counsel has approved that statement.
- Raise suspected patent or other sensitive legal concerns privately with the maintainers rather than publishing infringement conclusions or claim analysis in an issue.

## Dependencies

Before adding or substantially changing a dependency:

1. Explain why it is needed.
2. Record its package name, version or version policy, upstream project, and SPDX license expression.
3. Review its maintenance status, security posture, and compatibility with the project’s intended distribution model.
4. Prefer a narrow adapter around native, unsafe, or specialized dependencies.
5. Update the [dependency review record](docs/legal/dependency-policy.md) when appropriate.

Established software can improve provenance and reliability, but using it does not guarantee freedom from third-party patent claims.

## Technology register

Material image-processing, metadata, codec, profile, catalog, and rendering decisions should be entered in the [technology register](docs/legal/technology-register.md).

The register is an engineering and provenance record. It is not a legal opinion or a public patent claim chart.

## Developer Certificate of Origin

Contributions intended for inclusion should include a `Signed-off-by` trailer certifying the [Developer Certificate of Origin](https://developercertificate.org/):

```text
Signed-off-by: Your Name <your.email@example.com>
```

Use:

```bash
git commit --signoff
```

The sign-off states that you have the right to submit the contribution under the project’s applicable license and contribution terms. It is not a substitute for reviewing dependencies, assets, algorithms, and other provenance.

## Project license status

A repository license has not yet been selected. The current tentative direction is Apache-2.0, subject to review before accepting outside code contributions or distributing application builds.

Until a license is added, do not assume that repository content is licensed for reuse or redistribution.

## Contribution quality

Keep changes focused and include, as applicable:

- unit or integration tests;
- regression fixtures for bug fixes;
- CPU reference results for image transformations;
- CPU-versus-GPU comparison tolerances;
- benchmark evidence for performance-sensitive changes;
- license and provenance updates;
- documentation of unsafe-code invariants.

## Experimental and durable code

Work under `spikes/` exists to answer a named viability question quickly. It
may use narrow shortcuts when those shortcuts are documented and do not weaken
fixture provenance, dependency review, or safety.

Do not make production code depend on a spike. A component may move into
`crates/` only when its boundary is understood, its behavior is tested, and the
promotion is reviewed explicitly. Prefer rewriting a useful experiment behind
a deliberate API over preserving incidental spike structure.
