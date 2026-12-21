//! The crop tool in Develop (#61).
//!
//! [`CropSession`] is the Slint-free part: a [`CropTool`] plus the mapping
//! between the screen and the tool square the view shows while cropping.
//! The `impl Editor` block connects it to the edit controller (every tool
//! change is a live preview; Done commits one "Crop" step, Cancel drops
//! it) and to the Develop view's crop-tool frame mode, and
//! [`install_callbacks`] routes `CropState` input here.
//!
//! Typed aspect ratios (#93) apply like presets; saved ones are an app
//! preference ([`CropPresets`]), kept in a small text file next to the
//! catalog, not per photo.
//!
//! The corrections the crop must stay inside apply in the tool too (#170):
//! Transform's Vertical and Horizontal, Lens's Distortion and its profile
//! corrections checkbox preview into the open tool, which refits the crop
//! to the new warp from where the interaction started (as straightening
//! does) and stays open; Done commits them with the crop, Cancel takes
//! them back. Every other Develop control commits the crop and closes the
//! tool first. Reset Geometry (#169) resets the tool's whole framing, as
//! one change of the session.
//!
//! The view fits the photo as the tool shows it, turned and corrected
//! (#142), not the whole tool square: the largest extent seen this
//! session, so it does not breathe as the angle goes back and forth. It
//! holds still while a handle, the straighten slider, the ruler or a
//! guide is dragged and glides to the new fit on release. It zooms and
//! pans like Develop's view.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use develop_pyramid::{AspectPreset, CropHit, CropTool, CustomAspect, RectF, ViewState};
use develop_settings::ControlId;
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::edits::Change;
use crate::{AppWindow, CropState, DropdownItem, Editor};

/// The composition overlays over the crop (#177), in the order O cycles
/// them.
pub const OVERLAYS: [&str; 5] = ["thirds", "grid", "golden", "diagonals", "none"];

/// The overlay after `current` in [`OVERLAYS`].
pub fn next_overlay(current: &str) -> &'static str {
    let index = OVERLAYS.iter().position(|overlay| *overlay == current);
    OVERLAYS[index.map_or(0, |index| (index + 1) % OVERLAYS.len())]
}

/// Half the side of the square around a handle that grabs it, in logical
/// pixels.
const HANDLE_REACH: f64 = 8.0;

/// How far past the handles' reach the rotate zone outside the crop (#186)
/// is always on screen, in logical pixels: the crop tool's Fit keeps
/// [`FIT_MARGIN`] clear around the photo, so even a whole-frame crop has
/// room around its corners to grab and turn it.
pub const ROTATE_BAND: f64 = 20.0;

/// Logical pixels the crop tool's view keeps clear around the photo at Fit
/// and when panned to its edge (#142): the handles' reach and the rotate
/// band beyond it.
pub const FIT_MARGIN: f64 = HANDLE_REACH + ROTATE_BAND;

/// What the overlay shows.
#[derive(Clone, Debug, PartialEq)]
pub struct CropOverlay {
    /// The crop on screen, physical pixels.
    pub rect: RectF,
    pub preset: AspectPreset,
    pub portrait: bool,
    /// Whether the ratio holds while a handle is dragged.
    pub locked: bool,
    pub straighten: f32,
    pub changed: bool,
}

/// One crop tool session on the open photo.
#[derive(Debug)]
pub struct CropSession {
    tool: CropTool,
    /// Every extent of the photo the view has had to show this session,
    /// tool pixels.
    seen: Option<RectF>,
}

impl CropSession {
    pub fn new(tool: CropTool) -> Self {
        Self { tool, seen: None }
    }

    /// What the view fits now (#142): the photo's extent, grown to every
    /// extent seen this session; `None` while a drag or a straighten holds
    /// the view still.
    pub fn view_fit(&mut self) -> Option<RectF> {
        let bounds = self.tool.view_bounds();
        let seen = self.seen.map_or(bounds, |seen| seen.union(bounds));
        self.seen = Some(seen);
        (!self.tool.is_dragging() && !self.tool.is_straightening()).then_some(seen)
    }

    /// Fits the photo as it is now from here on: it turned a quarter, or
    /// went back to the whole frame.
    pub fn forget_fit(&mut self) {
        self.seen = None;
    }

    pub fn tool(&self) -> &CropTool {
        &self.tool
    }

    pub fn tool_mut(&mut self) -> &mut CropTool {
        &mut self.tool
    }

