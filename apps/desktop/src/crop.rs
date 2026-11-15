//! The crop tool in Develop (#61).
//!
//! [`CropSession`] is the Slint-free part: a [`CropTool`] plus the mapping
//! between the screen and the tool square the view shows while cropping.
//! The `impl Editor` block connects it to the edit controller (every tool
//! change is a live preview; Done commits one "Crop" step, Cancel drops
//! it) and to the Develop view's crop-tool frame mode, and
//! [`install_callbacks`] routes `CropState` input here.

use std::rc::Rc;

use develop_pyramid::{AspectPreset, CropHit, CropTool, RectF, ViewState};
use slint::ComponentHandle;

use crate::{AppWindow, CropState, Editor};

/// Half the side of the square around a handle that grabs it, in logical
/// pixels.
const HANDLE_REACH: f64 = 8.0;

/// What the overlay shows.
#[derive(Clone, Debug, PartialEq)]
pub struct CropOverlay {
    /// The crop on screen, physical pixels.
    pub rect: RectF,
    pub preset: AspectPreset,
    pub portrait: bool,
    pub straighten: f32,
    pub changed: bool,
}

/// One crop tool session on the open photo.
#[derive(Debug)]
pub struct CropSession {
    tool: CropTool,
}

impl CropSession {
    pub fn new(tool: CropTool) -> Self {
        Self { tool }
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

/// The pointer shape for what it is over.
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

impl Editor {
    pub(crate) fn cropping(&self) -> bool {
        self.crop.borrow().is_some()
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
        let dropped = self.edits.borrow_mut().cancel_preview();
        if dropped.needs_render() {
            self.apply(Ok(dropped));
        }
        if self.before.get() {
            self.set_before(&app, false);
            self.render(&app);
        }
        let geometry = self.edits.borrow().geometry();
        *self.crop.borrow_mut() = Some(CropSession::new(CropTool::new(
            stored,
            exif,
            geometry,
            default_crop,
        )));
        self.develop.set_crop_mode(true);
        app.global::<CropState>().set_active(true);
        self.publish_crop();
    }

    /// Closes the crop tool, recording its changes as one "Crop" step.
    /// Returns whether it was open. Called before anything else edits the
    /// photo or leaves it.
    pub(crate) fn finish_crop(&self) -> bool {
        let Some(session) = self.crop.borrow_mut().take() else {
            return false;
        };
        let change = if session.tool().is_changed() {
            let mut edits = self.edits.borrow_mut();
            edits
                .preview_geometry(session.tool().geometry())
                .map(|_| edits.commit("Crop"))
        } else {
            Ok(self.edits.borrow_mut().cancel_preview())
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
        self.develop.set_crop_mode(false);
        if let Some(app) = self.app.upgrade() {
            app.global::<CropState>().set_active(false);
        }
    }

    /// Runs `change` on the open tool and previews the result.
    fn edit_crop(&self, change: impl FnOnce(&mut CropSession) -> bool) {
        let geometry = {
            let mut crop = self.crop.borrow_mut();
            let Some(session) = crop.as_mut() else {
                return;
            };
            if !change(session) {
                drop(crop);
                self.publish_crop();
                return;
            }
            session.tool().geometry()
        };
        let preview = self.edits.borrow_mut().preview_geometry(geometry);
        self.apply(preview);
        self.publish_crop();
    }

    /// Publishes the overlay for the current view.
    pub(crate) fn publish_crop(&self) {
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
        state.set_straighten(session.straighten);
        state.set_changed(session.changed);
    }

    /// Quarter turns: of the tool's crop while it is open, else one step.
    pub(crate) fn rotate(&self, clockwise: bool) {
        if self.cropping() {
            self.edit_crop(|session| {
                session.tool_mut().rotate(clockwise);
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

    pub(crate) fn flip(&self) {
        if self.cropping() {
            self.edit_crop(|session| {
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
        let Some(view) = self.develop.view_state() else {
            return;
        };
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
        if let Some(session) = self.crop.borrow_mut().as_mut() {
            session.pointer_up();
        }
    }
}

/// Routes `CropState` callbacks to `editor`.
pub fn install_callbacks(app: &AppWindow, editor: &Rc<Editor>) {
    let state = app.global::<CropState>();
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
            editor.edit_crop(|session| {
                session.tool_mut().reset();
                true
            });
        }
    });
    let weak = Rc::downgrade(editor);
    editor.develop.set_view_listener(move |view| {
        if let Some(editor) = weak.upgrade()
            && editor.cropping()
        {
            editor.publish_crop_for(view);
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
    fn the_pointer_shape_follows_what_it_is_over() {
        assert_eq!(cursor(CropHit::Corner(0)), "nwse");
        assert_eq!(cursor(CropHit::Corner(1)), "nesw");
        assert_eq!(cursor(CropHit::Edge(1)), "ew");
        assert_eq!(cursor(CropHit::Edge(2)), "ns");
        assert_eq!(cursor(CropHit::Inside), "move");
        assert_eq!(cursor(CropHit::Outside), "rotate");
    }
}
