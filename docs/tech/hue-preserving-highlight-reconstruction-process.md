### Hue-preserving highlight reconstruction, process 13 (#213)

On Thomas's DSCF1753 (GFX 50R) lowering Exposure and Highlights turned a
band of bright blue sky cyan, globally and with masks alike. Bisected by
stage on the 1:1 render (Exposure 0/−1/−2 × Highlights 0/−50/−100, hue as
the saturation-weighted mean over the band and over the clear sky above):

| Stage | Band | Clear sky |
|---|---|---|
| Scaled camera RGB (white level 1) | r 0.38, **g 1.00 (clipped)**, b 0.94 | r 0.31, g 0.85, b 0.79 |
| White balance (as shot 1.75, 1, 1.64) | 0.66, 1.00, 1.54 → 220° | 212° |
| Highlight reconstruction, process 2 | **0.66, 1.54, 1.54 → 172°** | unchanged |
| Camera matrix to linear sRGB (rows sum to 1), DR baseline (DR 100 %: none) | hue kept | hue kept |
| Exposure, Highlights (gains on the pixel), base curve (hue-preserving max/min map) | 172–177° | 211–217° |

So the cause is process 2's reconstruction (#54), before the camera
matrix: it blends every channel in the roll-off (0.9–0.99 of the white
level) towards the pixel's brightest white-balanced channel, which is right
when all three clip (neutral, not magenta) but here lifts a clipped green
all the way to an *unclipped* blue: camera cyan. The base curve's shoulder
desaturates the near-white band at Exposure 0, which is why it showed only
when Exposure or Highlights pulled it down the curve. Nothing later
(matrix gamut, DR roll-off, tone step, base curve, output transform)
turns the hue.

Process 13 adds `HighlightMode::ReconstructHue`:

- **Floor.** A channel `c` in its roll-off (weight `w_c`, the same
  smoothstep from 0.9 to 0.99) moves towards a floor the pixel's other
  channels imply. Green lies between red and blue in wavelength, and for the
  smooth spectra of daylight, skies, clouds and most surfaces its response
  is close to the geometric mean of theirs (on DSCF1753's unclipped sky
  `√(r·b)` is 0.843 where green measures 0.849), so green's floor is
  `max(g, √(r·b))`. Red and blue are the ends of the spectrum, so theirs is
  `max(c, min(others))`. A clipped channel therefore never ends below both
  others (no magenta), and a neutral highlight stays neutral.
- **On to neutral as the others clip.** The target moves from the floor
  to the brightest channel by the smaller of the other two channels' own
  roll-off weights: `target = floor + min(w_a, w_b) · (max − floor)`, `out =
  c + w_c · (target − c)`. A fully clipped pixel is still neutral at the
  brightest channel, and every term is continuous and non-decreasing in the
  scaled values, so brightening a colour through the clip never jumps or
  darkens a channel.
- **Why the geometric mean.** The first version floored green at
  `min(r, b)` too. It fixed the band (212.8°) but left lavender fringes
  (about 240°) where the demosaic interpolates a clipped green to 0.93–0.97
  (inside the roll-off): white-balanced red then exceeds green, and camera
  `R ≥ G` with high blue is purple in sRGB. Flooring at the mean of red and
  blue undershot (206–209°). The geometric mean lands within about 1–2° of
  the clear sky everywhere: 97 % of DSCF1753's saturated near-clip pixels
  fall in 210–220°, against 7 047 at 240–250° with the next-best floor.
- **Measured** (DSCF1753, process 11 → 13, before #167 landed; see the private quality page
  `p213`): the band 172–177° → 211.3–218.6° at all nine settings, with the
  clear sky 211–217° (unchanged); the lower sky near the clouds 175° →
  212–216°; #198's edit (Exposure −0.8, Highlights −50, Saturation +25)
  177.6° → 211.1°. DSCF8407's overcast sky behind leaves loses a cyan cast
  too (193.6° → 213.3°). Synthetic regression tests replay the band with
  DSCF1753's multipliers and matrix (`a_blue_sky_whose_green_clips_stays_blue`:
  process 2's rule shifts the hue −47°, process 13's at most −1.7° up to
  1.4× past the clip) and the low-green demosaic case
  (`a_sky_green_read_inside_the_rolloff_stays_blue`).
- **Trade-off.** A light whose red *and* green clip while blue does not
  (a lamp, a sunlit gold surface) was lifted to `R = G` (yellow-green) by
  process 2; process 13 keeps both at their clip levels until blue clips
  too, so below Exposure 0 it reads orange rather than yellow-green. The
  true red-to-green ratio is lost either way; neighbourhood-based colour
  propagation remains the long-term answer (technology register).
- **Exactness.** The rule is per pixel and runs where process 2's did, in
  `WorkingCalibration::apply`, which the whole-frame develop, regions,
  binned levels (on block-averaged camera RGB, as before) and X-Trans all
  share, so regions, tiles and binned levels are exact and the develop has
  no GPU twin to keep in step. Pixels with no channel at 0.9 of the white
  level return the white-balanced value bit for bit, so photos without
  near-clip highlights render process 12's bytes. Processes 1–12 and every
  pinned hash are unchanged.
- **Look stability.** Pre-alpha, so process 13 may change how existing
  photos look (#199): only pixels with a channel near clip, only by keeping
  their hue, and only for photos moved to it with **Update to Current
  Process**; new photos get it. It builds on process 12 (#167, lateral
  chromatic aberration), which it keeps.
