### The Lightroom reference

Develop settings imported from Lightroom (see above) are a starting
point, not Lightroom's rendering, so to match a photo's old look by eye,
**O** in Develop (**View ▸ Show Lightroom
Reference**) shows Lightroom's own preview of it on the left and this
app's develop on the right, each half the stage. **O** again (or the menu
item) goes back to one pane. It is off when the app starts, and it shows
only in Develop, not in Compare or the Loupe. The chip below the
reference says what it is, for example **Lightroom · standard preview**.

- The reference is the preview Lightroom rendered and kept in the
  Lightroom catalog's `… Previews.lrdata` folder beside the `.lrcat`, with
  Lightroom's crop and develop, in the size Lightroom kept (up to 2560 px
  on the long side here), turned upright and converted to sRGB. It is
  what Lightroom last *rendered*, which can be older than the photo's
  final Lightroom develop.
- The first time a photo's reference shows, it is read from Lightroom's
  folder (read only, like the Lightroom catalog) and kept in this app's preview
  cache. For a photo given develop settings by the import whose original
  is connected, that happens right after the import instead, to measure
  its **ΔE**. After that,
  Lightroom's files are not read again for it, so the reference stays
  even if the Lightroom folder is moved or deleted.
- When there is none, the pane says why: the photo was not imported from
  Lightroom, the `… Previews.lrdata` folder is not beside the Lightroom catalog,
  Lightroom never rendered a preview of it, or the preview's file is gone.
  The Info panel's **Reference** row says the same: **Cached** with its
  size, **Available (O in Develop)** before it is first read, or **None:**
  and the reason.
- If a photo was imported from more than one Lightroom catalog, the
  latest import's preview is used.
