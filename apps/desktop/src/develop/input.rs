//! Pointer, wheel, pinch and key input for the Develop viewport, independent
//! of Slint and of the GPU so it can be tested against a bare `ViewState`.

use develop_pyramid::{GestureAction, PointerGesture, ViewState, ZoomPreset};
use preview_service::develop::DevelopView;

/// Logical pixels a press may travel and still count as a click.
pub const CLICK_SLOP: f64 = 4.0;
/// Logical wheel pixels per doubling of the zoom. One mouse-wheel notch
/// (60 px in Slint's winit backend) zooms by about 15 %.
pub const WHEEL_PIXELS_PER_DOUBLING: f64 = 300.0;

/// What input can change: the Develop view, or a bare `ViewState` in tests.
pub trait ViewTarget {
    /// Viewport size in physical pixels, once an image is open.
    fn viewport(&self) -> Option<(f64, f64)>;
    fn pan(&mut self, dx: f64, dy: f64);
    fn zoom_at(&mut self, factor: f64, anchor: (f64, f64));
    fn toggle_at(&mut self, anchor: (f64, f64));
    fn apply_preset(&mut self, preset: ZoomPreset);
}

impl ViewTarget for ViewState {
    fn viewport(&self) -> Option<(f64, f64)> {
        Some(ViewState::viewport(self))
    }
    fn pan(&mut self, dx: f64, dy: f64) {
        ViewState::pan(self, dx, dy);
    }
    fn zoom_at(&mut self, factor: f64, anchor: (f64, f64)) {
        ViewState::zoom_at(self, factor, anchor);
    }
    fn toggle_at(&mut self, anchor: (f64, f64)) {
        ViewState::toggle_at(self, anchor);
    }
    fn apply_preset(&mut self, preset: ZoomPreset) {
        ViewState::apply_preset(self, preset);
    }
}

impl ViewTarget for DevelopView {
    fn viewport(&self) -> Option<(f64, f64)> {
        self.view().map(ViewState::viewport)
    }
    fn pan(&mut self, dx: f64, dy: f64) {
        DevelopView::pan(self, dx, dy);
    }
    fn zoom_at(&mut self, factor: f64, anchor: (f64, f64)) {
        DevelopView::zoom_at(self, factor, anchor);
    }
    fn toggle_at(&mut self, anchor: (f64, f64)) {
        DevelopView::toggle_at(self, anchor);
    }
    fn apply_preset(&mut self, preset: ZoomPreset) {
        DevelopView::apply_preset(self, preset);
    }
}

/// Click-versus-drag state and the last hover position. Positions are
/// physical viewport pixels.
#[derive(Debug)]
pub struct ViewInput {
    gesture: PointerGesture,
    hover: Option<(f64, f64)>,
    /// The white balance eyedropper is armed: a click picks instead of
    /// zooming (drags still pan).
    picking: bool,
    picked: Option<(f64, f64)>,
}

impl ViewInput {
    pub fn new(scale_factor: f32) -> Self {
        Self {
            gesture: PointerGesture::new(CLICK_SLOP * f64::from(scale_factor)),
            hover: None,
            picking: false,
            picked: None,
        }
    }

    pub fn set_picking(&mut self, picking: bool) {
        self.picking = picking;
        self.picked = None;
    }

    pub const fn is_picking(&self) -> bool {
        self.picking
    }

    /// The click made while picking, once.
    pub fn take_pick(&mut self) -> Option<(f64, f64)> {
        self.picked.take()
    }

    pub fn set_scale_factor(&mut self, scale_factor: f32) {
        self.gesture
            .set_threshold(CLICK_SLOP * f64::from(scale_factor));
    }

    pub fn pointer_down(&mut self, x: f64, y: f64) {
        self.hover = Some((x, y));
        self.gesture.press(x, y);
    }

    pub fn pointer_move(&mut self, target: &mut dyn ViewTarget, x: f64, y: f64) {
        self.hover = Some((x, y));
        let action = self.gesture.moved(x, y);
        self.act(target, action);
    }

    pub fn pointer_up(&mut self, target: &mut dyn ViewTarget, x: f64, y: f64) {
        self.hover = Some((x, y));
        let action = self.gesture.release(x, y);
        self.act(target, action);
    }

    pub fn pointer_cancel(&mut self) {
        self.gesture.cancel();
    }

    pub fn pointer_exit(&mut self) {
        if !self.gesture.is_pressed() {
            self.hover = None;
        }
    }

    /// Wheel zoom around the cursor; `delta_y` is in logical pixels,
    /// positive when the wheel turns away from the user.
    pub fn wheel(&mut self, target: &mut dyn ViewTarget, x: f64, y: f64, delta_y: f64) {
        self.hover = Some((x, y));
        if delta_y != 0.0 && delta_y.is_finite() {
            target.zoom_at((delta_y / WHEEL_PIXELS_PER_DOUBLING).exp2(), (x, y));
        }
    }

    /// Pinch zoom around the gesture centre by an incremental factor.
    pub fn pinch(&mut self, target: &mut dyn ViewTarget, factor: f64, x: f64, y: f64) {
        self.gesture.cancel();
        if factor.is_finite() && factor > 0.0 {
            target.zoom_at(factor, (x, y));
        }
    }

