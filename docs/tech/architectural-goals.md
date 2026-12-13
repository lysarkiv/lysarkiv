## Architectural goals

- Keep UI code separate from image processing.
- Make transformations independently testable.
- Keep unsafe code and native-library calls behind narrow boundaries.
- Allow CPU reference and GPU implementations of important operations.
- Make processing jobs cancellable.
- Prevent stale render results from replacing newer results.
- Support future plugin-like composition without requiring a stable plugin ABI immediately.
