### Stepping between photos (#52)

In Develop, Left and Right step to the previous and next developable photo
of the Library's current sequence (the grid order, later the filtered
order; offline and unsupported photos are skipped). Each step shows the
photo at once: its stand-in, which stays until the developed photo is
complete at Fit and then fades into it (#196).

- **Stand-ins.** `preview-service::standin` reads a RAW's embedded preview
  through `RawDecoder::inspect` (metadata and preview only, no mosaic),
  box-reduces it to at most the saved previews' size on the long edge
  (the screen's, 2048 to 3840 px, #526), applies the EXIF
  orientation and frames it with the photo's crop and rotation (see [Crop
  and rotate](crop-and-rotate.md#crop-and-rotate-61)). One `develop-standin` thread decodes them for the open photo
  and its five nearest neighbours in stepping order, and the desktop keeps
  that window as Slint images. The Library's decoded 512 px grid thumbnail
  stands in until the embedded preview is ready (a GFX preview is
  4000x3000 and takes 0.1–0.2 s to decode). A stand-in is never edited. A
  photo with develop edits uses its developed grid thumbnail instead of the
  embedded preview, which would show it unedited (see [Developed
  thumbnails](developed-thumbnails.md#developed-thumbnails-108)), until its
  saved preview rendered with those edits arrives (#526, see [Offline
  previews](offline-previews.md)). A saved preview, read before the file
  and rendered as Develop renders, makes the fade show no jump.
- **Hand-over (#196).** At Fit the stand-in is the same picture in the same
  place, so the photo's developed frames wait under it until one is
  complete (`holds_under_standin`: not a draft, every visible tile of the
  target level resident). Showing the first frame at once, as before,
  showed the binned draft upscaled 2–4× wherever Fit needs 1:2 or 1:1
  tiles (the X-Pro2 and K10D on a laptop, the GFX on a larger screen),
  then the tiles filling in from the centre over 0.3–0.9 s, and during
  fast stepping a glimpse of that before the next step: the "blocky,
  expanding" photo change. The complete frame then fades in over the
  stand-in for `Metrics.photo-crossfade` (120 ms, a cut under Reduce
  Motion), an opacity on one image, and the stand-in is hidden after it.
  Zoomed in, or in the crop tool's whole-frame view, the stand-in does
  not match the view and frames show at once. The compare candidate holds
  its stand-in the same way and cuts. `ui.inspect`'s `render.handover`
  reports the frames held and whether the one shown was complete;
  `LYSARKIV_DEVELOP_TRACE=frames` prints a line per frame and
  stand-in.
- **Prefetch.** `preview-service::develop::DevelopPool` owns the open
  photo's `DevelopView` plus parked views of its two nearest neighbours,
  the direction of travel first. A parked view keeps its retained mosaic,
  its binned draft plane and, once warmed, the visible tiles of its Fit
  view on the GPU, and drops its CPU tile cache. Stepping to it re-activates
  it at Fit under the photo's own edits, so its draft (usually its settled
  frame) is composed in the same event-loop turn. Views are keyed by file
  and process version, so edits, undo history and process versions stay
  per photo and a view developed under another process is never reused.
  Views that are no longer neighbours are dropped, except the two photos
  shown last: switching back and forth between two photos never reads
  either RAW again, wherever they are in the grid (#526). The photo just
  left always stays; the one before only while parked mosaics fit in
  640 MiB, and it makes room when a neighbour is prefetched, so with large
  RAWs the next photo is still prefetched. Views of one file share its
  decoded RAW, so two versions of a photo read the file once and
  switching between them only renders the other edits. A neighbour that
  is an open stack's cell is prefetched as that exact version. A parked
  view keeps its last Film output while the film cache's cap has room for
  it, so stepping back to a photo with a Film look at Fit does not run the
  film again.
- **Decode policy.** RAW decode is whole-mosaic and cannot be cancelled,
  so the pool decides on the UI thread (on the 16 ms Develop timer, never
  blocking it) when decodes start. The open photo's decode starts first and
  may run beside one other decode; prefetch starts only when no decode is
  running and the open photo has its draft, one job at a time (decode a
  neighbour, then warm its Fit tiles), and pauses while the open photo
  still has tiles to develop. While the user steps rapidly (steps less than
  250 ms apart, a held arrow key), the open photo's decode waits until it
  has stayed selected for 150 ms, so a held key does not queue a decode per
  photo. Each view's open thread reads at the utility QoS class; while
  its photo is shown (the open photo or the compare companion) the pool
  raises it to user-initiated with a QoS override, also when a prefetch
  still reading becomes the shown photo. On a network share its read then
  goes ahead of library scans, a prefetch already under way, and the
  Library's on-screen thumbnails (the filmstrip's too).
  photo. A view abandoned mid-decode is told to stop and counts as running
  until its decode thread ends.
- **When the RAW is read (#526).** Develop on a local disk reads the open
  photo's RAW at once and prefetches neighbours as above. On a network
  drive (volume kind `Network`; external USB disks and drives of unknown
  kind count as local) it shows the saved preview and reads the RAW only
  after the photo has stayed open for `NETWORK_PAUSE` (400 ms): deliberate
  steps come about 250 to 350 ms apart, and a network read takes seconds
  and cannot be stopped, so stepping through photos reads none of them.
  Neighbours are prefetched only once the open photo is read, so after the
  same pause. The Loupe never prefetches and does not read early: it shows
  the stand-in until a zoom or Develop needs the RAW. An edited photo (its
  own settings change its look) is never shown from its camera preview,
  which would show it unedited: it shows its saved preview, or its
  developed Library thumbnail. A tile counts only if it is the opened
  version's own: the Library tile shows the photo's current version, so a
  developed one never stands in for another version (`version_thumbnail`).
  Without either, it shows the camera's tile, and the Loupe reads the RAW
  after a short pause on the photo so its edits show (`LOUPE_EDITS_PAUSE`,
  150 ms like the stepping dwell, or `NETWORK_PAUSE` on a network drive);
  that read makes its saved preview too, so it shows at once next time. If
  its saved preview, or a developed tile of its current version (the
  Library's `set_tile_hook`), arrives while the pause still runs, it shows
  that and waits for a zoom again. The compare
  candidate follows the same stand-in rules. A zoom (click,
  pinch, Z, a zoom preset other than Fit), an edit, or switching from the
  Loupe to Develop reads the photo at once. The pool holds the read with
  `delay_visible`, `defer_visible` and `release_visible`, and stops
  prefetch with `set_prefetching`; a photo already decoded (parked or
  prefetched) shows at once either way.
- **Failed decodes.** A photo that cannot be decoded keeps its stand-in
  behind an "Unavailable: <reason>" banner. The reason is a few words
  derived from the error (`RawDecodeError::reason`,
  `DevelopServiceError::reason`: "file truncated", "unsupported format",
  "unsupported camera", "file corrupt", ...), while the full error stays
  in the status label and in `ui.inspect`'s `render.error`, with the
  reason in `render.reason` (#109). The decoder's own panics on malformed
  input (a truncated PEF exhausts rawler's bit pump) are caught and
  reported as malformed files.

Measured with `cargo run --release --locked -p preview-service --example
step_bench -- [--mode steps|cold|rapid] <raw>...` at a 2560x1600 viewport
(release, M2, 16 GB): stepping to a prefetched photo composes its draft in
6–35 ms and settles it in 6–87 ms on the fixtures and ten private Fujifilm
RAFs. Prefetched stand-ins are ready at the step (0–14 ms). Cold steps (no
prefetch) take 66–724 ms to the draft and up to about 1.55 s to settle on
X-Trans, where Fit at this viewport needs 1:2 tiles. Holding the key through
the ten RAFs at one step per 50 ms peaks at 712 MiB RSS (1.03 GiB through
the three fixtures, including the 50-megapixel GFX); the last photo settles
0.35–0.57 s after the key is released. The desktop prints the same
milestones per step with `LYSARKIV_DEVELOP_TRACE=1`, and the
diagnostics overlay shows the pool (parked views, running and abandoned
decodes, retained bytes, RAW reads, hits and wasted prefetches).
