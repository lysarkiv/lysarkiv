## Agentic development rules

Each agent task should be small enough to describe with:

- exact scope
- affected crates
- inputs and outputs
- invariants
- acceptance tests
- benchmark expectations
- commands that must pass

Proposed repository rules:

1. UI packages may not decode or transform images.
2. Processing packages may not depend on Slint.
3. New processing behavior requires reference tests.
4. GPU stages require comparison with a CPU reference.
5. Every processing job must support cancellation or safe obsolescence.
6. Every result must carry its source image and edit revision.
7. Unsafe Rust is restricted to documented adapter boundaries.
8. Bug fixes require regression tests.
9. Performance-sensitive changes require benchmark evidence (`cargo xtask
   bench`, #29, compared with the committed baseline).
10. Dependencies and test fixtures require license and provenance review.
11. Desktop user actions are registered commands (#32); menus and keys
    dispatch through the registry, never directly.
12. Agents check UI work on the real app through the control channel
    (#30, `cargo xtask control-demo`), not OS screen capture or input.