    /// The overlay for `view` (the crop tool's view of the tool square).
    pub fn overlay(&self, view: &ViewState) -> CropOverlay {
        let rect = self.tool.crop_rect();
        let a = view.image_to_screen((rect.x0, rect.y0));
        let b = view.image_to_screen((rect.x1, rect.y1));
        CropOverlay {
            rect: RectF::from_corners(a, b),
            preset: self.tool.preset(),
            portrait: self.tool.is_portrait(),
            locked: self.tool.is_locked(),
            straighten: self.tool.straighten_degrees(),
            changed: self.tool.is_changed(),
        }
    }

    fn tolerance(view: &ViewState, scale_factor: f64) -> f64 {
        HANDLE_REACH * scale_factor / view.zoom().max(1e-9)
    }

    /// What the pointer at `screen` (physical pixels) is over.
    pub fn hover(&self, view: &ViewState, screen: (f64, f64), scale_factor: f64) -> CropHit {
        self.tool.hit(
            view.screen_to_image(screen),
            Self::tolerance(view, scale_factor),
        )
    }

    pub fn pointer_down(
        &mut self,
        view: &ViewState,
        screen: (f64, f64),
        scale_factor: f64,
    ) -> CropHit {
        self.tool.begin_drag(
            view.screen_to_image(screen),
            Self::tolerance(view, scale_factor),
        )
    }

    /// Continues a drag; returns whether the crop or angle changed.
    pub fn pointer_move(&mut self, view: &ViewState, screen: (f64, f64)) -> bool {
        self.tool.is_dragging() && self.tool.drag_to(view.screen_to_image(screen))
    }

    pub fn pointer_up(&mut self) {
        self.tool.end_drag();
    }
}

/// The user's saved aspect ratios (#93), in the order they were saved.
#[derive(Debug, Default)]
pub struct CropPresets {
    path: Option<PathBuf>,
    saved: Vec<CustomAspect>,
}

impl CropPresets {
    /// At most this many are kept; saving another drops the oldest.
    pub const MAX_SAVED: usize = 12;

    /// Where the presets of the catalog at `catalog` are kept.
    pub fn path_for(catalog: &Path) -> PathBuf {
        let mut name = catalog.file_name().unwrap_or_default().to_os_string();
        name.push(".crop-presets");
        catalog.with_file_name(name)
    }

    /// The presets kept at `path`; none when it is missing or unreadable.
    pub fn load(path: Option<PathBuf>) -> Self {
        let saved = path
            .as_deref()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map(|text| Self::parse(&text))
            .unwrap_or_default();
        Self { path, saved }
    }

    /// One ratio per line; unreadable lines, built-in ratios and repeats
    /// are skipped.
    pub fn parse(text: &str) -> Vec<CustomAspect> {
        let mut saved = Vec::new();
        for aspect in text.lines().filter_map(CustomAspect::parse) {
            if matches!(aspect.preset(), AspectPreset::Custom(_)) && !saved.contains(&aspect) {
                saved.push(aspect);
            }
        }
        let excess = saved.len().saturating_sub(Self::MAX_SAVED);
        saved.drain(..excess);
        saved
    }

    pub fn to_text(&self) -> String {
        self.saved
            .iter()
            .map(|aspect| aspect.label() + "\n")
            .collect()
    }

    pub fn saved(&self) -> &[CustomAspect] {
        &self.saved
    }

    /// Saves `aspect` unless it is built in or already saved; returns
    /// whether the list changed.
    pub fn add(&mut self, aspect: CustomAspect) -> bool {
        if !matches!(aspect.preset(), AspectPreset::Custom(_)) || self.saved.contains(&aspect) {
            return false;
        }
        if self.saved.len() == Self::MAX_SAVED {
            self.saved.remove(0);
        }
        self.saved.push(aspect);
        self.write();
        true
    }

    /// Forgets `aspect`; returns whether it was saved.
    pub fn remove(&mut self, aspect: CustomAspect) -> bool {
        let before = self.saved.len();
        self.saved.retain(|saved| *saved != aspect);
        let removed = self.saved.len() != before;
        if removed {
            self.write();
        }
        removed
    }

    fn write(&self) {
        let Some(path) = &self.path else { return };
        if let Err(error) = std::fs::write(path, self.to_text()) {
            eprintln!(
                "crop: could not remember the aspect presets in {}: {error}",
                path.display()
            );
        }
    }
}

