### Edit history

An interaction is one undo step. While a slider is dragged (or an arrow key is
held), the live settings change and render through the existing revisioned
exact-current admission path, but nothing is recorded. Releasing commits one
entry holding the complete settings snapshot before and after; a reset,
undo-able process update, or paste is likewise exactly one entry, and a
release with no net change records nothing. Undo restores the `before`
snapshot exactly and redo the `after` snapshot; a new commit after undo drops
the redo branch. History is bounded (default 100 entries per photo, oldest
evicted) with a cursor and monotonically increasing sequence numbers, and is
persisted with the settings so it survives restart. Snapshots rather than
deltas keep undo exact for any future control without per-control inverse
logic; the history stores only small settings documents, never pixels.

`EditDocument` is the Slint-free state machine for this policy. The desktop
app uses it through `apps/desktop/src/edits.rs`, maps Cmd-Z / Shift-Cmd-Z
(Ctrl on other platforms) and the Edit menu to undo/redo, and treats a failure
to save as a visible, non-fatal warning.

The crop tool (#61) follows the same rule: every drag, preset and straighten
change while it is open is a preview, and closing it commits one "Crop"
step (`EditDocument::preview_geometry` and `commit`); Esc drops the
preview. The straighten ruler (#120) and guided perspective (#129) are
such changes too: a line drawn and released (or guides drawn and
adjusted), Done, is one step, and undo straight after takes it back. Rotate Left/Right and Flip Horizontal are one step each.
So are Vertical, Horizontal, Distortion and Profile corrections
changed while the tool is open (#170): they preview into the session,
Done commits them with the crop and Esc takes them back (see
[Perspective and lens distortion](perspective-and-lens-distortion.md#perspective-and-lens-distortion-121)).
