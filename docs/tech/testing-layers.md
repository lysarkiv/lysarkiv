## Testing layers

- unit tests for individual transformations
- property tests for mathematical invariants
- golden-image tests for complete pipeline cases
- CPU-versus-GPU comparisons
- malformed-input fuzzing
- catalog migration tests
- cache correctness tests
- scheduling and cancellation tests
- screenshot-based UI tests (headless Slint tests, and in-process screenshots of
  the real app through the control channel)
- cross-platform integration tests
- performance regression benchmarks (`cargo xtask bench`, outside `cargo test`)

The test corpus and reference behavior should become the durable specification for agent-written implementation work.
