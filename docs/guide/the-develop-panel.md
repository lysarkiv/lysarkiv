### The develop panel

The panel's header shows the photo's process version, with **Undo** and
**Redo**. Click a section heading to collapse or expand it: its rows grow
open or shrink shut, and its caret turns (at once with the system's
**Reduce Motion** on). The app remembers which are collapsed. The panel
scrolls when the window is short (on a 13" screen it scrolls for the
lower sections);
its scroll bar sits in a narrow gutter of its own at the right edge, so it
never covers a slider's value (the Crop & Straighten and Info panels do the
same). Scroll with the wheel or trackpad anywhere over the panel, drag the
bar, or click the gutter to jump.

**Arranging the panel.** Hold a section heading for a moment, then drag
it up or down to move the section; a line shows where it will go, and the
panel scrolls when you drag near its top or bottom. A quick click still
only collapses or expands it, so a slip while editing never moves a
section. Right-click a heading (or the panel itself) for a list of the
sections: click one to show or hide it, or choose **Reset Panel Layout**
to show them all in their usual order. **Histogram** is first in the
checklist. You can hide it, but you can't move it: it stays above the
scrolling controls when shown. Only the panel changes: the
order the settings apply in and the photo stay the same, and hiding an
adjustment section does not turn it off. When a hidden section has changes on the
photo, a note above the scrolling controls names it. The layout is kept
app-wide, in the preferences.

**Comparing with a section off.** Click the switch at the right end of an
adjustment heading to see the photo as if that section were at its
defaults. The heading and controls dim, but keep their values. Click
again to bring back the effect, or use **Undo**. The setting is saved per
photo, travels with that section when you copy, paste or sync settings,
and applies to previews and exports. Turning off **Colour** also turns
off its **Mixer**; **Transform** does not remove your crop.

**Sliders.** Drag a slider and release it: the photo updates while you
drag, and the release is one undo step. Hold **Shift** to move the value
about ten times more slowly. You can press or release Shift mid-drag
without the value jumping. Double-click a slider or its label to reset
it. The knob grows under the pointer; a light fill runs from the
default's tick to the knob, and the value turns
brighter once it differs from the default. Temp, Tint and the
hue sliders show their colours on the track instead. **Cmd-Z** and **Shift-Cmd-Z** (or **Edit ▸ Undo** and
**Redo**) undo and redo; each photo keeps its own history, saved in the
archive, so it survives a relaunch.

