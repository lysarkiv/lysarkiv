### Developed thumbnails (#108)

The grid, Develop's filmstrip and the Develop and Compare stand-ins show
every develop edit of a photo: white balance, light, colour, geometry
(crop, straighten, perspective, distortion), Detail (sharpening, #127)
and the photo's process version, and later controls (black and white)
without extra work. Unedited photos keep the embedded-preview thumbnail.

- **Which look.** `library_index::shows_develop_edits` decides: a photo is
  *developed* when any adjustment other than geometry differs from the
  defaults. Unedited photos, photos reset to the defaults, an older
  process version alone and geometry-only edits keep the embedded thumbnail,
  framed by the decode workers (#87), which costs nothing to make and is
  byte for byte what it was. An offline photo, or one whose render fails,
  falls back to the framed embedded thumbnail.
- **No embedded preview (#291).** A photo the indexer read (Validated or
  Opens) whose file has no embedded preview it could use, such as Apple's
  ProRAW DNGs and the film scanners' LinearRaw DNGs, has no embedded
  thumbnail, so `library_index::develops_without_preview` makes it
  *developed* even unedited: `developed_look` gives its committed settings
  (geometry alone included, as there is no preview to frame) or the
  defaults. Nothing changes at index time: the tile asks for it when shown,
  like an edited photo's, through the two render threads below, and it is
  keyed by the render key, so a new process version (or camera profile)
  renders it again. Its offline preview (`WantedPreview`) is developed the
  same way, the pass moves its developed thumbnail to the durable store
  with the others and keeps it, and offline without a preview it stands in
  as the thumbnail (`OfflinePreviews::offline_thumbnail`). The tile says
  *Developing…* until it is rendered and *No preview* only when the render
  fails. Unsupported files only ever show an embedded preview (#282), and
  a photo with a thumbnail, embedded or Lightroom's, is never developed for
  want of one.
  - *Its last look.* With no embedded thumbnail to fall back on, a change
    of key (its settings, synced or edited away, a new process version or
    camera profile) would leave it blank while its volume is away. So the
    renderer records the key of each such photo's developed thumbnail it
    makes or reads (`ThumbnailStore::remember_developed`, a small file
    beside the thumbnails, in the durable store when there is one, as the
    render threads have no catalog connection), for photos on volumes that
    can be away (network and external ones, or one not known yet). The
    pass's step 1 deletes the records of photos that are gone or no longer
    need one. When the current key's file
    is missing, the decode worker sends the last one back with the miss and
    the tile shows it meanwhile; the Loupe's stand-in and Info's
    *Thumbnail only* use the same lookup (`ThumbnailStore::stored_developed`);
    and the pass's step 1 keeps the old durable file until the new one is
    made, deleting it then. It keeps it while the volume is online too:
    nothing renders the new look in the background, so a volume mounted for
    a moment would otherwise leave such photos blank once away again. The offline
    badge stays ◌ for such a photo unless it has develop edits (↻).
  - *Memory.* A developed thumbnail rendered from the file holds a decoded
    RAW, up to about a gigabyte for a very large scan's reduced read
    (#285). At most `FILE_RENDERS` (2) such renders run at once across the
    grid's renderer, Survey's tiles and the offline pass; a render from an
    already decoded source does not count. The offline pass is background
    work (`RenderPriority::Background`): it holds at most one of the two,
    and waits while a grid, filmstrip or Survey tile waits, so it never
    starves the tiles on screen; Survey's tiles are on screen
    (`RenderPriority::Interactive`). One stuck on a network volume that
    stopped answering still holds its permit until it gives up (#234). A job for the photo open in
    Develop or the Loupe waits (up to 5 s) for the mosaic Develop is
    decoding and renders from it, rather than decoding the file again.
- **Exact, not approximated.** A developed thumbnail is a real render
  through render-core: `library_index::render_developed` asks for a
  512 px long edge (`THUMBNAIL_LONG_EDGE`) with
  `render_core::SourceScale::Binned`, which reads the coarsest binned level
  of the mosaic (`MosaicSource::bin_region`) that still has a block per
  output pixel on each axis (a factor of 4 for the GFX 50R and the K10D, 6
  for the X-Pro2) and runs every later stage exactly as an export does,
  the spatial kernel at the level's scale as on the Develop view's draft.
  A new setting is therefore covered the moment the export covers it:
  a sharpen-only edit is developed (Detail is part of the adjustments and
  the render key) and changes the thumbnail's pixels, though at 512 px
  the spatial kernel runs at the binned level's scale, so the effect is
  much smaller than at 100 %. The
  source is the RAW file (decode included), or, for the photo open in
  Develop, Develop's retained mosaic (`DevelopView::mosaic`), so its
  thumbnail costs no second decode; a mosaic developed under another
  process is refused (`RenderError::SourceProcess`) and the file is decoded
  instead. A test pins the thumbnail to the exact `render_core::render` at
  512 px (a downscaled export) within JPEG tolerance: mean 0.10, max 0.53
  per channel on the K10D fixture with a strong edit, and the decoded-mosaic
  render to the file render, pixel for pixel. The embedded JPEG is not used
  as a source: it is the camera's look, not the photo's develop.
- **Cache.** Developed thumbnails are JPEGs (quality 85) in the thumbnail
  cache under `thumbnails/developed/ab/cd/KEY.jpg`, written atomically,
  keyed by `developed_key`: SHA-256 of the photo, its file fingerprint, the
  settings' render key (process version plus every adjustment, as stored)
  and `DEVELOPED_THUMBNAIL_VERSION`. A changed setting is a new key, so
  there is no invalidation step: undo, redo or Reset All go back to a key
  that is still on disk (or to the embedded look), and a changed file has a
  new fingerprint. Update to Current Process (#140) is a new key too, since
  the render key includes the process. A renderer change bumps the version.
  The catalog does not index them (its `preview_cache` keeps one row per photo and kind);
  the directory is trimmed to 512 MiB (`DEVELOPED_BUDGET_BYTES`, about
  10 000 thumbnails at 20–75 KB) on start and after every 64 writes, least
  recently used first (reading a thumbnail touches its mtime). Decoded
  images share the Library's LRU of Slint images (192 at least, three
  screens of tiles), keyed `developed:KEY`.
- **When.** The Library learns each photo's committed settings from the
  catalog when rows load and after its own paste, sync, undo, redo,
  Reset All and process update, and from Develop on every committed step of the open photo
  (with its mosaic). A photo whose look changes gets a render job at once;
  Develop's commits wait 300 ms (`DEVELOP_DEBOUNCE`) so a run of commits
  (a nudged slider, repeated undo) renders once. Live slider drags are not
  committed and do not render: the open photo shows Develop's live view.
  Opening a folder renders nothing in the background: a tile asks for its
  developed thumbnail when it is shown, from the cache first through the
  ordinary decode workers, and only when it is missing from the renderer.
- **Queue.** `apps/desktop/src/library/developed.rs` runs two render
  threads (one strip worker each) with one job per photo: a newer look
  replaces a queued job and cancels the render in flight; tiles on screen
  go first, newest first, at the user-initiated QoS class, and photos whose
  settings changed render even off screen at the utility class, so the grid
  is ready when scrolled; jobs only asked for by a tile are dropped once it
  scrolls away. Each finished thumbnail is the JPEG read back from the
  cache, so it looks the same after a relaunch.
- **No flicker.** A tile keeps the last image it showed until its new look
  is decoded or rendered: an edited photo never flashes unedited, an undone
  one never flashes blank. Only a photo that has shown nothing yet falls
  back to the framed embedded thumbnail while its developed one renders.
- **Stand-ins.** Develop's filmstrip uses the same images. For a developed
  photo, Develop and Compare use its developed thumbnail as the stand-in
  instead of the 2048 px embedded preview, which would show the photo
  unedited: it is softer until the first developed frame, but correct.
- **Export and Compare.** Compare's panes use the same thumbnails as
  stand-ins (`LibraryController::thumbnail`), and so will a Compare in the
  Library (#106). Export does not reuse
  them: an export is rendered at its own size from the RAW, and a
  thumbnail is never upscaled into one.
- **Cost** (release, 8-core M2 at a load average of 40–60;
  `developed_thumbnail` stage):
  one thumbnail takes 0.27 s on the K10D, 0.35 s on the X-Pro2 and 0.9 s
  on the GFX 50R wall time, mostly the decode and the binned develop
  (0.10 + 0.17, 0.14 + 0.19, 0.35 + 0.56 s). Pasting an edit onto 500
  photos returns in 17–21 ms and renders every thumbnail in about two
  minutes with the grid scrolling at a p95 of 8–10 ms per frame (software
  renderer); a relaunch reads them back with the same scroll cost as
  embedded thumbnails.
