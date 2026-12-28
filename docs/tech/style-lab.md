## The style lab (#260)

The Develop UI overhaul (#158) chooses its component styles from a
gallery. The owner picks each from screenshots. `apps/style-lab` (binary
`lysarkiv-style-lab`, run through `cargo xtask style-lab`) draws candidate
variants A, B and C side by side, A always being today's look:

- font;
- sliders;
- buttons;
- focus;
- icons;
- section rhythm;
- the std widgets in Black & White's row;
- motion.

It draws them with Slint from the app's own `theme.slint`, with real
labels, ranges, defaults and value formats from the control registry
(`develop_settings::CONTROLS`) and a typical edit's values (Exposure +0.35,
Temp 5600 K, …).

- **The app's components, untouched.** The lab imported the app's
  components of the time for the A columns, and draws its candidates in
  components of its own (`LabSlider`, `LabButton`, `LabSwitch`,
  `LabSectionHeading`). It never changes the app's UI. Its tokens are
  `Palette.lab-*` and `Metrics.lab-*` properties, plus a `Motion` global of
  easings, in `theme.slint`, which the app does not read until a variant
  is rolled out (the rollout renames them to roles; see *The component
  family*). So the theme stays the one place colours live. Once a variant
  is rolled out, its card draws the app's own component, so the lab and
  the app cannot drift.
- **Export.** By default the lab:
  - measures the motion variants;
  - exports every page in Graphite and Warm at the 13" (1440×891) and 27"
    (2560×1440) window sizes, at 2× as on a Retina screen, with a contact
    sheet per theme and size;
  - records the motion variants as mp4.

  Everything goes into `target/style-lab`. The PNGs come from Slint's
  software renderer on a mock clock, headless, as the desktop app's UI
  checks are drawn. `--run` opens the same pages as a live window on the
  app's renderer (femtovg on wgpu, `slint_render_bridge::select_wgpu_backend`):
  - keys 1–8 choose a page;
  - T switches the theme;
  - S saves the window's frame, the GPU renderer's, as `live-<page>.png`.

  Every control on every page works there.
- **Every state.** Each candidate is shown in each state that applies to
  it: default, changed, hover, pressed, focused, disabled, on. The lab
  components take `show-hover`, `show-pressed` and `show-focus` inputs to
  force a state for the screenshots. Today's buttons have no such inputs,
  so they show at rest, checked and disabled only.
- **Feel.** Motion is a variant axis like the others: A instant (today), B
  quick eases, C smooth (B with a smoothed knob). The Motion page holds
  presets and switches for each part. In the lab, a variant can add:
  - Shift fine adjustment: a tenth of the speed, re-anchored when Shift
    changes, so the knob never jumps;
  - two-finger scroll-to-adjust over the slider or over its value, with a
    400 ms latch while the panel itself scrolls;
  - keyboard-only focus rings, which appear after Tab or an arrow key,
    never on a click.

  `lysarkiv-style-lab measure` drives a headless Develop bench (`LabBench`) at
  120 Hz. It drags Exposure in two sweeps over 40 % of its track and back
  in a second, then collapses and expands Colour. It records:
  - the CPU time to dispatch each move and repaint what changed;
  - how far, and how long, the knob trails the pointer;
  - how soon it rests after the pointer stops;
  - how long a section takes to settle.

  The results go to `feel.md` and `feel.json` and onto the Motion page.
  They compare the variants with one another; they are not the GPU
  renderer's frame times. `record` scripts the same bench at 60 fps and
  pipes it to ffmpeg (`LYSARKIV_FFMPEG` overrides the path) as one mp4 per
  variant: a drag, a Shift-drag, scroll over the slider and over its value,
  and Colour collapsed and expanded, with the pointer drawn in.
- **Assets.** Inter 4.1 (OFL-1.1) is in `assets/fonts/inter`. Beside it is
  "Inter Num", a copy with Inter's tabular figures mapped in, because Slint
  cannot switch on OpenType features. 32 Phosphor 2.1.1 icons (MIT) are in
  `assets/icons/phosphor`, regular and light. The lab's build script turns
  each SVG into a Slint `Path`. Both READMEs record provenance and checksums.
  The desktop app has embedded the fonts and, with more icons, the Phosphor
  set since #264.

Findings for the rollout:

- **`animate` cannot smooth a drag.** An animated binding restarts from
  where it stands whenever its value changes. While a drag changes it every
  frame, it never moves: a smoothed knob animated that way stays put until
  the pointer stops (measured: 48 px behind at the end of a sweep). The lab
  steps the knob with a `Timer` instead, an exponential follower with a
  50 ms time constant (`Metrics.lab-motion-knob`, stepped every
  `lab-motion-knob-step`). It trails a 192 px/s drag by about 7 px (34 ms)
  and rests about 150 ms after the pointer stops.
- **Flickable keeps trackpad scrolls.** For a two-finger gesture,
  Flickable intercepts the scroll before its children see it. A slider
  inside the panel's Flickable can therefore never adjust on scroll. The
  lab's panel scrolls in a scroller of its own, `LabScroller`: sliders take
  the scroll they want, and the rest bubbles to the panel. Scroll-to-adjust
  in the app needs the same.
- **An `animate` duration must not read a local property.** Slint 1.17's
  compiler panicked (`remove_unused.rs`) when such a duration's animated
  property folded to a constant, as a disabled button's background does.
  Not rechecked on 1.19.1, so durations still read `LabState` globals only.
- **The software renderer does not rotate or scale.** `transform-rotation`
  on a Path (a turning caret) is ignored, so the lab's caret cross-fades
  from down to right instead. Soft buttons' (C) slight shrink under a press
  shows only in the live lab.
- **Wider figures need a wider value column.** Inter's figures are wider
  than Helvetica's: "+0.35 EV" needs a 60 px value column at 12 px and
  66 px at 13 px, where today's column is 50 px.
- **The std widgets ignore the theme.** Their Fluent accent is an `out`
  property, so the theme cannot reach it. Only the colour scheme can be set.