| Section | Controls |
|---|---|
| **Histogram** | Colour, Luminance or RGB Parade for the visible photo, live while you drag. See [histogram and clipping](histogram-and-clipping.md#histogram-and-clipping). |
| **Presets** | Your presets by group: preview, apply, Amount. See [Presets](presets.md#presets). |
| **White Balance** | A menu (**As Shot**, **Auto**, Daylight, Cloudy, Shade, Tungsten, Fluorescent, Flash, **Custom**), **Temp** and **Tint**. **Pick** (or **W**) and click something neutral in the photo to balance on it; **Esc** cancels. While picking, hold **Option** (Alt) to see the whole photo with the white balance under the pointer; Temp and Tint show those values, dimmed. Let go to go back, or click to keep it. |
| **Light** | **Exposure** (−5 to +5 EV), **Contrast**, **Highlights**, **Shadows**, **Whites**, **Blacks** |
| **Colour** | **Vibrance**, **Saturation**, and the **Mixer** disclosure: the [Colour Mixer](#colour-mixer-and-calibration) (Hue, Saturation and Luminance for eight colour bands). |
| **Black & White** | The **Black & White** button (or **Photo ▸ Black & White**) converts the photo; a filter menu (Neutral, Red, Orange, Yellow, Green, Blue) sets the mix, and the eight colour sliders fine-tune it. |
| **LUT** | Applies a `.cube` 3D LUT as a look (collapsed until opened). See [LUTs](luts.md#luts). |
| **Film** | Chooses a film stock and paper or scan, using installed film packs. See [Film](film.md#film). |
| **Sharpening** | **Amount**, **Radius**, **Detail**, **Masking**. From process 11, photos shot above ISO 100 are masked by themselves so that flat areas' noise is not sharpened (the mask preview shows it even at Masking 0); Masking can ask for more. |
| **Noise Reduction** | **Luminance**: **Amount**, **Detail**, **Contrast**; and **Colour**: **Amount**, **Detail**, **Smoothness**, each under its own small heading (process 17; collapsed at first, the heading names what is changed, such as "Luminance 40 · Colour 60"). See **Noise reduction** below. |
| **Presence** | **Texture** (medium-scale detail: positive brings it out, negative smooths it, e.g. skin) and **Clarity** (large-scale midtone contrast without halos at strong edges). Its **Detail** disclosure adds Texture's **Threshold** and Clarity's **Size**. |
| **Transform** | **Vertical** and **Horizontal** perspective (collapsed at first). Guided perspective is in the [crop tool](crop-and-straighten.md#crop--straighten). |
| **Lens** | Corrects the lens (collapsed at first; the heading says what is changed, such as "Distortion −12 · Vignetting +60 · Defringe Purple 5"). Four groups, one under the other: **Profile corrections** (on by default) applies the lens corrections embedded in Fujifilm RAFs: the distortion (process 7 and later) and, from process 12, the red and blue colour fringes along edges towards the corners (lateral chromatic aberration). For the Nikon Z 50 it applies the distortion correction the camera records in the NEF (process 7 and later); other Nikon bodies have none yet. It is greyed out, with a tooltip saying why, when the file has no profile or the photo needs a newer process; **Distortion** corrects distortion by hand; **Vignetting Correction** removes the lens's own vignetting by hand (process 10); **Defringe** removes the purple and green fringes fast lenses leave along high-contrast edges (process 6). Click **Vignetting Correction** to show its **Amount**, **Midpoint**, **Hardness**, **Roundness** and the centre's **X** and **Y**; closed, it shows the amount when it is set. Click **Defringe** to show **Purple** (its amount) with its **Hue Min** and **Hue Max**, then **Green** with its own two; closed, it shows the amounts that are set, such as "Purple 5, Green 2". See [vignettes](#vignettes) and [defringe](#defringe). |
| **Effects** | The **Post-Crop Vignette**, a creative vignette: **Amount** (negative darkens), with **Style**, **Midpoint**, **Roundness**, **Feather** and **Highlights** behind its **Detail** toggle; and **Grain**, film grain: **Amount**, **Size** and **Roughness** under its own sub-heading (both collapsed at first). A collapsed heading says when a vignette or grain is on. See [vignettes](#vignettes) and **Grain** below. |
| **Tone Curve** | The parametric curve (**Highlights**, **Lights**, **Darks**, **Shadows** and three splits) and point curves for RGB, red, green and blue, as in Lightroom (collapsed at first, below Effects; the heading names the edited curves). See [Tone Curve](tone-curve.md#tone-curve). |
| **Colour Grading** | Tints the shadows, midtones and highlights, as Lightroom's Colour Grading and split toning: a row of **Shadows**, **Midtones**, **Highlights** and **Global** buttons chooses the range whose **Hue**, **Saturation** and **Luminance** show, then **Blending** and **Balance** (collapsed at first; the heading names the tinted ranges, such as "Shadows, Highlights"). See [Colour Grading](colour-grading.md#colour-grading). |
| **Calibration** | **Shadows** ▸ **Tint**, then the **Red**, **Green** and **Blue Primary** ▸ **Hue** and **Saturation** (collapsed at first; the heading says which are changed, such as "Shadows, Blue"). See [Calibration](#colour-mixer-and-calibration). |
| **Profile** | The camera profile the photo's colour starts from, such as Adobe Standard (last, collapsed at first; the heading names the profile). See [Camera profiles](camera-profiles.md#camera-profiles). |

<a name="colour-mixer-and-calibration"></a>

**Colour Mixer and Calibration.** These match looks made with HSL and
calibration sliders, such as Lightroom or VSCO presets.

- **Colour ▸ Mixer** opens the mixer. Its row of eight swatches (Red,
  Orange, Yellow, Green, Aqua, Blue, Purple, Magenta) chooses a band and
  shows its **Hue**, **Saturation** and **Luminance**; a dot under a
  swatch means that band is changed. **H**, **S** and **L** at the end of
  the row show one slider for every band instead, such as every band's
  Saturation. The mixer remembers the view while the app runs.
- **Hue** turns a band's colours towards its neighbour (+ towards the
  next band round the wheel, so Red goes towards Orange, − towards the
  previous). **Saturation** makes them more or less colourful (−100 is
  grey); a boost stops short of clipping, so colours never change hue
  however far it goes. **Luminance** makes them lighter or darker (up to
  1.5 stops) without changing their hue; it hardly affects nearly grey
  pixels, so it does not darken a white sky or lift shadows.
- The bands overlap smoothly, so a gradient (a sky, skin, a sunset)
  never shows a break where one band hands over to the next.
- The **target tool** (the crosshair button at the end of the swatch
  row) changes the colours you drag on: press on a colour in the photo
  and drag up to raise, down to lower, the bands under the pointer, in
  proportion to how much of each band it is. It works on the channel
  last shown with H, S or L (Saturation at first) and switches the mixer
  to that view; click it again, choose a swatch or press **Esc** to end.
  A drag is one undo step, named like "Saturation (Target)".
- The mixer does nothing while the photo is black & white (the
  **Black & White** sliders mix its greys instead); its settings are
  kept for when it is colour again.
- **Calibration** (its own section, last, after the Tone Curve) shifts the camera's
  primaries for the whole picture: each **Primary**'s **Hue** turns the
  colours made of that primary (Red Primary + makes reds more orange and
  skin warmer, Blue Primary − makes blues more cyan), and its
  **Saturation** makes them more or less colourful. **Shadows ▸ Tint**
  adds magenta (+) or green (−) to the shadows only. Calibration keeps
  each pixel's brightness, keeps greys grey, and works with black &
  white too (it changes the colours the greys are mixed from).

With every slider at 0 the photo is exactly as before. `pwl render
--set color_mixer.blue_saturation=-20` and `calibration.*` set them from
the command line.

**Previews while dragging.** Dragging any slider renders the photo live.
Hold **Option** while dragging a Sharpening, Presence, Luminance noise
reduction, Vignetting Correction or Post-Crop Vignette slider to see it in
greys instead: Sharpening's **Masking** shows the edge mask (white is
sharpened), the other Sharpening and Presence sliders the detail they add
around mid grey, the Luminance sliders what is smoothed (white is smoothed
most), Vignetting Correction its falloff and the Post-Crop Vignette its
mask.
The preview shows only while Option is held, so pressing or letting go of
it mid-drag switches between the preview and the photo. You can hold
**Shift** and **Option** together for fine control with the preview.
Hovering such a slider for a moment says so. **View ▸ Show Sharpening Mask** keeps the
mask on. Previews are never exported.

<a name="noise-reduction"></a>

**Noise reduction.** **Noise Reduction**, below Presence, smooths the
grain and colour speckle of high-ISO photos. It uses classical filters,
no AI, and knows how noisy each ISO is, so the same setting suits a
photo at ISO 400 and one at 12800.

- **Luminance** smooths grain in brightness (0 is off). **Luminance
  Detail** keeps more fine detail when raised and smooths more when
  lowered. **Luminance Contrast** puts back contrast on clear edges.
- **Colour** removes colour speckle. Its default, 25, is the automatic
  colour noise reduction every photo has always had; 0 turns it off and
  higher values average colour more widely. **Colour Detail** keeps
  colour edges sharper when raised. **Colour Smoothness** evens out
  larger, slow colour blotches.

The controls need process 17. On a photo with an older process they are
greyed out, and the photo keeps its look until you choose **Photo ▸
Update to Current Process**. At their defaults process 17 looks exactly
like process 16. Lightroom's noise reduction settings and presets import
onto these sliders, marked as approximated, since the math is our own.
`pwl render --set detail.noise_luminance=40` sets them from the command
line.

<a name="vignettes"></a>

**Vignettes.** There are two, and they do different jobs. Hover either
heading for a reminder.

- **Lens ▸ Vignetting Correction** fixes the lens: it brightens the
  corners the lens darkened, over the whole uncropped frame, before
  exposure, on top of any profile in the RAF. +100 lifts the corners 2 EV,
  +200 lifts them 4 EV and +400 lifts them 8 EV, for fast or adapted
  lenses that vignette strongly; negative values darken them (for a
  profile that over-corrects). Midpoint, Hardness, Roundness and the
  centre shape it. It does not move with a crop: the corners it fixes are
  the lens's. So a photo cropped to 1:1 gets less at its own corners
  (about 60–70 % of those stops at Midpoint 50); use a higher amount, or
  a higher Midpoint for a lens that darkens only near the edge.
- **Effects ▸ Post-Crop Vignette** is a creative effect: it darkens or
  lightens the edges of the cropped picture and follows the crop. Its
  default **Style**, **Exposure**, changes the edges' exposure in the scene
  (±2 EV at ±100, ±4 EV at ±200) before the Light sliders, the curve and
  the LUT, so the edges keep their tones: brightened edges roll off below
  white instead of clipping, and **Highlights** keeps bright skies from
  darkening (and makes the brightening roll off harder). **Paint**, the
  vignette of earlier versions, paints the finished picture darker or
  towards white; beyond ±100 the black or white reaches further into the
  picture. Photos that already had a vignette keep it, so they look as
  before.

Both amounts run from −200 to +200; values within ±100 look exactly as
they did when the sliders stopped at 100.

**Grain.** **Effects ▸ Grain** adds film grain, with Lightroom's three
sliders: **Amount** (0 is off), **Size** (default 25) and **Roughness**
(default 50: lower is smoother and more even, higher clumpier). It is
grain in brightness only, strongest in the mid-tones and fading towards
black and white, laid on the finished picture after the tone and colour
sliders, the curve, the LUT and the vignette, so they do not change its
look. The grain belongs to the photo: the same photo always gets the same
grain, at 100 % it is exactly the grain the export has, and it does not
crawl when you pan or zoom, with perspective and lens corrections too. At Fit, in thumbnails and in a smaller export
it is the same grain seen from further away, finer and softer, as a print
of a grainy negative looks when you step back. Click **Grain** to open or
close its sliders; closed, it shows the Amount. A Lightroom preset's
grain imports onto these sliders, and a preset's grain fades with its
Amount. `pwl render --grain 35,25,50` (Amount, Size, Roughness) sets it
from the command line.

<a name="defringe"></a>

**Defringe.** A fast lens wide open often leaves a purple or green rim
along the edges of bright things: branches against a bright sky, specular
highlights on metal or water, backlit hair. This is axial (longitudinal)
chromatic aberration; it is not the red/blue shift towards the corners
that **Profile corrections** already removes, and no lens profile covers
it. **Lens ▸ Defringe** finds pixels of the fringe colour right next to a
strong brightness edge and gives them the colour of the neutral pixels
around them, keeping their brightness.

- **Purple** and **Green** (the amounts, 0 to 20, off at 0) set how
  strongly, and how wide a band (up to a few pixels), each colour is
  removed. Start around 5 and raise it until the rim is gone at 100 %
  zoom.
- **Hue Min** and **Hue Max** under each (degrees round the colour
  wheel) choose which colours count as the fringe: purple 250°–320° and
  green 90°–150° by default. Narrow a range if Defringe also greys
  something it should not; widen it if part of the fringe stays. A range
  whose **Max** is below its **Min** wraps round through red (330° to
  20° covers magenta and red).
- Only colour next to an edge is touched, and an area that is mostly of
  the fringe colour (a purple flower, a green leaf against the sky) is
  protected, its edges included, so genuinely purple or green things
  keep their colour. A rim clearly more colourful than the faintly
  purple thing it sits on still counts as a fringe. A fringe as wide as
  the band can look like an object: raise the amount to widen the band.
  The protection is also why a very wide hue range does little: when
  almost every colour counts as fringe, almost everything looks like a
  coloured object.

Defringe needs process 6 or later; before that its group says "Needs
process 6". It changes the photo only where it finds fringes, and at 0
the photo is exactly as before. There is no eyedropper yet: set the hue
ranges with the sliders.

**Process versions.** A photo is rendered by the process version it was
edited under, so an improvement to the rendering never changes an edited
photo by itself. A photo from an older process shows "Process 2 of 13" in
the panel header. Sections with controls it can't use show "Needs process N"
below their names, with an **Update** button at the first such section.
Hover over a shortened summary or notice to read the full text.
**Photo ▸ Update to Current Process** (or that button) shows the photo
before and after the update, with a list of what changes. If you select
several photos in the Library, the dialog shows a count instead. Choose
**Update** to keep every adjustment and move to the current process in
one undo step, or **Cancel** to leave everything as it was. See
[Process versions](../tech/process-versions.md#process-versions) and
[Look stability](../tech/process-versions.md#look-stability-199).