/// The pointer shape for what it is over: outside the crop, where a drag
/// turns it about its centre, the rotate pointer the viewport draws
/// (#186).
pub fn cursor(hit: CropHit) -> &'static str {
    match hit {
        CropHit::Corner(0 | 2) => "nwse",
        CropHit::Corner(_) => "nesw",
        CropHit::Edge(0 | 2) => "ns",
        CropHit::Edge(_) => "ew",
        CropHit::Inside => "move",
        CropHit::Outside => "rotate",
    }
}

/// Whether the crop tool applies control `id` itself while it is open
/// (#170): the corrections that change the frame the crop must stay inside.
pub(crate) fn is_crop_correction(id: &str) -> bool {
    [
        ControlId::PERSPECTIVE_VERTICAL,
        ControlId::PERSPECTIVE_HORIZONTAL,
        ControlId::DISTORTION,
    ]
    .iter()
    .any(|control| control.as_str() == id)
}

impl Editor {
    pub(crate) fn cropping(&self) -> bool {
        self.crop.borrow().is_some()
    }

    /// Previews correction control `id` (Vertical, Horizontal or
    /// Distortion) at `value` in the open crop tool (#170), as part of an
    /// interaction [`Self::end_crop_correction`] ends. Returns `false`,
    /// doing nothing, when the tool is closed or `id` is no correction.
    pub(crate) fn crop_correction(&self, id: &str, value: f32) -> bool {
        if !self.cropping() || !is_crop_correction(id) {
            return false;
        }
        let Some(value) = develop_settings::control(id).and_then(|spec| spec.normalize(value))
        else {
            return true;
        };
        self.edit_crop(|session| {
            // The guides stay on their content, now off their axes.
            self.guides.borrow_mut().turned(session.tool_mut());
            let tool = session.tool_mut();
            let geometry = tool.geometry();
            let degrees = tool.straighten_degrees();
            if id == ControlId::PERSPECTIVE_VERTICAL.as_str() {
                tool.set_perspective(value, geometry.perspective_horizontal, degrees);
            } else if id == ControlId::PERSPECTIVE_HORIZONTAL.as_str() {
                tool.set_perspective(geometry.perspective_vertical, value, degrees);
            } else {
                tool.set_lens_corrections(value, geometry.profile_corrections);
            }
            tool.geometry() != geometry
        });
        true
    }

    /// Ends a correction interaction in the open crop tool (a slider
    /// released): the view glides to the new fit. Returns `false` when the
    /// tool is closed or `id` is no correction.
    pub(crate) fn end_crop_correction(&self, id: &str) -> bool {
        if !self.cropping() || !is_crop_correction(id) {
            return false;
        }
        self.edit_crop(|session| {
            session.tool_mut().end_straighten();
            false
        });
        true
    }

    /// Turns the lens profile corrections on or off in the open crop tool
    /// (#170); returns `false` when it is closed.
    pub(crate) fn crop_profile_corrections(&self, enabled: bool) -> bool {
        if !self.cropping() {
            return false;
        }
        self.edit_crop(|session| {
            self.guides.borrow_mut().turned(session.tool_mut());
            let tool = session.tool_mut();
            let geometry = tool.geometry();
            tool.set_lens_corrections(geometry.distortion, enabled);
            tool.end_straighten();
            tool.geometry() != geometry
        });
        true
    }

    /// Reset Geometry (#169) of the open photo: the crop, aspect, angle,
    /// ruler line, guides, perspective and manual distortion back to as
    /// shot and the lens profile back on, keeping the quarter turns, flip
    /// and every other setting. In the crop tool it is part of the session,
    /// which stays open (Done commits it with the crop as one "Crop" step,
    /// Cancel takes it back); otherwise it is one "Reset Geometry" step.
    /// Returns whether anything changed.
    pub(crate) fn reset_geometry(&self) -> bool {
        if self.refuse_paused_edit() {
            return false;
        }
        if self.cropping() {
            let had_guides = !self.guides.borrow().guides().is_empty();
            self.end_ruler();
            self.forget_guides(false);
            let mut changed = had_guides;
            self.edit_crop(|session| {
                let before = session.tool().geometry();
                session.tool_mut().reset_geometry();
                session.forget_fit();
                changed |= session.tool().geometry() != before;
                true
            });
            return changed;
        }
        self.settle_spots();
        self.settle_masks();
        let change = self.edits.borrow_mut().reset_geometry();
        self.apply(Ok(change));
        change == Change::Committed
    }

