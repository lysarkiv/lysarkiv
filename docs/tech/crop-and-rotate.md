### Crop and rotate (#61)

> Historical note: this page refers to the former `pwl` tool, removed in #503.

`adjustments.geometry` (`image_domain::Geometry`) frames the developed photo
without touching a pixel of the develop: an optional crop
(`image_domain::CropRect`), a straighten angle within ±45° (positive turns
the image clockwise on screen), clockwise quarter turns and a horizontal
flip. `develop_pyramid::Framing` resolves it against one photo and is the
single source of the coordinate maps every consumer uses. All spaces are
continuous, with the origin at the top-left corner of the top-left pixel:

- **stored**: the developed frame as decoded (raw-loader's output frame
  after its RAF crop framing), `W_s × H_s`. Tiles, levels and the in-camera
  aspect crop live here.
- **oriented**: the stored frame under the EXIF orientation, *then* the
  user's quarter turns, *then* the flip
  (`Orientation::with_user_transform`), `W × H`. The crop is normalised to
  this frame: `x`, `width` are fractions of `W` and `y`, `height` of `H`,
  and its pixel edges are `round(x·W)` and `round((x + w)·W)` (likewise
  vertically), at least one pixel. Because it is normalised *after* the
  EXIF orientation and user turns, a turn rotates the stored crop with the
  frame (`Geometry::rotate_clockwise`), and the crop survives a change of
  developed resolution.
- **output**: the cropped, straightened image, `w_c × h_c` (the crop's pixel
  size). Output point `q` shows oriented point `c + Rᵀ(q − q_c)`, where `c`
  is the crop centre, `q_c` the output centre and `R` the clockwise rotation
  by the angle. The crop is kept inside the rotated image; a crop that is
  not (only possible from hand-written settings) is shrunk about its centre.
- **tool**: the crop tool's `D × D` square, `D = ⌈√(W² + H²)⌉`, with the
  oriented frame rotated about the square's centre, so straightening never
  moves the view.

*Default crop.* `crop: None` means "the default": a RAF shot at an in-camera
aspect (`raw_loader::MosaicSource::in_camera_aspect_crop`, for example 1:1
on a GFX) opens cropped to it, anything else uses the full frame. The crop
tool's Reset stores an explicit full frame (`Some(CropRect::FULL)`, level),
so the user can undo the in-camera crop, and Reset All returns to `None`.
The default is resolved at render time and not written into the settings,
so it follows a future fix to the in-camera crop decoding.

