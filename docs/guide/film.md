### Film

![Film: Kodak Portra 400 printed on Portra Endura paper](../img/film.jpg)

Open **Film** in Develop to choose a film stock and either print it on paper
or scan it. Film files aren't bundled with the app.

1. In **Settings › Profiles › Film**, choose **Add Film Pack…** for a ZIP, or **Add Pack
   Folder…** for an unpacked pack. The app checks its files before copying
   them into its per-user `Film` folder. You can move the original afterward.
   Hidden files that Finder or Windows add (such as `.DS_Store` or
   `__MACOSX`) are skipped.
2. In Develop, open **Film** and choose a stock from the list. Films are
   grouped by pack. Click a group name to open or close it (the app
   remembers which are closed), or type in
   **Filter films** to narrow the list by name. Each row shows the paper or
   **Scanned**, and a check marks the chosen film. Rest the pointer on a row
   or press **Up**/**Down** from the filter to preview it on the photo. Move
   off the list or press **Esc** to go back without making an edit.
   Click a film or press **Enter** to choose it. **Left**/**Right** close or
   open the highlighted group.
3. Use a row's **⋯** menu to add or remove a favourite. Favourites also
   appear at the top of the list. The app remembers them across archives,
   even when a pack is removed and later reinstalled. In **Settings ›
   Develop**, choose **Pack order**, **Name** or **Type** under **Sort
   films**. **Type** groups the films as Colour negative, Colour slide,
   Black and white negative, Black and white slide and Cine (motion picture
   stocks such as Vision3 500T), by name, whatever the output. When more
   than one pack has the same film, **Show each film once** (on at first)
   lists it from one pack only; turn it off to see each pack's copy. Drag
   the grip below the list to resize it. Film and Presets remember their
   heights separately. Scrolling over the list scrolls the list. Once it
   is at its top or bottom, keep scrolling past the end to move the
   Develop panel around it; short scrolls stop at the end.
4. Negatives start with their usual paper if installed; slides are scanned.
   Under **Output**, choose **Scan** or print on any installed B&W or
   colour paper, regardless of the negative. The label in parentheses
   describes the paper, not the film. Changing stock keeps your film
   settings and **Table** (if it is still installed), which turns the
   photo's colours into spectra.
5. Adjust camera exposure, grain, halation or diffusion. With paper
   selected, you can also change print exposure and the yellow and magenta
   filters. More print exposure gives a darker print, as in a darkroom.
   The filters are measured from neutral in Kodak CC units.
   The Film options show before you pick a film too, greyed out, and an
   option a film or paper doesn't use stays greyed, so the panel doesn't
   move as you go between photos and films.
   The notes at the end of the section (the film's status and the credits
   for its files) also keep the same room; long notes end in "…", and the
   full credits are in Settings › Film.
   On Ilford Multigrade FB Classic, **Grade** takes over from the filter
   sliders, which grey out.
   Choose a lower grade for softer contrast or a higher grade for harder
   contrast; **2 (Normal)** is the standard starting point. Changing the
   grade keeps mid grey about as bright, so only the contrast changes, and
   **Print exposure** stays where you set it. **Custom**
   means the print is still using saved filtration that does not match a grade.
   Some B&W films also use the **Development** menu. It lists measured
   development times only, with the profile's standard time marked **Normal**.
   The T-Max P3200 D-76 curves are measured at 24 °C.
   Diffusion softens detail and adds a glow around bright areas.
   The photo updates as you drag a slider, first as a quick draft and then
   in full once you stop. Each drag is one undo step.

When you choose a stock, change **Output**, or turn Film on, the app sets the
exposure. **Settings › Develop › Film exposure** decides how:

- **Meter like a camera at box speed** (the default): a slide gets the
  **Camera exposure** a light meter set to the film's rated speed would
  give it, so it comes out darker and richer than the photo, as real
  slides do (see [Why slides look like this](#why-slides-look-like-this)).
  Negatives, black and white films and prints have no slide speed, so
  they match the photo's brightness as below.
- **Match the photo's brightness**: the film's midtones come out about as
  bright as the photo's without it.
- **Leave exposure alone**: the exposure stays as it is.

When it matches, for a scan it sets **Camera exposure**. For a print it sets **Print
exposure** and keeps your camera exposure. A night shot stays dark. The app
measures the whole uncropped frame and gives the middle more weight. If
the middle is mostly black, or darker than the film can be, the exposure
stays as it is. A film you preview in the list shows right away, at the
exposure last set on this photo, and then at its own once the row has
stayed highlighted for a moment. A film you tried before on the same photo
shows at its own exposure at once. The new value is part of the same undo step, and you can
change it like any other setting. Photos that already have a film look,
presets and pasted settings keep the exposure they hold. If you used the
earlier **Match film brightness to the photo** switch, on becomes **Meter
like a camera at box speed** and off becomes **Leave exposure alone**. This
only changes what happens the next time you choose a film or turn Film on.

After you choose a stock, use the switch on the Film heading to turn the look off without clearing
it. Like other Develop sections, you can move Film or hide it from the
panel layout menu without changing the look. If a pack goes missing, the
photo shows without the film look and keeps the recipe. Reinstalling the
same files brings it back on a build that can render it. If the panel says film
simulation is not available in your build, the controls still save.

Use **Add Film File…** for one `.json` profile or a spectral table (`.npy`
with its matching `.toml` next to it). A stock needs an installed spectral
table. A file that is already installed is not added again. Settings and
**About › Acknowledgements** show the pack and file
credits. For files without a
confirmed licence, keep them for your own use.

#### Why slides look like this

Real slides look darker and richer than the photo you took. A few things
add up to that.

- **The meter.** A camera's light meter, set to the film's rated speed,
  exposes a slide less than it takes to match the photo. Slide film
  has little room in the highlights, so the darker exposure keeps them
  and makes colours deeper. **Meter like a camera at box speed** in
  **Settings › Develop › Film exposure** places slides this way. Bright
  scenes like snow or a beach come out dark too, as they would on film:
  add **Camera exposure** there, as you would have with a real camera.
- **Layers affect each other in development.** In real film, each colour
  layer holds back the others as it develops. That's where much of a
  slide's saturation comes from. New slide looks develop this way, with a
  strength that follows each film's dyes, and greys stay grey. Looks saved
  before this existed keep how they looked. To give an older look the new
  default, choose its film stock again in the Film panel: it keeps your
  Film settings and matches the exposure again. Colour infrared slides
  (such as Aerochrome) don't develop this way, as their layers record
  other colours.
- **Brighten like a slide scanner.** A slide scanner brightens the slide
  as it scans it. The switch in the Film panel, on for new slide looks,
  does the same. It is greyed out for films that aren't slides. Without
  it, a slide needs more exposure to look bright, and skies and other
  highlights turn grey and lose their colour.
- **Neutral greys.** Some slide films have a colour cast in their greys,
  as the real film does. If you want neutral greys, use **White balance**
  in Develop as you would for any photo.

![Velvia 50 with Match the photo's brightness (left) and Meter like a camera at box speed (right)](../img/slide-exposure.jpg)

Fujifilm Velvia 50: matched to the photo's brightness (left) and metered like a camera at box speed (right).
