# Colour under warm light

Process 19 uses both of the camera's colour calibrations, one for tungsten
light and one for daylight, and blends them by the photo's white balance.
Before, only the daylight one was used, so under warm indoor light skin,
blues and cyans could drift in hue by up to about 13 degrees once the white
balance was corrected. Daylight shots look almost the same as before.

The Temperature shown for a photo can move a little, because it is now read
through the blended calibration, as the DNG specification describes.

New photos use process 19. Existing edits keep their earlier appearance.
Choose **Photo > Update to Current Process** to apply the new colour to an
older photo; Undo restores the previous process.
