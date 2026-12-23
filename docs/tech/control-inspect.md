## Inspecting app state

`ui.inspect` reports the mode, open
photo, control values, each pane's `views` (zoom, and centre as a
fraction of the image), `motion {zoom_ease_ms, reduced}` (how long zooms
glide, zero under Reduce Motion, #71), the `status` line of what shows
(the Library's, e.g. "3 photos" or "No folder open", until a photo is in
Develop), the `message` the last preset, LUT or mask preset command
said in Develop (it is not shown over the photo, whose chip is for render
status and problems), Library state (with the active photo's culling in the `cull.*`
commands' words, the `shown` count, the `filter` in `library.filter`'s
words and the Library's `status`), the comparison (its sides, active
side, link, whether the candidate shows a frame and, if it failed,
`candidate_unavailable {error, reason}`), the crop tool while open
(`crop {preset, straighten, changed, ruler, ruler_drawing, guided, view}`,
with `view {zoom, fit, viewport, fit_rect, fit_rect_on_screen,
photo_on_screen}`: the fitted bounds in tool pixels and, like the photo
as turned, on screen in physical viewport pixels (#142), and `guided`
`{active, guides [{axis, start, end}] in oriented pixels, selected,
solved {vertical, horizontal, residual_degrees, consistent, clamped},
status, warning, perspective_vertical, perspective_horizontal,
straighten}`), export state, render status
(`idle`/`decoding`/`composing`/`draft`/`settled`/`failed`, with the
banner's `reason` on failure), GPU adapter,
stage timings, queue depths, caches, the frame pool, CPU fallback and
readbacks, frame times and window visibility.

### Layout

`ui.inspect`'s `layout` is the view (`library`, `compare`, `develop`),
which of its panels show (`header`, `side_panel`, `filmstrip`,
`all_hidden`) and `panes`: for each pane the view has (`side`,
`filmstrip`), its `size` as shown, its `default` (the minimum) and the
window's `max`, and the filmstrip's `thumbnail` size, all in logical px
(#160). `ui.layout {pane?, size?}` sets a pane's size as its splitter
does (`view.pane_size`) and returns that `layout`; `ui.click {count: 2}`
double-clicks.

The side panel's maximum is the smaller of 560 px and 40% of the
window's width. The filmstrip's maximum is the smaller of 35% of the
window's content height and the height that keeps thumbnails within
their stored 512 physical pixels. Both are rounded down to a whole
logical pixel (#332), and `view.pane_size` never rounds past them. The
splitters, the saved sizes and `ui.layout` therefore share a reachable
maximum even at fractional window sizes or display scales.

### Lightroom import and reference

`ui.inspect`'s `lightroom` is the Lightroom import dialog (its counts by
label, including `Lightroom previews`, the roots, fields and `notes`),
and `reference` the Lightroom reference (#185): `available`, `shown`,
`visible`, `status` (`off`, `loading`, `shown`, `none`, `failed`),
`photo`, `chip`, `message`, the session's `extracted` and `from_cache`
counts, and while one shows its `source` (`extracted` or `cache`),
`width`, `height`, `byte_size`, `level`, `quality`, `color_profile`,
`orientation` (Lightroom's code), `preview` (uuid-digest), `catalog`,
`extract_ms` and `load_ms`, or the `reason` there is none
(`not_linked`, `no_previews_folder`, `not_rendered`, `file_missing`,
`unreadable`).
