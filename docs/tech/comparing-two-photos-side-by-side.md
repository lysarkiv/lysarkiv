### Comparing two photos side by side (#57, #106)

C compares two photos of the Library's sequence side by side, in the
Library's Compare view (as Lightroom's Library Compare): the two selected
in the grid, or the selected (or open) photo and the next developable one.
Develop has no compare of its own; its before/after is Y. The left photo
(the *select*) is open in the develop pipeline but nothing edits it while
comparing (no side panel, editing commands disabled); the right one (the
*candidate*) is shown under its stored edits and process version. Both
show their stored edits.

- **A view of the stage, not of the grid.** Compare reuses Develop's stage
  (the develop pool, the two panes and the filmstrip), so
  `LibraryState.active` (the grid shows) is false while comparing and
  `CompareState.active` marks the view; `layout::View::of` reads the two.
  The header's mode buttons show Library, its title the two file names, and
  its tool buttons (`compare.swap`, `compare.link`, `compare.pick`,
  `compare.develop`, `compare.done`) run the same commands as the keys.
- **Leaving.** D (`compare.develop`) opens the active side in Develop (the
  candidate swaps to the left first, without a decode). Esc, G or C
  (`compare.end`) ends in the grid with both photos selected and the
  select current. C in Develop (`library.compare`) compares the open photo
  with the next.

- **One pool, two visible views.** The candidate is the
  `DevelopPool`'s *companion*: a second visible `DevelopView` beside the
  open photo, with its own develop source, draft, tile cache and GPU
  planes, composed into its own pane texture by the same
  `TiledCompositor`. While comparing, the pool's parked neighbours are the
  next candidates either way (the open photo is already decoded), so
  Left/Right bring in a prefetched candidate. Swapping (S) exchanges the
  two views without decoding; a filmstrip click on the candidate swaps
  too, and on another photo opens it beside the same candidate.
- **Decode policy.** The open photo's decode still goes first; the
  companion's decode may run beside it (the pool's limit of two decodes);
  prefetch starts only when both have their draft and no decode is
  running, one job at a time. A held arrow key's dwell also delays the
  companion.
- **Synced zoom and pan.** `ViewState::follow` brings one side to the
  other: Fit follows Fit; any other zoom is copied as screen pixels per
  image pixel (so 100 % compares pixel for pixel even when the two photos
  differ in size), centred on the same fraction of the image and clamped.
  Input goes to the pane under the pointer (or the active pane for keys and
  the zoom bar), and the other pane follows on the same event while linked
  (L unlinks; linking again brings the other pane to the active one). The
  follower develops interactively while the leader is moving, so both
  settle together, and glides with the leader's animated zooms (#71).
- **Keys and culling.** Shift+Left and Shift+Right choose the active side
  (accent border; Tab switches, and a click on a pane makes it active),
  culling keys cull it without auto-advance, Return picks it (flags it
  Picked through the catalog culling setters), keeps it on the left and
  brings in the next candidate after both photos. Culling and the filter
  apply as usual: candidates come from the filtered sequence, and a pair a
  filter hides stays on screen until it is replaced.

Measured with `cargo run --release --locked -p preview-service --example
compare_bench -- <a> <b> <c>` (two 1280x1600 panes, release, M2, 16 GB,
with other builds running): the two cold decodes run in parallel and both
sides draw their first frame after 0.4 s (X-Trans, PEF) to 0.8–1.1 s
(GFX). Both sides settle at 100 % in 0.3–0.7 s, and 0.14 s after a drag.
A synced 120-frame drag at 100 % takes 0.3–1.0 ms (p50) and at most 13 ms
of UI-thread time per frame; including the GPU, p50 3.3–4.3 ms with no
frame over 16 ms, except 1–3 frames (19–22 ms) on X-Trans when the third
photo's prefetch decode overlaps the drag. Swapping takes 0–2 ms and
advancing to a prefetched candidate draws it in 0–8 ms, settled in
0.1–0.35 s. The pool's GPU planes peak at 205 MiB and its mosaics at 327
MiB; peak RSS is 0.79–0.92 GiB (peak footprint up to 1.08 GiB) for two
GFX views plus a prefetched third, within the 1.5 GiB budget.