    fn scale_factor(&self) -> f64 {
        self.app
            .upgrade()
            .map_or(1.0, |app| f64::from(app.window().scale_factor()))
    }

    /// Opens the crop tool on the open photo, once it is developed (not
    /// while comparing).
    pub(crate) fn open_crop(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        if self.cropping() || self.comparing() || !app.get_controls_enabled() {
            return;
        }
        let Some((stored, exif, default_crop)) = self.develop.crop_source() else {
            return;
        };
        // One tool at a time (#131).
        self.finish_spots();
        self.finish_masks();
        let dropped = self.edits.borrow_mut().cancel_preview();
        if dropped.needs_render() {
            self.apply(Ok(dropped));
        }
        if self.before.get() {
            self.set_before(&app, false);
            self.render(&app);
        }
        let geometry = self.edits.borrow().geometry();
        let mut tool =
            CropTool::with_lens(stored, exif, geometry, default_crop, self.develop.lens());
        tool.recognise(self.crop_presets.borrow().saved());
        *self.crop.borrow_mut() = Some(CropSession::new(tool));
        // The photo's guides, kept with its edit (#136), shown again when
        // guided mode is.
        self.guides
            .borrow_mut()
            .restore(self.edits.borrow().guides());
        self.develop.set_crop_mode(true);
        self.fit_crop_view(false);
        app.global::<CropState>().set_active(true);
        self.publish_crop();
    }

    /// Fits the crop tool's view to the photo (#142), unless a drag or a
    /// straighten holds it still; `ease` glides there.
    fn fit_crop_view(&self, ease: bool) {
        let fit = self
            .crop
            .borrow_mut()
            .as_mut()
            .and_then(CropSession::view_fit);
        if let Some(bounds) = fit {
            self.develop.set_crop_fit(bounds, ease);
        }
    }

    /// Closes the crop tool, recording its changes (see
    /// [`Self::finish_crop_tool`]), and commits a spot or Masks tool drag
    /// in flight (#131, #198), which stays open. Returns whether the crop tool was open.
    /// Called before anything else edits the photo or leaves it.
    pub(crate) fn finish_crop(&self) -> bool {
        self.settle_spots();
        self.settle_masks();
        self.finish_crop_tool()
    }

    /// Closes the crop tool, recording its changes, with its guides (#136),
    /// as one "Crop" step. Returns whether it was open.
    pub(crate) fn finish_crop_tool(&self) -> bool {
        if self.cropping() && self.refuse_paused_edit() {
            self.crop.borrow_mut().take();
            self.close_crop();
            return true;
        }
        let Some(mut session) = self.crop.borrow_mut().take() else {
            return false;
        };
        let guides = {
            let mut guides = self.guides.borrow_mut();
            // A guide being dragged goes back, with the correction.
            guides.leave(session.tool_mut());
            guides.kept()
        };
        let change = {
            let mut edits = self.edits.borrow_mut();
            let framed = if session.tool().is_changed() {
                edits.preview_geometry(session.tool().geometry()).map(drop)
            } else {
                Ok(())
            };
            framed.map(|()| {
                edits.preview_guides(guides);
                // Records nothing, and drops the preview, when neither the
                // framing nor the guides changed.
                match edits.commit("Crop") {
                    Change::None => edits.cancel_preview(),
                    change => change,
                }
            })
        };
        self.close_crop();
        self.apply(change);
        true
    }

    /// Closes the crop tool, discarding its changes.
    pub(crate) fn cancel_crop(&self) {
        if self.crop.borrow_mut().take().is_none() {
            return;
        }
        let change = self.edits.borrow_mut().cancel_preview();
        self.close_crop();
        self.apply(Ok(change));
    }

    fn close_crop(&self) {
        self.end_ruler();
        self.forget_guides(true);
        self.develop.set_crop_mode(false);
        if let Some(app) = self.app.upgrade() {
            let state = app.global::<CropState>();
            state.set_active(false);
            state.set_custom_open(false);
            // The panel goes, and with it the ratio field if it had focus.
            app.invoke_focus_current();
        }
    }

