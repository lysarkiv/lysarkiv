# Phosphor Icons (style lab candidate, #260)

32 icons from Phosphor Icons 2.1.1 by Helena Zhang and Tobias Fried, under
the MIT License (LICENSE). Only the style lab (apps/style-lab) uses them.
Its build script turns each SVG into a Slint `Path` (one string property per
icon). The desktop app does not load them until an icon variant is chosen
(#158).

## Provenance

`@phosphor-icons/core` 2.1.1 from npm
(https://registry.npmjs.org/@phosphor-icons/core/-/core-2.1.1.tgz, sha256
`313332be6190b724da24107addd781799b48bf76b13963f24501112ffe1baadd`):

- `regular/` holds `assets/regular/<name>.svg`, unchanged.
- `light/` holds `assets/light/<name>-light.svg`, unchanged apart from the
  `-light` suffix dropped from the file name, so both weights share names.
- `LICENSE` is the package's `LICENSE`.

The set: aperture, arrow-clockwise, arrow-counter-clockwise,
arrow-u-up-left, arrow-u-up-right, caret-down, caret-right, chart-bar,
chart-line, check, circle-half, columns, crop, dots-three, drop-half, export,
eyedropper, flag, flip-horizontal, info, link, magnifying-glass-plus,
palette, plus, ruler, sliders-horizontal, sparkle, squares-four, star, sun,
thermometer-simple and x.
