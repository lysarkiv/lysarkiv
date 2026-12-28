# Mock UI Spike

## Purpose

Build a polished but disposable UI prototype before committing to the complete application architecture.

The prototype was built as the `slint-ui` experiment, kept apart from the
durable crates. Its code has since been removed; this page is kept as a record
of the plan. See [Spike Strategy](spike-strategy.md).

The spike should test whether Slint can provide the visual quality, interaction model, and performance expected from a serious photography application.

It does not need to process RAW files correctly. Simulated rendering and ordinary image fixtures are acceptable.

## Questions to answer

1. Can the application look sleek and intentional rather than like a generic widget demo?
2. Can it handle dense desktop controls without feeling cluttered?
3. Can a large thumbnail grid remain smooth?
4. Do resizing, scrolling, keyboard focus, and shortcuts feel native?
5. Can a custom GPU-backed image viewport be integrated cleanly?
6. Can the UI be tested through screenshots and interaction automation?
7. Does the experience behave acceptably on macOS, Linux, and Windows?

## Proposed visual direction

The UI should be:

- image-first
- compact but not cramped
- dark by default, with a possible light theme
- low in visual noise
- restrained in its use of borders and shadows
- consistent in spacing, typography, and interaction states
- suitable for extended use in a dim editing environment

It should not attempt to reproduce the exact appearance of Lightroom, Aperture, or another existing application.

## Prototype layout

### Top bar

Potential contents:

- workspace or view selector
- search
- import action
- export action
- background-task status
- application menu and settings

### Left panel

Potential contents:

- folders
- albums or collections
- recent imports
- saved searches
- basic archive navigation

### Center area

Support at least two modes:

#### Library grid

- virtualized thumbnail grid
- selection states
- ratings and flags
- filename and basic metadata
- adjustable thumbnail size
- filtering and sorting
- multi-selection

#### Develop viewport

- large image surface
- zoom and pan
- fit and 100% views
- before/after comparison
- clipping indicators
- crop overlay
- visible preview-quality or rendering state

### Right panel

Potential sections:

- histogram
- profile
- white balance
- exposure and tone
- crop and geometry
- lens correction
- detail
- color
- edit history

Only a small subset needs to function during the spike.

### Bottom area

Possible filmstrip containing:

- neighboring images
- current selection
- rating state
- rendering or cache indicators

## Required interactions

The spike should demonstrate:

- panel resizing
- panel collapsing
- grid scrolling
- thumbnail-size adjustment
- keyboard selection
- rating and flag shortcuts
- switching between grid and develop views
- smooth zoom and pan
- interactive sliders
- immediate low-quality preview updates
- delayed higher-quality updates
- cancellation of obsolete simulated renders
- before/after comparison
- dark and light theme switching, if feasible

## Fake processing model

The first prototype can simulate development by applying inexpensive effects to JPEG fixtures:

- exposure
- contrast
- saturation
- temperature approximation
- crop
- rotation
- grayscale

Slider updates should exercise the intended scheduling behavior:

1. User moves a slider.
2. A low-resolution result appears immediately.
3. Previous pending work becomes obsolete.
4. A higher-quality result replaces it after a short delay.
5. An old result must never overwrite a newer edit.

## Representative states

Mock all of these states deliberately:

- empty archive
- importing
- indexing metadata
- generating thumbnails
- fully cached grid
- missing file
- unsupported image
- corrupted image
- loading preview
- rendering low-quality preview
- rendering final preview
- exporting
- recoverable background error

A polished application must look intentional during work and failure, not only when idle.

## Performance targets for the spike

These are provisional targets, not final product promises:

- 1,000 mock image records without UI degradation
- fluid scrolling through cached thumbnails
- selection feedback within one frame
- visible slider response within roughly 50 ms
- no UI blocking during simulated final rendering
- obsolete renders discarded reliably
- viewport zoom and pan near the display refresh rate
- application launch to usable mock library within roughly one second on development hardware

## Review checklist

Ask each reviewer:

- What do you think this application is for?
- Where would you click to import a folder?
- How would you reject or rate an image?
- How would you edit the selected image?
- Does anything feel visually noisy or unfinished?
- Which area receives too much or too little space?
- Does it feel like a native desktop tool?
- Which existing application does it remind you of, and why?
- What feels copied rather than merely familiar?
- Would you want to use this for an hour-long photo session?

## Exit criteria

Continue with Slint if:

- the prototype looks convincingly professional
- grid and viewport performance are acceptable
- input and focus behavior feel natural
- essential desktop interactions are achievable
- the custom viewport boundary remains narrow
- cross-platform problems appear manageable

If it falls short, preserve the Rust application and image-engine design while reevaluating only the frontend technology.
