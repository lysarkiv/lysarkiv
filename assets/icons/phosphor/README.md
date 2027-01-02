# Phosphor Icons (Icons B, #264)

Icons from Phosphor Icons 2.1.1 by Helena Zhang and Tobias Fried, under the
MIT License (LICENSE). The desktop app draws them as icons B (#264), and the
style lab (apps/style-lab) shows them as its icon candidates (#260).

`crates/desktop-ui/build/icons.rs` turns each SVG into a Slint `Path` string, one
property of the generated `Icons` global per icon, in the `@icons` library.
The desktop app's build embeds only the icons its `.slint` files name
(`Icons.<name>`); the style lab's embeds them all. Two have no file: the
crop panel's `frame-landscape`, a 3:2 frame drawn in Regular's manner (a
16-unit stroke, outer corners rounded by 16) because `rectangle` is nearly
square, and `frame-portrait`, its quarter turn (mirrored across the
diagonal). Nothing generated is committed. The
Mac bundle carries LICENSE as `Contents/Resources/Licenses/Phosphor-MIT.txt`.

## Provenance

`@phosphor-icons/core` 2.1.1 from npm
(https://registry.npmjs.org/@phosphor-icons/core/-/core-2.1.1.tgz, sha256
`313332be6190b724da24107addd781799b48bf76b13963f24501112ffe1baadd`):

- `regular/` holds `assets/regular/<name>.svg`, unchanged.
- `fill/` holds `assets/fill/<name>-fill.svg`, unchanged.
- `light/` holds `assets/light/<name>-light.svg`, unchanged apart from the
  `-light` suffix dropped from the file name, so both weights share names.
- `LICENSE` is the package's `LICENSE`.

Regular (58): aperture, arrow-clockwise, arrow-counter-clockwise,
arrow-u-up-left, arrow-u-up-right, arrows-left-right, bookmark-simple,
caret-down, caret-left, caret-right, chart-bar, chart-line, check, circle,
circle-dashed, circle-half, columns, crop, crosshair-simple, dots-three,
drop, drop-half, export, eye, eye-slash, eyedropper, flag, flip-horizontal,
folder-simple, gear, globe, gradient, hard-drive, image, info, intersect,
laptop, link, lock-simple, lock-simple-open, magnifying-glass,
magnifying-glass-plus, minus, paint-brush, palette, plus, prohibit,
question, ruler, sim-card (Import's memory cards, #305), sliders-horizontal,
sparkle, squares-four, star, sun, thermometer-simple, tray-arrow-down and x.

Fill (3, the app's state marks): flag-fill, star-fill and x-circle-fill.

Light (32, the style lab's C card), the set chosen for #260: aperture,
arrow-clockwise, arrow-counter-clockwise, arrow-u-up-left, arrow-u-up-right,
caret-down, caret-right, chart-bar, chart-line, check, circle-half, columns,
crop, dots-three, drop-half, export, eyedropper, flag, flip-horizontal,
info, link, magnifying-glass-plus, palette, plus, ruler, sliders-horizontal,
sparkle, squares-four, star, sun, thermometer-simple and x.

A test (`ui_check::icon_checks`) keeps the folder to icons the app uses or
the lab shows.