    pub fn preset(&mut self, target: &mut dyn ViewTarget, name: &str) {
        if let Some(preset) = ZoomPreset::from_name(name) {
            target.apply_preset(preset);
        }
    }

    /// Z: toggles Fit and 100 % at the pointer, or at the viewport centre
    /// when the pointer is outside the image.
    pub fn toggle_zoom(&mut self, target: &mut dyn ViewTarget) {
        let Some(viewport) = target.viewport() else {
            return;
        };
        let anchor = self.hover.unwrap_or((viewport.0 * 0.5, viewport.1 * 0.5));
        target.toggle_at(anchor);
    }

    fn act(&mut self, target: &mut dyn ViewTarget, action: GestureAction) {
        match action {
            GestureAction::None => {}
            GestureAction::Pan { dx, dy } => target.pan(dx, dy),
            GestureAction::Click { x, y } if self.picking => self.picked = Some((x, y)),
            GestureAction::Click { x, y } => target.toggle_at((x, y)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMAGE: (u32, u32) = (6000, 4000);
    const VIEWPORT: (u32, u32) = (1200, 800);

    fn fit() -> ViewState {
        ViewState::new(IMAGE, VIEWPORT)
    }

    fn close(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9
    }

    #[test]
    fn a_click_zooms_to_100_percent_keeping_the_clicked_pixel_under_the_pointer() {
        let mut view = fit();
        let mut input = ViewInput::new(2.0);
        let under = view.screen_to_image((300.0, 200.0));
        input.pointer_down(300.0, 200.0);
        // Within the slop (4 logical = 8 physical px) it stays a click.
        input.pointer_move(&mut view, 303.0, 201.0);
        input.pointer_up(&mut view, 303.0, 201.0);
        assert_eq!(view.zoom(), 1.0);
        assert!(close(view.screen_to_image((300.0, 200.0)), under));
        // A second click returns to Fit.
        input.pointer_down(10.0, 10.0);
        input.pointer_up(&mut view, 10.0, 10.0);
        assert!(view.is_fit());
    }

    #[test]
    fn a_drag_pans_and_never_zooms() {
        let mut view = fit();
        view.apply_preset(ZoomPreset::Full);
        let center = view.center();
        let mut input = ViewInput::new(1.0);
        input.pointer_down(600.0, 400.0);
        input.pointer_move(&mut view, 620.0, 410.0);
        input.pointer_move(&mut view, 650.0, 430.0);
        input.pointer_up(&mut view, 650.0, 430.0);
        assert_eq!(view.zoom(), 1.0);
        assert!(close(view.center(), (center.0 - 50.0, center.1 - 30.0)));

        // At Fit a drag does nothing at all: no zoom, no pan.
        let mut view = fit();
        input.pointer_down(600.0, 400.0);
        input.pointer_move(&mut view, 700.0, 400.0);
        input.pointer_up(&mut view, 700.0, 400.0);
        assert!(view.is_fit());
    }

    #[test]
    fn a_click_while_picking_is_a_pick_and_a_drag_still_pans() {
        let mut view = fit();
        view.apply_preset(ZoomPreset::Full);
        let center = view.center();
        let mut input = ViewInput::new(1.0);
        input.set_picking(true);
        input.pointer_down(300.0, 200.0);
        input.pointer_up(&mut view, 301.0, 200.0);
        assert_eq!(input.take_pick(), Some((300.0, 200.0)));
        assert_eq!(input.take_pick(), None);
        assert_eq!(view.zoom(), 1.0, "a pick never zooms");
        input.pointer_down(600.0, 400.0);
        input.pointer_move(&mut view, 650.0, 400.0);
        input.pointer_up(&mut view, 650.0, 400.0);
        assert_eq!(input.take_pick(), None);
        assert!(close(view.center(), (center.0 - 50.0, center.1)));
        input.set_picking(false);
        input.pointer_down(300.0, 200.0);
        input.pointer_up(&mut view, 300.0, 200.0);
        assert!(view.is_fit());
    }

    #[test]
    fn the_wheel_zooms_around_the_cursor() {
        let mut view = fit();
        let mut input = ViewInput::new(1.0);
        let anchor = (900.0, 100.0);
        let under = view.screen_to_image(anchor);
        let fit_zoom = view.zoom();
        input.wheel(&mut view, anchor.0, anchor.1, WHEEL_PIXELS_PER_DOUBLING);
        assert!((view.zoom() - fit_zoom * 2.0).abs() < 1e-12);
        assert!(close(view.screen_to_image(anchor), under));
        input.wheel(
            &mut view,
            anchor.0,
            anchor.1,
            -10.0 * WHEEL_PIXELS_PER_DOUBLING,
        );
        assert!(view.is_fit());
    }

    #[test]
    fn z_toggles_at_the_hover_position_or_the_centre() {
        let mut view = fit();
        let mut input = ViewInput::new(1.0);
        input.toggle_zoom(&mut view);
        assert_eq!(view.zoom(), 1.0);
        assert!(close(view.center(), (3000.0, 2000.0)));
        input.toggle_zoom(&mut view);
        assert!(view.is_fit());
        input.pointer_move(&mut view, 0.0, 0.0);
        input.toggle_zoom(&mut view);
        assert!(
            close(view.center(), (600.0, 400.0)),
            "clamped at the corner"
        );
        input.pointer_exit();
        input.toggle_zoom(&mut view);
        assert!(view.is_fit());
    }
}
