//! Pointer, scroll, pinch and key input for the Develop viewport, independent
//! of Slint and of the GPU so it can be tested against a bare `ViewState`.

use std::time::Duration;

use develop_pyramid::{GestureAction, PointerGesture, ViewState, ZoomPreset};
use preview_service::develop::DevelopView;

/// Logical pixels a press may travel and still count as a click.
pub const CLICK_SLOP: f64 = 4.0;

/// What input can change: the Develop view, or a bare `ViewState` in tests.
pub trait ViewTarget {
    /// Viewport size in physical pixels, once an image is open.
    fn viewport(&self) -> Option<(f64, f64)>;
    fn pan(&mut self, dx: f64, dy: f64);
    fn zoom_at(&mut self, factor: f64, anchor: (f64, f64));
    /// The view a zoom under way is heading for (or the view itself), to
    /// remember the zoom a toggle leaves (#196).
    fn heading(&self) -> Option<ViewState>;
    /// Click-to-zoom, Z and Space in the Loupe: from Fit to `zoom` (the
    /// last zoom used, #196) or 100 %, else back to Fit; gliding over
    /// `motion` (#71) where the target can animate; a bare `ViewState`
    /// jumps.
    fn toggle_at(&mut self, anchor: (f64, f64), zoom: Option<f64>, motion: Duration);
    /// Fit / 1:2 / 100 %, gliding over `motion` like [`Self::toggle_at`].
    fn apply_preset(&mut self, preset: ZoomPreset, motion: Duration);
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
    fn heading(&self) -> Option<ViewState> {
        Some(*self)
    }
    fn toggle_at(&mut self, anchor: (f64, f64), zoom: Option<f64>, _motion: Duration) {
        ViewState::toggle_to(self, anchor, zoom);
    }
    fn apply_preset(&mut self, preset: ZoomPreset, _motion: Duration) {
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
    fn heading(&self) -> Option<ViewState> {
        self.view_target().copied()
    }
    fn toggle_at(&mut self, anchor: (f64, f64), zoom: Option<f64>, motion: Duration) {
        DevelopView::toggle_to_over(self, anchor, zoom, motion);
    }
    fn apply_preset(&mut self, preset: ZoomPreset, motion: Duration) {
        DevelopView::apply_preset_over(self, preset, motion);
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
    /// How long click-to-zoom, Z and the presets glide (#71); zero jumps.
    motion: Duration,
    /// The zoom the last toggle or Fit preset left (#196): the next toggle
    /// from Fit returns to it instead of 100 %.
    zoom_in: Option<f64>,
}

impl ViewInput {
    pub fn new(scale_factor: f32) -> Self {
        Self {
            gesture: PointerGesture::new(CLICK_SLOP * f64::from(scale_factor)),
            hover: None,
            picking: false,
            picked: None,
            motion: Duration::ZERO,
            zoom_in: None,
        }
    }

    /// The zoom a toggle from Fit goes to, if not 100 % (#196). Kept when
    /// Develop opens the next photo, so stepping keeps it.
    pub const fn zoom_in(&self) -> Option<f64> {
        self.zoom_in
    }

    pub fn set_zoom_in(&mut self, zoom: Option<f64>) {
        self.zoom_in = zoom;
    }

    /// Remembers the zoom `target` is at (or heading for) when it is
    /// zoomed, before something takes it back to Fit.
    fn remember_zoom(&mut self, target: &dyn ViewTarget) {
        if let Some(view) = target.heading().filter(|view| !view.is_fit()) {
            self.zoom_in = Some(view.zoom());
        }
    }

    /// Sets how long zooms glide: the theme's motion token, or zero when
    /// the system asks for reduced motion.
    pub fn set_motion(&mut self, motion: Duration) {
        self.motion = motion;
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

    /// Where the pointer is over the view, `None` once it has left.
    pub const fn hover(&self) -> Option<(f64, f64)> {
        self.hover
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

    /// The pointer is at `x`, `y` without this input seeing it (over the
    /// crop tool, #142): Z zooms there.
    pub fn hover_at(&mut self, (x, y): (f64, f64)) {
        self.hover = Some((x, y));
    }

    pub fn pointer_cancel(&mut self) {
        self.gesture.cancel();
    }

    pub fn pointer_exit(&mut self) {
        if !self.gesture.is_pressed() {
            self.hover = None;
        }
    }

    /// A two-finger trackpad drag or a mouse wheel pans (#119), clamped to
    /// the image like a drag; it never zooms (pinch, clicks, Z and the
    /// presets do). The deltas are physical pixels and the image moves
    /// with them, as content does in a scroll view. With Shift a plain
    /// vertical wheel pans sideways, as Shift-scroll does elsewhere; a
    /// device (or a platform) that already sends horizontal deltas keeps
    /// them.
    pub fn scroll(
        &mut self,
        target: &mut dyn ViewTarget,
        (x, y): (f64, f64),
        (dx, dy): (f64, f64),
        shift: bool,
    ) {
        self.hover = Some((x, y));
        let (dx, dy) = if shift && dx == 0.0 {
            (dy, 0.0)
        } else {
            (dx, dy)
        };
        if dx.is_finite() && dy.is_finite() && (dx, dy) != (0.0, 0.0) {
            target.pan(dx, dy);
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
            if preset == ZoomPreset::Fit {
                self.remember_zoom(target);
            }
            target.apply_preset(preset, self.motion);
        }
    }

    /// Z (and Space in the Loupe, #196): toggles Fit and the last zoom
    /// used (100 % at first) at the pointer, or at the viewport centre
    /// when the pointer is outside the image.
    pub fn toggle_zoom(&mut self, target: &mut dyn ViewTarget) {
        let Some(viewport) = target.viewport() else {
            return;
        };
        let anchor = self.hover.unwrap_or((viewport.0 * 0.5, viewport.1 * 0.5));
        self.toggle(target, anchor);
    }

    fn toggle(&mut self, target: &mut dyn ViewTarget, anchor: (f64, f64)) {
        self.remember_zoom(target);
        target.toggle_at(anchor, self.zoom_in, self.motion);
    }

    fn act(&mut self, target: &mut dyn ViewTarget, action: GestureAction) {
        match action {
            GestureAction::None => {}
            GestureAction::Pan { dx, dy } => target.pan(dx, dy),
            GestureAction::Click { x, y } if self.picking => self.picked = Some((x, y)),
            GestureAction::Click { x, y } => self.toggle(target, (x, y)),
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
    fn scrolling_pans_like_a_drag_and_never_zooms() {
        let mut view = fit();
        view.apply_preset(ZoomPreset::Full);
        let center = view.center();
        let mut input = ViewInput::new(2.0);
        // A two-finger drag moves the image with the fingers, both axes.
        input.scroll(&mut view, (300.0, 200.0), (40.0, -30.0), false);
        assert_eq!(view.zoom(), 1.0);
        assert!(close(view.center(), (center.0 - 40.0, center.1 + 30.0)));
        // A drag the same distance pans the same.
        let mut dragged = fit();
        dragged.apply_preset(ZoomPreset::Full);
        input.pointer_down(600.0, 400.0);
        input.pointer_move(&mut dragged, 640.0, 370.0);
        input.pointer_up(&mut dragged, 640.0, 370.0);
        assert!(close(dragged.center(), view.center()));
        // Nothing, or nonsense, does nothing.
        let before = view.center();
        input.scroll(&mut view, (300.0, 200.0), (0.0, 0.0), false);
        input.scroll(&mut view, (300.0, 200.0), (f64::NAN, 5.0), false);
        assert_eq!(view.center(), before);
    }

    #[test]
    fn scrolling_is_clamped_to_the_image_and_does_nothing_at_fit() {
        let mut view = fit();
        let mut input = ViewInput::new(1.0);
        input.scroll(&mut view, (600.0, 400.0), (0.0, 500.0), false);
        assert!(view.is_fit(), "the wheel no longer zooms");
        assert!(close(view.center(), (3000.0, 2000.0)));

        view.apply_preset(ZoomPreset::Full);
        input.scroll(&mut view, (600.0, 400.0), (1e6, 1e6), false);
        assert!(close(view.center(), (600.0, 400.0)), "top-left corner");
        input.scroll(&mut view, (600.0, 400.0), (-1e6, -1e6), false);
        assert!(
            close(view.center(), (5400.0, 3600.0)),
            "bottom-right corner"
        );
    }

    #[test]
    fn shift_turns_a_vertical_wheel_into_a_sideways_pan() {
        let mut view = fit();
        view.apply_preset(ZoomPreset::Full);
        let center = view.center();
        let mut input = ViewInput::new(1.0);
        input.scroll(&mut view, (600.0, 400.0), (0.0, 60.0), true);
        assert!(close(view.center(), (center.0 - 60.0, center.1)));
        // Horizontal deltas (macOS turns Shift-wheel into them, and
        // trackpads send both) are kept as they are.
        input.scroll(&mut view, (600.0, 400.0), (-60.0, 20.0), true);
        assert!(close(view.center(), (center.0, center.1 - 20.0)));
        assert_eq!(view.zoom(), 1.0);
    }

    #[test]
    fn a_linked_pane_follows_a_scroll_pan() {
        // `DevelopController::with_view` makes the other side of a linked
        // comparison follow every input, scrolls included.
        let mut leader = fit();
        leader.apply_preset(ZoomPreset::Full);
        let mut other = ViewState::new((3000, 2000), VIEWPORT);
        other.follow(&leader);
        let mut input = ViewInput::new(1.0);
        input.scroll(&mut leader, (600.0, 400.0), (-300.0, 200.0), false);
        other.follow(&leader);
        let (center, image) = (leader.center(), leader.image_size());
        let (followed, size) = (other.center(), other.image_size());
        assert!(close(
            (center.0 / image.0, center.1 / image.1),
            (followed.0 / size.0, followed.1 / size.1)
        ));
        assert_eq!(other.zoom(), leader.zoom());
    }

    #[test]
    fn pinch_still_zooms_around_its_centre() {
        let mut view = fit();
        let mut input = ViewInput::new(1.0);
        let anchor = (900.0, 100.0);
        let under = view.screen_to_image(anchor);
        let fit_zoom = view.zoom();
        input.pinch(&mut view, 2.0, anchor.0, anchor.1);
        assert!((view.zoom() - fit_zoom * 2.0).abs() < 1e-12);
        assert!(close(view.screen_to_image(anchor), under));
        input.pinch(&mut view, 0.01, anchor.0, anchor.1);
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

    #[test]
    fn the_toggle_returns_to_the_last_zoom_used() {
        let mut view = fit();
        let mut input = ViewInput::new(1.0);
        // 1:2, then Fit: the toggle goes back to 1:2, not 100 %.
        input.preset(&mut view, "half");
        input.preset(&mut view, "fit");
        assert!(view.is_fit());
        assert_eq!(input.zoom_in(), Some(0.5));
        input.toggle_zoom(&mut view);
        assert_eq!(view.zoom(), 0.5);
        // A pinch to 80 %, then the toggle out and back.
        input.pinch(&mut view, 1.6, 600.0, 400.0);
        assert!((view.zoom() - 0.8).abs() < 1e-9, "{}", view.zoom());
        input.toggle_zoom(&mut view);
        assert!(view.is_fit());
        input.pointer_down(600.0, 400.0);
        input.pointer_up(&mut view, 600.0, 400.0);
        assert!((view.zoom() - 0.8).abs() < 1e-9, "{}", view.zoom());
        // The next photo's input keeps it.
        let mut next = ViewInput::new(1.0);
        next.set_zoom_in(input.zoom_in());
        let mut other = fit();
        next.toggle_zoom(&mut other);
        assert!((other.zoom() - 0.8).abs() < 1e-9);
        // A remembered zoom at or under the next photo's Fit falls back
        // to 100 %, or twice the fit of a photo smaller than the viewport.
        let mut input = ViewInput::new(1.0);
        input.set_zoom_in(Some(0.5));
        let mut smaller = ViewState::new((1500, 1000), VIEWPORT);
        input.toggle_zoom(&mut smaller);
        assert_eq!(smaller.zoom(), 1.0);
        input.set_zoom_in(Some(0.5));
        let mut small = ViewState::new((600, 400), VIEWPORT);
        input.toggle_zoom(&mut small);
        assert_eq!(small.zoom(), 4.0, "twice the fit of a small image");
    }
}