    /// Runs `change` on the open tool and previews the result.
    pub(crate) fn edit_crop(&self, change: impl FnOnce(&mut CropSession) -> bool) {
        if self.refuse_paused_edit() {
            return;
        }
        let geometry = {
            let mut crop = self.crop.borrow_mut();
            let Some(session) = crop.as_mut() else {
                return;
            };
            if !change(session) {
                drop(crop);
                self.fit_crop_view(true);
                self.publish_crop();
                return;
            }
            session.tool().geometry()
        };
        let preview = self.edits.borrow_mut().preview_geometry(geometry);
        self.apply(preview);
        self.fit_crop_view(true);
        self.publish_crop();
    }

    pub(crate) fn restore_crop_after_refusal(&self) {
        if !self.cropping() {
            return;
        }
        let Some((stored, exif, default_crop)) = self.develop.crop_source() else {
            self.cancel_crop();
            return;
        };
        let edits = self.edits.borrow();
        let mut tool = CropTool::with_lens(
            stored,
            exif,
            edits.geometry(),
            default_crop,
            self.develop.lens(),
        );
        tool.recognise(self.crop_presets.borrow().saved());
        *self.crop.borrow_mut() = Some(CropSession::new(tool));
        self.end_ruler();
        self.guides.borrow_mut().restore(edits.guides());
        drop(edits);
        self.fit_crop_view(true);
        self.publish_crop();
    }

    /// Publishes the overlay for the current view.
    pub fn publish_crop(&self) {
        if let Some(view) = self.develop.view_state() {
            self.publish_crop_for(&view);
        }
    }

    pub(crate) fn publish_crop_for(&self, view: &ViewState) {
        let (Some(app), Some(session)) = (
            self.app.upgrade(),
            self.crop
                .borrow()
                .as_ref()
                .map(|session| session.overlay(view)),
        ) else {
            return;
        };
        let state = app.global::<CropState>();
        state.set_x0(session.rect.x0 as f32);
        state.set_y0(session.rect.y0 as f32);
        state.set_x1(session.rect.x1 as f32);
        state.set_y1(session.rect.y1 as f32);
        state.set_preset(session.preset.label().into());
        state.set_portrait(session.portrait);
        state.set_locked(session.locked);
        state.set_straighten(session.straighten);
        state.set_changed(session.changed);
        self.publish_guides_for(view);
        self.publish_ruler_for(Some(view));
    }

    /// The crop tool's view for `ui.inspect` (#142): its zoom, the bounds
    /// Fit frames (tool pixels) and where they and the photo are on screen
    /// (physical viewport pixels).
    pub fn inspect_crop_view(&self) -> Option<serde_json::Value> {
        let view = self.develop.view_state()?;
        let photo = self.crop.borrow().as_ref()?.tool().view_bounds();
        let round = |value: f64| (value * 10.0).round() / 10.0;
        let rect = |rect: RectF| {
            serde_json::json!([
                round(rect.x0),
                round(rect.y0),
                round(rect.x1),
                round(rect.y1)
            ])
        };
        let on_screen = |bounds: RectF| {
            rect(RectF::from_corners(
                view.image_to_screen((bounds.x0, bounds.y0)),
                view.image_to_screen((bounds.x1, bounds.y1)),
            ))
        };
        let (width, height) = view.viewport();
        Some(serde_json::json!({
            "zoom": view.zoom(),
            "fit": view.is_fit(),
            "viewport": [width, height],
            "fit_rect": rect(view.bounds()),
            "fit_rect_on_screen": on_screen(view.bounds()),
            "photo_on_screen": on_screen(photo),
        }))
    }

    /// Publishes the saved aspect ratios' labels, to the aspect dropdown
    /// and to `crop.preset`'s choices.
    fn publish_saved_presets(&self) {
        let presets = self.crop_presets.borrow();
        self.commands.set_param_kind(
            "crop.preset",
            "preset",
            crate::commands::develop::crop_preset_choices(presets.saved()),
        );
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let items = aspect_items(presets.saved());
        drop(presets);
        app.global::<CropState>()
            .set_aspect_items(ModelRc::new(VecModel::from(items)));
    }

    /// Locks the crop's ratio as it is, or lets it change freely
    /// (`crop.lock`); `None` toggles.
    pub(crate) fn lock_crop(&self, locked: Option<bool>) {
        let saved = self.crop_presets.borrow().saved().to_vec();
        self.edit_crop(|session| {
            let tool = session.tool_mut();
            if locked.unwrap_or(!tool.is_locked()) {
                tool.lock(&saved);
            } else {
                tool.unlock();
            }
            // The crop itself does not change.
            false
        });
    }

