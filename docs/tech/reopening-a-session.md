## Reopening where you left off (#315, #369)

This updates the original [#315 implementation note](https://github.com/tkjaer/photo-workflow-lab/pull/322).
`session.rs` still saves the catalog's view, source, filter, selection and
grid scroll to `<catalog>.session`. It checks for changes once a second
and writes atomically, flushing at quit. An unavailable source opens All
Photos without replacing the saved source. Settings ▸ At Launch can
show Import instead, and an explicit photo or folder takes precedence
over the saved catalog view.

Compare saves the ordered select and candidate version IDs, and reopens
the stacks needed to select those exact versions on Esc. Survey saves
its displayed photo IDs and its active photo. Both check membership in
the reopened filtered grid and fall back to it if a saved item is gone.
For local originals, the existence check is bounded by a shared
deadline; network shares are not probed on the UI thread.

Loupe and Develop save the version ID, physical-pixel zoom, image-space
centre, and framing. An absent zoom means Fit. The normal stand-in can
show first: the renderer applies the saved zoom only when it has the
photo's matching framing and a usable viewport. It discards the zoom
on a different photo or framing.

The macOS window is independent of the catalog and is saved alongside
app-wide preferences (`preferences.window` by default). The saved
content rectangle is the unzoomed, windowed one; native zoom and full
screen are separate flags. Slint's winit window attributes place and
zoom the main window before it is shown, rather than asking AppKit's
autosave to resize a window Slint is trying to size. The frame must fit
the saved screen's usable area and be at least 900 × 560 points. The
fallback centres a preferred 1440 × 900 window (clamped to the screen)
on the primary display. Full screen starts once the window has drawn its
first frame, with the normal macOS animation; starting sooner animates
an empty white window. A frame is kept once it has held for half a
second: AppKit reports a zooming window as unzoomed until the animation
ends, and those in-between frames must not replace the unzoomed one. At
quit, or entering full screen, a newer frame is kept if the user moved
or resized the window to it (a live resize, or the mouse button held),
if it has held for half a second, or if only its position changed (a
zoom always changes the size); otherwise only the zoomed flag is
updated. The full screen flag changes only when a transition
finishes, because quitting from full screen starts an exit that never
does. Control launches use 1440 × 900
and neither read nor write the app-wide frame; headless tests also leave
it alone.
