# Colour under warm light

Process 19 uses both of the camera's colour calibrations, one for tungsten
light and one for daylight, and blends them by the photo's white balance.
Before, only the daylight one was used, so under warm indoor light skin,
blues and cyans could drift in hue by up to about 13 degrees once the white
balance was corrected. Daylight shots look almost the same as before.

The Temperature shown for a photo can move a little, because it is now read
through the blended calibration, as the DNG specification describes.

## Strong colours keep their hue

Process 19 also keeps very strong colours, such as neon signs, stage
lights and deep blue flowers, intact until the very end. Before, each
colour channel was cut off at black and at full brightness at several
steps along the way, which could turn a deep blue towards purple or an
orange light towards yellow. Now the controls in Light, Colour, Calibration
and Black & White pass these colours on unchanged, and at the end the
colour is eased gently into what the screen or the exported file can show,
keeping its hue and brightness. Colours well inside that range are not
touched.

This also holds with a camera profile that brings its own tone curve, such
as many Adobe and iPhone profiles: colours inside the profile's range look
exactly as before, and very bright or very strong colours are no longer cut
off at its edge.

A Saturation or Vibrance boost and the Calibration sliders can now push
colours further than before, because they are no longer stopped at black;
the easing at the end keeps them smooth. Past the edge of what the screen
can show they keep the colour's hue, so a deep orange flower stays orange
instead of turning yellow. Colours that stay inside that edge change just
as before. A film look also receives these
colours in full and treats them as film would.

New photos use process 19. Existing edits keep their earlier appearance.
Choose **Photo > Update to Current Process** to apply the new colour to an
older photo; Undo restores the previous process.
