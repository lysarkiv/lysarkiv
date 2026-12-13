## Initial modularity versus plugins

The first implementation should use ordinary Rust crates linked into the application.

This provides:

- focused packages
- independent testing
- optional features
- multiple implementations
- clear ownership
- relatively simple debugging

Runtime-loaded third-party plugins should wait until the processing interfaces are stable. Possible future approaches include:

- versioned C ABI
- WebAssembly components
- isolated plugin processes using IPC
- a carefully selected ABI-stability framework

Designing for composition now is useful. Committing to an external plugin ABI now is premature.

### RAW decoder replacement policy

Project-owned RAW interfaces should permit replaceable decoder backends selected
at compile time. Candidates must be evaluated through shared fixture,
capability, performance, output-quality, malformed-input, provenance, and
licensing evidence. The initial application should ship one default engine
rather than a runtime decoder plugin system or multiple simultaneously active
engines. A second backend is justified as comparison or replacement evidence,
not as permanent breadth by default.

This keeps decoder ownership and legal/native boundaries replaceable without
premature ABI design, duplicated camera support, ambiguous output selection, or
the operational cost of maintaining several active engines.