*Develop view.* `DevelopView` composes the output frame (Fit fits the crop)
through `Framing::output_to_stored`, an affine the compositor folds into
its one global screen-to-source map, so straightening rotates tiles on the
GPU without re-developing anything. The planner takes that affine and
plans only tiles whose stored footprint meets the visible part of the crop,
and the compositor clips to the crop's screen rectangle. Zoom, click-to-zoom
and pan work in output pixels; compare's `ViewState::follow` is unchanged.
In the crop tool (R) the view switches to the tool space
(`FrameMode::CropTool`) with every tile of the frame, and the desktop draws the overlay
(dimmed outside, a composition overlay, handles) from `develop_pyramid::CropTool`,
which owns hit testing, handle and move drags, aspect presets and the
landscape/portrait swap, straighten by dragging outside the crop and the
auto-constraint that keeps the crop inside the rotated frame.
*Crop & Straighten panel (#177).* While the tool is open the side panel is
the tool's, as in other raw developers, and nothing sits under the photo
(the viewport keeps Develop's size). `DevelopPanel` (`ui/adjustments.slint`)
hides, rather than drops, its Develop content, so it comes back scrolled and
collapsed as it was, and shows `CropSection` (`ui/crop.slint`) above the
Transform rows (Vertical, Horizontal and the guided status) and the Lens
row (the profile checkbox in its heading, Distortion), with `CropFooter`'s
Cancel (Esc) and Done (Enter) pinned below the scrolling content. The Crop
section, top to bottom: Reset Crop and Reset Geometry in its heading; the
Aspect list (`ui/dropdown.slint`, a themed `PopupWindow` list: the
built-in presets, As Shot (the in-camera crop's ratio, else the frame's),
the saved ratios each with a remove button, and Custom…, which opens the
typed ratio field and Save), the orientation button (X) and the lock; the
Angle slider with Ruler (L) and Guided (G); the quarter turns and flip;
and the Overlay list (thirds, grid, golden ratio, diagonals or none; O
cycles; kept for the app session, not per photo). The lock is the preset:
unlocking makes it Free, and locking (`CropTool::lock`) keeps the crop and
holds its ratio as the built-in or saved preset it matches, else as a
typed ratio to hundredths. Every control runs a registered command
(`crop.preset`, `crop.swap`, `crop.lock {locked?}`, `crop.overlay
{overlay?}`, `crop.straighten`, `crop.ruler`, `crop.guided`, `crop.rotate`,
`crop.flip`, `crop.reset`, `develop.reset_geometry`, `crop.cancel`,
`crop.done`), so a script and a click take one path; the list's choices
are widgets of their own while it is open (`ui.widgets` visits open
popups, offset to window coordinates). Tab and Shift+Tab hide the panels
in the tool as in Develop; the tool's keys keep working without the
panel. `ui.inspect`'s `crop` adds `portrait`, `locked`, `overlay` and
`custom_open`.
*Crop view fit, zoom and pan (#142).* The tool space is the `D × D` square,
but the view does not fit it: `ViewState` takes fit `bounds` (and a screen
margin, 16 logical px for the handles) that Fit frames and pan clamps to.
`CropTool::view_bounds` is the bounding box of the frame outline as turned
and warped (32 samples per edge when warped) together with the crop, and the
desktop's crop session unions it over the session (reset by a quarter turn
or Reset), so the view fits the largest angle reached and does not breathe.
It refits only when no drag or straighten is in progress (`is_dragging`,
`is_straightening`: the slider between changed and released, guides
moving), so the view holds still under the pointer and fits on release,
eased over 160 ms (`BoundsEase`, a smoothstep between bounds, stepped by
compose at draft quality). Zoom and pan are Develop's (#123): pinch and
scroll pass through the ruler and guides overlays (their TouchAreas ignore
pinch and reject scroll) to the viewport; Z and F are bound in the crop key
scope and Cmd-0/1/2 are the menu's. There is no click-to-zoom in the tool.
The overlays are drawn in screen pixels from the current view, so handles,
the ruler and guide ends keep their size and hit reach at any zoom, and are
clipped to the viewport. The ruler's line and the guides
(`ui/overlay-line.slint`, #205) are 1 logical px (`Metrics.guide-line-width`)
in a slightly translucent `Palette.guide-line` (or `guide-active`), with a
faint dark `guide-edge` 0.5 px wide along either side rather than a casing
under the line, so the edge being followed shows through it on light and
dark photos; their ends are hollow rings. Only the drawing is thin: an end's
hit reach is Rust's and unchanged.
*Straighten ruler (#120).* In the crop tool, L or the Ruler button turns on
a ruler (`apps/desktop/src/ruler.rs`, overlay `ui/ruler.slint`): a drag
draws a line in tool pixels, and on release the straighten angle changes
by the turn that lays the line along the closer axis (within ±45°, so level
or plumb), clamped to ±45° overall, as one angle interaction of the tool,
and the ruler goes off. Tool space is the oriented frame (EXIF orientation,
quarter turns, flip) turned by the angle, exactly what the screen shows,
and the angle is clockwise in that space, so the same turn is right under
any quarter turn or flip. A click draws nothing; Esc
(`crop.ruler_cancel`, ahead of `crop.cancel`) leaves the ruler and keeps
the tool. `ruler::LineDrawing` and `ruler::Line` know nothing about
straightening, and the overlay draws whatever line Rust publishes, so
guided perspective collects its guides with them.
*Guided perspective (#129).* G or the Guided button (`crop.guided`) turns
on guided mode (`apps/desktop/src/guides.rs`, overlay `ui/guides.slint`;
it and the ruler take turns). A drag draws a guide, classed vertical or
horizontal by the axis it is closer to on screen (`Line::levelling`),
clipped to the photo and kept in *oriented* pixels so it stays on the
photo's content as the correction under it changes; at most two of each
axis (a third is refused with a hint). After each change
`image_domain::solve_guides` solves Vertical, Horizontal and the straighten
angle (see [Perspective and lens distortion](perspective-and-lens-distortion.md#perspective-and-lens-distortion-121))
and the tool applies them as one angle interaction
(`CropTool::set_perspective`, which refits the crop from where the
interaction began, like the straighten slider). A guide's ends drag (the
press grabs the nearest end within 10 logical px, the pointer maps back
through `CropTool::tool_to_oriented`) and re-solve live; an end dragged off
the photo shows the guide red, solves without it and deletes it on
release; Backspace or Delete (`crop.guide_delete`) deletes the selected
guide (the last drawn or grabbed). With no guides left the values return
to what they were before the first. A failed solve (guides on one line,
too short) keeps the previous values and says why; guides that cannot
all be exact (two and two, when the photo's field of view differs from
the model's) are solved in the least-squares sense and the hint says by
how much they disagree; values at the slider limits are flagged. Esc
(`crop.guided_cancel`, after `crop.ruler_cancel` and ahead of
`crop.cancel`) leaves guided mode and keeps the correction. Like every
crop tool change the result is a preview that Done commits with the crop
as one "Crop" step; the values it writes are the existing
`perspective_vertical`, `perspective_horizontal` and `straighten`
settings, so render, export, thumbnails and copy/paste follow them.

*Guides kept with the edit (#136).* Since schema 9 the guides are kept
too, as `DevelopSettings::guides` (`develop_settings::PerspectiveGuides`),
beside the adjustments rather than in them: they never render, are not in
`render_key()` or `EditParameters`, and a change to them alone re-runs no
develop stage (the frame session sees equal parameters; control-demo checks
the stage counters) and refreshes no thumbnail (`Looks::set_settings`
ignores them). They are stored in the *as-shot* frame: the developed frame
with the EXIF orientation only, before the user's quarter turns and flip,
any warp and the crop, normalised to 0…1, with each guide's axis as shot.
`Framing::as_shot_to_oriented` / `oriented_to_as_shot` (and the crop
tool's copies) map them through the user's turns and flip
(`Orientation::with_user_transform`), and the axis turns with an odd
number of quarter turns, so turning or flipping the photo, in the tool or
outside it, keeps them on its content with nothing rewritten; the
correction turns with it (`Geometry::rotate_clockwise`, `flip`). The
values before the first guide are kept as `base`, also as shot
(`GuideBase::of` / `applied_to`), so deleting every guide in a later
session returns to them as it does in the first. The crop tool restores
the guides when it opens (`GuideSession::restore`) and shows them without
solving ("Guides kept with the edit · drag one to solve again", also after
a turn or flip in the tool); moving, adding or deleting one solves again.
Done previews the guides with the framing (`EditDocument::preview_guides`)
and commits both as one "Crop" step, so undo and redo cover guide changes
with the values they solved; Cancel drops them. Setting Vertical,
Horizontal or the angle by slider afterwards keeps the guides (they then
show off their axes, also while the crop tool is open, #170); the crop
tool's Reset Crop and Reset Geometry, Reset Geometry (#169), the Crop &
Rotate section reset and Reset All drop them, and a paste drops them when it changes the
values they were solved into (see
[Copying, pasting and syncing settings](copying-pasting-and-syncing-settings.md#copying-pasting-and-syncing-settings-58)).
Guides do not make a photo *look* edited: a photo whose only change is
guides that solved nothing develops exactly like a never-edited one (its
thumbnail stays the embedded preview). `ui.inspect` reports the open
photo's committed guides as `guides` (as shot, with the base), and the
crop tool's as `crop.guided.guides` (oriented pixels, axes as shown),
`crop.guided.as_shot` and `crop.guided.kept`.
Typed ratios (#93) are `CustomAspect`s: `W:H` (or `W x H`, `W/H`, a lone
`W` for `W:1`) with sides up to 1000 in hundredths and at most 10:1. They
keep their typed label but compare by proportion in either orientation,
since every preset applies in the crop's own orientation and X turns it. A
typed ratio equal to a built-in one is that built-in. Saved ratios are an
app preference, not a develop setting: the desktop keeps up to 12, one
label per line, in `<archive>.crop-presets` next to the archive. When the
tool opens on a crop that matches no built-in, the first saved ratio it has
becomes the shown preset. Stored crops stay normalised rectangles, so the
settings schema is unchanged. The panel's ratio field (Aspect ▸ Custom…) and the commands
`crop.set_aspect {width, height, save}` and `crop.remove_aspect {ratio}`
share one Rust function each, and `crop.preset`'s choices list the saved
ratios after the built-in ones.

*Renders* (`render-core`, so `pwl render` and export) resolve the same
`Framing` from the stored settings and the RAF's in-camera crop. Level
framings (any crop, quarter turns and flips) develop exactly the crop's
stored rectangle and area-average it as before. A straightened render
develops the crop's stored bounding box in strips and averages, per output
pixel, bilinear samples at `Framing::output_to_stored` of a sub-pixel grid
(about one sample per source pixel when downsizing, at most 16×16). Each
sample belongs to the strip holding its upper tap, so the strips partition
the samples and the pixels never depend on the worker count. A test pins
the straightened render to an independent resampling of one developed
region through the same map.

*Thumbnails and stand-ins (#87)* are drawn from the camera's embedded
preview, which covers the whole developed frame at a smaller size (a GFX
shot at 1:1 still embeds the full 4:3 frame), so they apply the geometry
themselves. `develop_pyramid::frame_preview` builds a `Framing` on the
display-oriented preview with the in-camera aspect, from the archive's
`photo_metadata` (or the inspection, for stand-ins), as the default crop,
and samples it bilinearly through `output_to_stored`; it returns `None` when
nothing changes. Because the crop is normalised, the preview and the
developed frame select the same region; only the camera's own few pixels of
framing difference remain. The thumbnail cache keeps the whole frame, so an
edit never rewrites it. The Library frames each decoded grid thumbnail on its
decode thread and keys the decoded image by the cache key plus the framing,
so a re-framed photo is decoded anew while its previous image stays on
screen. It learns a photo's committed geometry from the archive
(`EditCatalog::committed_settings`) for edited photos when rows load, after
its own paste, sync, undo and redo, and from Develop on each committed step
of the open photo (crop, rotate, paste, undo, redo, reload). Develop's
stand-in requests carry the photo's committed geometry; a stand-in framed
under another geometry is dropped and decoded again. Once a photo has
develop edits beyond its geometry, its thumbnail is rendered instead (see
[Developed thumbnails](developed-thumbnails.md#developed-thumbnails-108)).