    /// Applies a typed ratio (#93), and saves it when `save`; returns
    /// whether `text` was a ratio. Keyboard focus goes back to Develop so
    /// Enter, Esc and X act on the tool again.
    pub(crate) fn apply_custom(&self, text: &str, save: bool) -> bool {
        let Some(typed) = CustomAspect::parse(text) else {
            return false;
        };
        // An equal saved ratio keeps its label, so its button lights up.
        let aspect = self
            .crop_presets
            .borrow()
            .saved()
            .iter()
            .copied()
            .find(|saved| *saved == typed)
            .unwrap_or(typed);
        if save && self.crop_presets.borrow_mut().add(aspect) {
            self.publish_saved_presets();
        }
        self.edit_crop(|session| {
            session.tool_mut().set_preset(aspect.preset());
            true
        });
        self.focus_develop();
        true
    }

    /// Forgets a saved ratio; returns whether `label` was one.
    pub(crate) fn remove_preset(&self, label: &str) -> bool {
        let removed = CustomAspect::parse(label)
            .is_some_and(|aspect| self.crop_presets.borrow_mut().remove(aspect));
        if removed {
            self.publish_saved_presets();
        }
        removed
    }

    fn focus_develop(&self) {
        if let Some(app) = self.app.upgrade() {
            app.invoke_focus_current();
        }
    }

    /// Quarter turns: of the tool's crop while it is open, else one step.
    pub fn rotate(&self, clockwise: bool) {
        if self.cropping() {
            // The guides are kept as shot: they turn with the photo.
            self.edit_crop(|session| {
                self.guides.borrow_mut().turned(session.tool_mut());
                session.tool_mut().rotate(clockwise);
                session.forget_fit();
                true
            });
        } else if self
            .app
            .upgrade()
            .is_some_and(|app| app.get_controls_enabled())
        {
            let change = self.edits.borrow_mut().rotate(clockwise);
            self.apply(Ok(change));
        }
    }

    pub fn flip(&self) {
        if self.cropping() {
            self.edit_crop(|session| {
                self.guides.borrow_mut().turned(session.tool_mut());
                session.tool_mut().flip();
                true
            });
        } else if self
            .app
            .upgrade()
            .is_some_and(|app| app.get_controls_enabled())
        {
            let change = self.edits.borrow_mut().flip_horizontal();
            self.apply(Ok(change));
        }
    }

    fn crop_pointer_down(&self, screen: (f64, f64)) {
        if self.refuse_paused_edit() {
            return;
        }
        let Some(view) = self.develop.view_state() else {
            return;
        };
        self.develop.hover(screen);
        // Back from the ratio field, so Enter commits the crop.
        self.focus_develop();
        let scale = self.scale_factor();
        let hit = match self.crop.borrow_mut().as_mut() {
            Some(session) => session.pointer_down(&view, screen, scale),
            None => return,
        };
        if let Some(app) = self.app.upgrade() {
            app.global::<CropState>().set_cursor(cursor(hit).into());
        }
    }

    fn crop_pointer_move(&self, screen: (f64, f64)) {
        let Some(view) = self.develop.view_state() else {
            return;
        };
        self.develop.hover(screen);
        let dragging = self
            .crop
            .borrow()
            .as_ref()
            .is_some_and(|session| session.tool().is_dragging());
        if dragging {
            self.edit_crop(|session| session.pointer_move(&view, screen));
            return;
        }
        let hover = self
            .crop
            .borrow()
            .as_ref()
            .map(|session| session.hover(&view, screen, self.scale_factor()));
        if let (Some(app), Some(hit)) = (self.app.upgrade(), hover) {
            app.global::<CropState>().set_cursor(cursor(hit).into());
        }
    }

    fn crop_pointer_up(&self) {
        if self.refuse_paused_edit() {
            return;
        }
        if let Some(session) = self.crop.borrow_mut().as_mut() {
            session.pointer_up();
        }
        self.fit_crop_view(true);
        self.publish_crop();
    }
}

/// The aspect dropdown's choices (#177): the built-in presets, the user's
/// saved ratios (removable), then the typed ratio field.
pub fn aspect_items(saved: &[CustomAspect]) -> Vec<DropdownItem> {
    let item = |label: String, removable| DropdownItem {
        id: label.to_lowercase().replace(' ', "_").into(),
        label: label.into(),
        removable,
    };
    AspectPreset::ALL
        .into_iter()
        .map(|preset| item(preset.label(), false))
        .chain(saved.iter().map(|aspect| item(aspect.label(), true)))
        .chain([DropdownItem {
            label: "Custom…".into(),
            id: "custom".into(),
            removable: false,
        }])
        .collect()
}

