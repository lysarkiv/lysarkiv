### Film

Open **Film** in Develop to choose a film stock and either print it on paper
or scan it. Film files aren't bundled with the app.

1. In **Settings › Film**, choose **Add Film Pack…** for a ZIP, or **Add Pack
   Folder…** for an unpacked pack. The app checks its files before copying
   them into its per-user `Film` folder. You can move the original afterward.
   Hidden files that Finder or Windows add (such as `.DS_Store` or
   `__MACOSX`) are skipped.
2. Choose a **Stock** in Develop. It starts with its usual paper if installed.
   Changing to another stock keeps your film settings and table.
   Slide film starts in **Scan**. For a negative, choose another compatible
   paper or **Scan** under **Output**. The **Table** sets how the app turns
   the photo's colours into spectra.
   Below **Stock**, a small preview shows your photo on each installed stock,
   with your current film settings, the stock's usual paper and your table.
   Click a preview to choose that stock. The previews appear after the main
   view has finished, and are made again after you change the photo.
3. Adjust camera exposure, grain, halation or diffusion. With paper
   selected, you can also change print exposure and the yellow and magenta
   filters. The filters are measured from neutral in Kodak CC units.
   Diffusion is saved with the photo, but it has no effect yet: the film
   model does not have a diffusion filter so far.

Turning Film off keeps the recipe. If a pack goes missing, the photo shows
without the film look and keeps the recipe; reinstalling the same files
brings it back on a build that can render it. If the panel says film
simulation is not available in your build, the controls still save.

Use **Add Film File…** for one `.json` profile or a spectral table (`.npy`
with its matching `.toml` next to it). A stock needs an installed spectral
table. Settings and **About › Credits & Notices** show the pack and file
credits. For files without a
confirmed licence, keep them for your own use.
