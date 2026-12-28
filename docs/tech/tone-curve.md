### Tone Curve (#248)

> Historical note: this page refers to the former `pwl` tool, removed in #503.

Lightroom's Tone Curve, so a Lightroom or VSCO preset's curves can be typed
in as they are: a parametric curve (four region amounts and three splits),
a master point curve ("RGB") and a point curve per channel.
`image_domain::curves` is the model and `develop_settings::tone_curve` the
section; the desktop editor is `apps/desktop/src/tone_curve.rs` with
`ui/tone-curve.slint`.

**Where it applies.** On the finished, encoded display pixel (sRGB code
values in 0…1): after the base tone curve, the sRGB encoding and the LUT
(#81), before the post-crop vignette's Paint style and the mask overlay.
That is what the histogram shows, so a point drawn over the histogram
moves exactly those tones, as in Lightroom, and Lightroom's numbers (0–255
code values) mean the same here. Per channel `c` the composition is
`channel_c(point(parametric(v)))`. The master curve applies to each
channel alike, not hue-preserving, as Lightroom's point curve does: an S
curve adds saturation, and a matched preset needs that.

**Shapes.** The parametric curve is a monotone cubic (Fritsch–Carlson with
Brodlie's weighted harmonic mean) through black, one knot at the centre of
each region and white; a region's amount moves its knot by up to half the
region's width, so at ±100 it reaches the region's edge and no amount can
invert tones. This is our own construction, matched to Lightroom by eye
and by the measurements below, not a copy of Adobe's. Point curves are
natural cubic splines through 2…16 points, flat beyond the end points and
clamped to 0…1.

**Rendering.** The splines are never evaluated per pixel:
`ToneCurves::table` samples the composed curve of each channel (and the
master composite, for the editor) at 257 evenly spaced inputs, and
`CurveTable::apply` interpolates linearly. The GPU gets the same table in
the frame uniform (`tone_curves` in `tiled.wgsl`, 257 × 4 floats) and the
CPU twin (`viewport_renderer::reference::display_rgb`, so `render-core`'s
export and `pwl render`) applies the same samples; `tiled_gpu.rs` holds
the two within one code value. The table is per pixel, so it is in the
final stage key only: a curve change re-runs the final pass, never
source, linear, spatial or spots (`develop_view.rs` and the control demo
count the runs). Curves at their identity are skipped altogether, so a
photo without a curve renders byte for byte as before under every
process: there is no process bump, only schema 19.

**Settings and commands.** The four amounts are registry controls
(`tone_curve.highlights`, `.lights`, `.darks`, `.shadows`; keyboard step
5), so `develop.set`, sliders, presets and Copy Settings treat them like
any control; the splits and points are the section's structured values.
`develop.tone_curve.points {channel, points}` sets a point curve
(`"X:Y,X:Y,…"` with 2 to 16 points, or `"off"`; more are refused rather
than cut), `develop.tone_curve.splits {shadows?,
midtones?, highlights?}` the splits, `develop.tone_curve.reset
{channel?}` one curve or all, `develop.tone_curve.channel {channel}` the
editor's tab, and `develop.tone_curve.target {armed?}` /
`.target_cancel` the target tool; each edit is one undo step. `ui.inspect`
reports `tone_curve: {channel, targeting, edited, summary, splits,
points, shown_points, active, marker}`. `pwl render --curve
rgb=0:0,34:40,255:255 --curve red=… --curve-splits 20,42,72 --set
tone_curve.shadows=-16` renders one.

**Editor.** A channel row (Parametric, RGB, R, G, B and the target
button), the plot (150 px) over the dimmed histogram and, under the
parametric curve, the split handles and its four slider rows. Rust keeps
the curves and turns presses (in curve units, with the grab tolerance) into
previews and one commit per gesture. The section is last in the panel and
collapsed by default: its heading costs a row, and above Effects it would
push Effects' heading below a 13" screen's filmstrip with the histogram
collapsed.

**Target adjustment.** `DevelopSession::pick_tone` reads the display
values entering the curve over the white balance eyedropper's patch
(about four screen pixels across): the developed patch's mean through
white balance, the matrix, exposure, the tone controls, the base curve
and the LUT; spatial and local edits are left out, so it is the area's
tone rather than one pixel's. The
tool takes the region (parametric) or point (within 4 units; otherwise one
is added on the curve) where that tone enters the shown curve: the
Rec. 709 luma of the encoded values for the parametric curve, the luma
after the parametric curve for RGB, and the channel's own value after the
parametric and RGB curves for R, G and B. A vertical drag moves it by half
a curve unit per physical pixel; the input stays fixed, and a point stays
within the plot (dragging a point off is the plot's way to remove it, not
the tool's). Lightroom's shortcut for it needs Alt, so it has none here
(Danish keyboard); Esc ends it and it and the white balance eyedropper end
each other.

**Measured against Lightroom.** Two local RAFs with a third-party preset's
curves, rendered by `pwl render` and compared with Lightroom's own
previews: the curve takes most of the way. With the local Basic values too,
DSCF1659's mean CIEDE2000 falls from 10.5 without the curve to 8.2 with
it (6.5 with exposure matched), and DSCF1577's histogram intersection
rises from 0.80 to 0.90 at matched exposure. The gap left is the HSL and
calibration of #249, the Adobe Standard profile and how Lightroom's Basic
sliders differ from ours. The images are private.