/// Routes `CropState` callbacks to `editor`.
pub fn install_callbacks(app: &AppWindow, editor: &Rc<Editor>) {
    let state = app.global::<CropState>();
    editor.publish_saved_presets();
    crate::ruler::install_callbacks(app, editor);
    crate::guides::install_callbacks(app, editor);
    crate::spots::install_callbacks(app, editor);
    crate::masks::install_callbacks(app, editor);
    crate::mask_presets::install(app, editor);
    let weak = Rc::downgrade(editor);
    state.on_toggle(move || {
        if let Some(editor) = weak.upgrade()
            && !editor.finish_crop()
        {
            editor.open_crop();
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_done(move || {
        if let Some(editor) = weak.upgrade() {
            editor.finish_crop();
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_cancel(move || {
        if let Some(editor) = weak.upgrade() {
            editor.cancel_crop();
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_pointer_down(move |x, y| {
        if let Some(editor) = weak.upgrade() {
            editor.crop_pointer_down((f64::from(x), f64::from(y)));
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_pointer_move(move |x, y| {
        if let Some(editor) = weak.upgrade() {
            editor.crop_pointer_move((f64::from(x), f64::from(y)));
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_pointer_up(move |_, _| {
        if let Some(editor) = weak.upgrade() {
            editor.crop_pointer_up();
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_set_preset(move |label| {
        let (Some(editor), Some(preset)) = (weak.upgrade(), AspectPreset::from_label(&label))
        else {
            return;
        };
        editor.edit_crop(|session| {
            session.tool_mut().set_preset(preset);
            true
        });
    });
    let weak = Rc::downgrade(editor);
    state.on_apply_custom(move |text| {
        weak.upgrade()
            .is_some_and(|editor| editor.apply_custom(&text, false))
    });
    let weak = Rc::downgrade(editor);
    state.on_save_custom(move |text| {
        weak.upgrade()
            .is_some_and(|editor| editor.apply_custom(&text, true))
    });
    let weak = Rc::downgrade(editor);
    state.on_remove_preset(move |label| {
        if let Some(editor) = weak.upgrade() {
            editor.remove_preset(&label);
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_leave_field(move || {
        if let Some(editor) = weak.upgrade() {
            editor.focus_develop();
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_swap(move || {
        if let Some(editor) = weak.upgrade() {
            editor.edit_crop(|session| {
                session.tool_mut().swap_orientation();
                true
            });
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_straighten_changed(move |degrees| {
        if let Some(editor) = weak.upgrade() {
            editor.edit_crop(|session| {
                session.tool_mut().set_straighten(degrees);
                true
            });
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_straighten_released(move || {
        if let Some(editor) = weak.upgrade() {
            editor.edit_crop(|session| {
                session.tool_mut().end_straighten();
                false
            });
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_straighten_reset(move || {
        if let Some(editor) = weak.upgrade() {
            editor.edit_crop(|session| {
                let tool = session.tool_mut();
                tool.set_straighten(0.0);
                tool.end_straighten();
                true
            });
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_rotate(move |clockwise| {
        if let Some(editor) = weak.upgrade() {
            editor.rotate(clockwise);
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_flip(move || {
        if let Some(editor) = weak.upgrade() {
            editor.flip();
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_reset(move || {
        if let Some(editor) = weak.upgrade() {
            editor.forget_guides(false);
            editor.edit_crop(|session| {
                session.tool_mut().reset();
                session.forget_fit();
                true
            });
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_reset_geometry(move || {
        if let Some(editor) = weak.upgrade() {
            editor.reset_geometry();
        }
    });
    let weak = Rc::downgrade(editor);
    editor.develop.set_view_listener(move |view| {
        let Some(editor) = weak.upgrade() else {
            return;
        };
        if editor.cropping() {
            editor.publish_crop_for(view);
        }
        if editor.spotting() {
            editor.publish_spots();
        }
        if editor.masking() {
            editor.publish_masks();
        }
    });
}

#[cfg(test)]
mod tests {
    use develop_pyramid::Orientation;
    use image_domain::Geometry;

    use super::*;

    fn session() -> (CropSession, ViewState) {
        let tool = CropTool::new((6000, 4000), Orientation::NORMAL, Geometry::default(), None);
        let side = tool.tool_size();
        (CropSession::new(tool), ViewState::new(side, (800, 800)))
    }

    #[test]
    fn the_overlay_maps_the_crop_onto_the_fitted_tool_view() {
        let (session, view) = session();
        let overlay = session.overlay(&view);
        // A 6000 x 4000 frame in a 7212 square shown in 800 px.
        let scale = 800.0 / 7212.0;
        assert!((overlay.rect.width() - 6000.0 * scale).abs() < 1.0);
        assert!((overlay.rect.height() - 4000.0 * scale).abs() < 1.0);
        assert!((overlay.rect.center().0 - 400.0).abs() < 1.0);
        assert_eq!(overlay.preset, AspectPreset::Original);
        assert!(!overlay.changed);
    }

    #[test]
    fn dragging_a_corner_on_screen_crops_and_outside_straightens() {
        let (mut session, view) = session();
        let rect = session.overlay(&view).rect;
        let corner = (rect.x0, rect.y0);
        assert_eq!(session.pointer_down(&view, corner, 2.0), CropHit::Corner(0));
        assert!(session.pointer_move(&view, (corner.0 + 100.0, corner.1 + 100.0)));
        session.pointer_up();
        let cropped = session.overlay(&view);
        assert!(cropped.changed);
        assert!(cropped.rect.width() < rect.width() - 50.0);
        assert!(session.tool().geometry().crop.is_some());

        // Outside the crop, a drag around its centre turns the photo.
        let outside = (cropped.rect.x1 + 40.0, cropped.rect.center().1);
        assert_eq!(session.pointer_down(&view, outside, 2.0), CropHit::Outside);
        session.pointer_move(&view, (outside.0, outside.1 + 30.0));
        session.pointer_up();
        assert!(session.tool().straighten_degrees() > 1.0);
    }

    #[test]
    fn saved_ratios_round_trip_skip_built_ins_and_repeats_and_are_capped() {
        let folder = std::env::temp_dir().join(format!("crop-presets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("folder");
        let path = CropPresets::path_for(&folder.join("catalog.sqlite3"));
        assert_eq!(path, folder.join("catalog.sqlite3.crop-presets"));
        let ratio = |text: &str| CustomAspect::parse(text).expect("a ratio");
        let labels = |presets: &CropPresets| {
            presets
                .saved()
                .iter()
                .map(|a| a.label())
                .collect::<Vec<_>>()
        };

        let mut presets = CropPresets::load(Some(path.clone()));
        assert!(presets.saved().is_empty(), "nothing saved yet");
        assert!(presets.add(ratio("2.39:1")));
        assert!(!presets.add(ratio("239:100")), "already saved");
        assert!(!presets.add(ratio("3:2")), "built in");
        assert!(presets.add(ratio("1.85:1")));
        assert_eq!(
            labels(&CropPresets::load(Some(path.clone()))),
            ["2.39:1", "1.85:1"]
        );
        assert!(presets.remove(ratio("100:239")), "either orientation");
        assert!(!presets.remove(ratio("2.39:1")));
        assert_eq!(std::fs::read_to_string(&path).expect("file"), "1.85:1\n");

        let parsed = CropPresets::parse("junk\n3:2\n2.2:1\n11:5\n\n 6:17 \n");
        let parsed: Vec<String> = parsed.iter().map(|a| a.label()).collect();
        assert_eq!(parsed, ["2.2:1", "6:17"]);

        let mut full = CropPresets::default();
        for n in (8..=22).filter(|n| n % 7 != 0) {
            assert!(full.add(ratio(&format!("{n}:7"))));
        }
        assert_eq!(full.saved().len(), CropPresets::MAX_SAVED);
        assert_eq!(full.saved()[0].label(), "9:7", "the oldest went");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn the_pointer_shape_follows_what_it_is_over() {
        assert_eq!(cursor(CropHit::Corner(0)), "nwse");
        assert_eq!(cursor(CropHit::Corner(1)), "nesw");
        assert_eq!(cursor(CropHit::Edge(1)), "ew");
        assert_eq!(cursor(CropHit::Edge(2)), "ns");
        assert_eq!(cursor(CropHit::Inside), "move");
        assert_eq!(cursor(CropHit::Outside), "rotate");
    }
}
