//! Physical-pixel view geometry: fit, presets, zoom around an anchor, pan and
//! the click-to-zoom toggle.
//!
//! Coordinates:
//! - *screen*: physical pixels of the viewport, origin top-left;
//! - *image*: displayed (oriented) developed-frame pixels, continuous.
//!
//! `zoom` is screen pixels per image pixel, so 100 % (`1.0`) shows one
//! developed pixel per physical screen pixel.
//!
//! Fit frames the whole image unless [`ViewState::set_bounds`] narrows it
//! to the part worth showing, with a margin: the crop tool (#142) fits the
//! turned photo, not the whole tool square. Panning stops at the same
//! bounds.

use std::time::Duration;

use crate::affine::Affine;
use crate::orientation::Orientation;
use crate::rect::RectF;
use image_domain::SourceMap;

/// The largest zoom (screen pixels per image pixel).
pub const MAX_ZOOM: f64 = 8.0;

/// A named zoom.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ZoomPreset {
    Fit,
    Half,
    Full,
}

impl ZoomPreset {
    /// Parses the names the UI uses (`fit`, `half`, `full`).
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "fit" => Some(Self::Fit),
            "half" => Some(Self::Half),
            "full" => Some(Self::Full),
            _ => None,
        }
    }
}

/// Whether the view follows the viewport size (Fit) or keeps its zoom.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ZoomMode {
    Fit,
    Manual,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewState {
    image: (f64, f64),
    viewport: (f64, f64),
    zoom: f64,
    center: (f64, f64),
    mode: ZoomMode,
    /// What Fit frames and panning stops at, in image pixels.
    bounds: RectF,
    /// Screen pixels Fit keeps clear around `bounds`.
    margin: f64,
}

impl ViewState {
    /// A fitted view of a displayed `image` size in a `viewport`.
    pub fn new(image: (u32, u32), viewport: (u32, u32)) -> Self {
        let image = (f64::from(image.0.max(1)), f64::from(image.1.max(1)));
        let mut view = Self {
            image,
            viewport: (f64::from(viewport.0.max(1)), f64::from(viewport.1.max(1))),
            zoom: 1.0,
            center: (0.0, 0.0),
            mode: ZoomMode::Fit,
            bounds: RectF::new(0.0, 0.0, image.0, image.1),
            margin: 0.0,
        };
        view.fit();
        view
    }

    pub const fn zoom(&self) -> f64 {
        self.zoom
    }

    pub const fn center(&self) -> (f64, f64) {
        self.center
    }

    pub const fn mode(&self) -> ZoomMode {
        self.mode
    }

    pub const fn image_size(&self) -> (f64, f64) {
        self.image
    }

    pub const fn viewport(&self) -> (f64, f64) {
        self.viewport
    }

    /// What Fit frames, in image pixels: the whole image unless
    /// [`Self::set_bounds`] narrowed it.
    pub const fn bounds(&self) -> RectF {
        self.bounds
    }

    /// Screen pixels Fit keeps clear around [`Self::bounds`].
    pub const fn margin(&self) -> f64 {
        self.margin
    }

    /// Fit frames `bounds` (image pixels, within the image) with `margin`
    /// screen pixels around it, and panning stops at the same. A fitted
    /// view fits again; any other zoom is kept and only clamped. Returns
    /// whether the view changed.
    pub fn set_bounds(&mut self, bounds: RectF, margin: f64) -> bool {
        let whole = RectF::new(0.0, 0.0, self.image.0, self.image.1);
        let bounds = bounds.intersect(whole);
        let bounds = if bounds.is_empty() || !bounds.width().is_finite() {
            whole
        } else {
            bounds
        };
        let margin = if margin.is_finite() {
            margin.max(0.0)
        } else {
            0.0
        };
        let before = (self.zoom, self.center, self.mode, self.bounds, self.margin);
        let fitted = self.mode == ZoomMode::Fit;
        self.bounds = bounds;
        self.margin = margin;
        if fitted || self.is_fit() {
            self.fit();
        } else {
            self.clamp();
        }
        before != (self.zoom, self.center, self.mode, self.bounds, self.margin)
    }

    /// The zoom at which the bounds (the whole image by default) fit the
    /// viewport inside the margin.
    pub fn fit_zoom(&self) -> f64 {
        let room = |viewport: f64| (viewport - 2.0 * self.margin).max(1.0);
        (room(self.viewport.0) / self.bounds.width().max(1e-9))
            .min(room(self.viewport.1) / self.bounds.height().max(1e-9))
            .min(MAX_ZOOM)
    }

    pub fn is_fit(&self) -> bool {
        self.zoom <= self.fit_zoom() * (1.0 + 1e-9)
    }

    /// Changes the viewport size. A fitted view stays fitted, and so does a
    /// manual zoom at or below the new fit zoom; otherwise the zoom and
    /// centre are kept and clamped.
    pub fn set_viewport(&mut self, viewport: (u32, u32)) -> bool {
        let next = (f64::from(viewport.0.max(1)), f64::from(viewport.1.max(1)));
        if next == self.viewport {
            return false;
        }
        self.viewport = next;
        // A manual zoom the larger viewport reaches or passes becomes Fit,
        // so the view keeps following the window from then on.
        if self.mode == ZoomMode::Fit || self.is_fit() {
            self.fit();
        } else {
            self.clamp();
        }
        true
    }

    pub fn fit(&mut self) {
        self.mode = ZoomMode::Fit;
        self.zoom = self.fit_zoom();
        self.center = self.bounds.center();
    }

    /// Restores a manual zoom centred on an image pixel, clamped to this viewport.
    pub fn restore_zoom(&mut self, zoom: f64, center: (f64, f64)) {
        if zoom.is_finite() && center.0.is_finite() && center.1.is_finite() {
            self.center = center;
            self.set_zoom_keeping_center(zoom);
        }
    }

    /// Applies a preset. 1:2 and 100 % keep the current centre.
    pub fn apply_preset(&mut self, preset: ZoomPreset) {
        match preset {
            ZoomPreset::Fit => self.fit(),
            ZoomPreset::Half => self.set_zoom_keeping_center(0.5),
            ZoomPreset::Full => self.set_zoom_keeping_center(1.0),
        }
    }

    fn set_zoom_keeping_center(&mut self, zoom: f64) {
        let zoom = zoom.clamp(self.fit_zoom(), MAX_ZOOM.max(self.fit_zoom()));
        if zoom <= self.fit_zoom() {
            self.fit();
            return;
        }
        self.mode = ZoomMode::Manual;
        self.zoom = zoom;
        self.clamp();
    }

    /// Zooms by `factor` keeping the image point under `anchor` (screen
    /// pixels) fixed, then clamps. Zooming out to or past fit snaps to fit.
    pub fn zoom_at(&mut self, factor: f64, anchor: (f64, f64)) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        self.set_zoom_at(self.zoom * factor, anchor);
    }

    fn set_zoom_at(&mut self, zoom: f64, anchor: (f64, f64)) {
        let fit = self.fit_zoom();
        let zoom = zoom.clamp(fit, MAX_ZOOM.max(fit));
        if zoom <= fit * (1.0 + 1e-9) {
            self.fit();
            return;
        }
        let point = self.screen_to_image(anchor);
        self.mode = ZoomMode::Manual;
        self.zoom = zoom;
        self.center = (
            point.0 - (anchor.0 - self.viewport.0 * 0.5) / zoom,
            point.1 - (anchor.1 - self.viewport.1 * 0.5) / zoom,
        );
        self.clamp();
    }

    /// Click-to-zoom: from Fit, go to 100 % keeping the clicked image pixel
    /// under the pointer; from any other zoom, go back to Fit. When the
    /// image is smaller than the viewport, "100 %" means twice the fit zoom.
    pub fn toggle_at(&mut self, anchor: (f64, f64)) {
        self.toggle_to(anchor, None);
    }

    /// [`Self::toggle_at`], zooming in to `zoom` (the last zoom used, #196)
    /// instead of 100 % when it is given and closer than Fit.
    pub fn toggle_to(&mut self, anchor: (f64, f64), zoom: Option<f64>) {
        if self.is_fit() {
            self.zoom_in_to(anchor, zoom);
        } else {
            self.fit();
        }
    }

    /// The zoom-in half of [`Self::toggle_at`]: 100 % (or twice the fit
    /// zoom for a small image) keeping the image pixel under `anchor`.
    pub fn zoom_in_at(&mut self, anchor: (f64, f64)) {
        self.zoom_in_to(anchor, None);
    }

    /// The zoom-in half of [`Self::toggle_to`]: `zoom` when it is given and
    /// closer than Fit, else as [`Self::zoom_in_at`].
    pub fn zoom_in_to(&mut self, anchor: (f64, f64), zoom: Option<f64>) {
        let fit = self.fit_zoom();
        let default = if fit < 1.0 { 1.0 } else { fit * 2.0 };
        let target = zoom
            .filter(|zoom| zoom.is_finite() && *zoom > fit * (1.0 + 1e-9))
            .unwrap_or(default);
        self.set_zoom_at(target, anchor);
    }

    /// This view with its zoom and centre replaced, unclamped: a step of a
    /// [`ViewEase`].
    fn with_transform(&self, zoom: f64, center: (f64, f64)) -> Self {
        Self {
            zoom,
            center,
            mode: ZoomMode::Manual,
            ..*self
        }
    }

    /// Matches `leader`, the other side of a comparison (#57): Fit follows
    /// Fit; any other zoom is taken as is (screen pixels per image pixel,
    /// so 100 % compares pixel for pixel), centred on the same fraction of
    /// the image, then clamped. The viewport is kept. Returns whether the
    /// view changed.
    pub fn follow(&mut self, leader: &ViewState) -> bool {
        let before = (self.zoom, self.center, self.mode);
        if leader.mode == ZoomMode::Fit || leader.is_fit() {
            self.fit();
        } else {
            self.center = (
                leader.center.0 / leader.image.0 * self.image.0,
                leader.center.1 / leader.image.1 * self.image.1,
            );
            self.set_zoom_keeping_center(leader.zoom);
        }
        before != (self.zoom, self.center, self.mode)
    }

    /// Pans by a screen-pixel drag delta: the image follows the pointer.
    pub fn pan(&mut self, dx: f64, dy: f64) {
        self.center.0 -= dx / self.zoom;
        self.center.1 -= dy / self.zoom;
        self.clamp();
    }

    /// Keeps the bounds, and the margin around them, covering the viewport
    /// where they are larger than it, and centred where they are smaller.
    fn clamp(&mut self) {
        let slack = self.margin / self.zoom;
        for axis in 0..2 {
            let (low, high, viewport, center) = match axis {
                0 => (
                    self.bounds.x0,
                    self.bounds.x1,
                    self.viewport.0,
                    &mut self.center.0,
                ),
                _ => (
                    self.bounds.y0,
                    self.bounds.y1,
                    self.viewport.1,
                    &mut self.center.1,
                ),
            };
            let (low, high) = (low - slack, high + slack);
            let half = viewport * 0.5 / self.zoom;
            *center = if high - low <= 2.0 * half {
                (low + high) * 0.5
            } else {
                center.clamp(low + half, high - half)
            };
        }
    }

    pub fn screen_to_image(&self, screen: (f64, f64)) -> (f64, f64) {
        (
            self.center.0 + (screen.0 - self.viewport.0 * 0.5) / self.zoom,
            self.center.1 + (screen.1 - self.viewport.1 * 0.5) / self.zoom,
        )
    }

    pub fn image_to_screen(&self, image: (f64, f64)) -> (f64, f64) {
        (
            (image.0 - self.center.0) * self.zoom + self.viewport.0 * 0.5,
            (image.1 - self.center.1) * self.zoom + self.viewport.1 * 0.5,
        )
    }

    /// The part of the image inside the viewport, in image pixels.
    pub fn visible_image_rect(&self) -> RectF {
        let top_left = self.screen_to_image((0.0, 0.0));
        let bottom_right = self.screen_to_image(self.viewport);
        RectF::from_corners(top_left, bottom_right).intersect(RectF::new(
            0.0,
            0.0,
            self.image.0,
            self.image.1,
        ))
    }

    /// The affine map from screen pixels to image pixels:
    /// `image = screen · scale + offset`, per axis, as
    /// `[scale, offset_x, offset_y]`.
    pub fn screen_to_image_affine(&self) -> [f64; 3] {
        let scale = 1.0 / self.zoom;
        [
            scale,
            self.center.0 - self.viewport.0 * 0.5 * scale,
            self.center.1 - self.viewport.1 * 0.5 * scale,
        ]
    }

    /// Screen pixels → image pixels as an [`Affine`].
    pub fn screen_to_image_map(&self) -> Affine {
        let [scale, ox, oy] = self.screen_to_image_affine();
        Affine([scale, 0.0, 0.0, scale, ox, oy])
    }

    /// Screen pixels → stored pixels, for an image shown through
    /// `image_to_stored` (an orientation, or a [`crate::Framing`] map,
    /// which may be warped).
    pub fn screen_to_stored(&self, image_to_stored: impl Into<SourceMap>) -> SourceMap {
        image_to_stored
            .into()
            .after(self.screen_to_image_map().coefficients())
    }

    /// The affine map from screen pixels straight into the stored
    /// (unoriented) developed frame of size `stored`, as
    /// `[a, b, c, d, e, f]` with `stored = [a b; c d] · screen + [e f]`.
    /// This is what the compositor samples with, so display orientation
    /// costs nothing per frame.
    pub fn screen_to_stored_affine(
        &self,
        orientation: Orientation,
        stored: (u32, u32),
    ) -> [f64; 6] {
        let [a, b, c, d, e, f] =
            orientation.stored_affine((f64::from(stored.0), f64::from(stored.1)));
        let [scale, ox, oy] = self.screen_to_image_affine();
        [
            a * scale,
            b * scale,
            c * scale,
            d * scale,
            a * ox + b * oy + e,
            c * ox + d * oy + f,
        ]
    }
}

/// The crop tool's view easing from one set of fit bounds to the next
/// (#142), so a refit glides instead of jumping.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoundsEase {
    from: RectF,
    to: RectF,
    duration: Duration,
}

impl BoundsEase {
    pub const fn new(from: RectF, to: RectF, duration: Duration) -> Self {
        Self { from, to, duration }
    }

    pub const fn target(&self) -> RectF {
        self.to
    }

    /// The bounds `elapsed` into the ease (smoothstep, so it starts and
    /// ends gently), and whether the ease is over.
    pub fn at(&self, elapsed: Duration) -> (RectF, bool) {
        if elapsed >= self.duration || self.duration.is_zero() {
            return (self.to, true);
        }
        let t = elapsed.as_secs_f64() / self.duration.as_secs_f64();
        let eased = t * t * (3.0 - 2.0 * t);
        (self.from.lerp(self.to, eased), false)
    }
}

/// Cubic ease-out: fast off the mark, gentle on landing.
pub fn ease_out(t: f64) -> f64 {
    let rest = 1.0 - t.clamp(0.0, 1.0);
    1.0 - rest * rest * rest
}

/// An animated zoom (#71): the view glides from one transform to another
/// instead of jumping, over a fixed duration with [`ease_out`].
///
/// The zoom moves geometrically (equal steps of scale per unit of time, as
/// a pinch does) and the centre so that the one screen point both views
/// show the same image pixel at — the *pivot* — keeps it throughout. A
/// zoom that keeps the clicked pixel under the pointer (or the centre
/// under the centre) has its pivot there, so the pixel stays put all the
/// way; one the clamp moved glides as one smooth scale about wherever the
/// two views agree. Every step shows a part of the image between the start
/// and the end, never beyond both. A pure pan (same zoom) moves linearly.
///
/// The end is exactly the target view, so an eased zoom lands where a jump
/// would. A new zoom while one is under way starts a new ease from the
/// current step (retargeting).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewEase {
    from: ViewState,
    to: ViewState,
    duration: Duration,
}

impl ViewEase {
    pub const fn new(from: ViewState, to: ViewState, duration: Duration) -> Self {
        Self { from, to, duration }
    }

    pub const fn target(&self) -> &ViewState {
        &self.to
    }

    pub const fn duration(&self) -> Duration {
        self.duration
    }

    /// The view `elapsed` into the ease, and whether the ease is over.
    pub fn at(&self, elapsed: Duration) -> (ViewState, bool) {
        if elapsed >= self.duration || self.duration.is_zero() {
            return (self.to, true);
        }
        let t = elapsed.as_secs_f64() / self.duration.as_secs_f64();
        (self.step(ease_out(t)), false)
    }

    /// The view a fraction `eased` (0 to 1) of the way.
    pub fn step(&self, eased: f64) -> ViewState {
        let (z0, z1) = (self.from.zoom, self.to.zoom);
        let zoom = z0 * (z1 / z0).powf(eased);
        // How far the centre has come: proportional to the change in
        // image pixels per screen pixel, which keeps the pivot fixed.
        let span = 1.0 / z0 - 1.0 / z1;
        let progress = if span.abs() > 1e-9 / z0 {
            (1.0 / z0 - 1.0 / zoom) / span
        } else {
            eased
        };
        let (c0, c1) = (self.from.center, self.to.center);
        let center = (
            c0.0 + (c1.0 - c0.0) * progress,
            c0.1 + (c1.1 - c0.1) * progress,
        );
        self.to.with_transform(zoom, center)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GFX: (u32, u32) = (8256, 6192);

    fn close(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6
    }

    #[test]
    fn screen_to_stored_affine_matches_point_mapping_for_every_orientation() {
        let stored = (6000_u32, 4000_u32);
        for value in 1..=8 {
            let orientation = Orientation::from_exif(value);
            let displayed = orientation.displayed_size(stored);
            let mut view = ViewState::new(displayed, (1280, 900));
            view.zoom_at(3.7, (300.0, 200.0));
            view.pan(-55.0, 31.0);
            let [a, b, c, d, e, f] = view.screen_to_stored_affine(orientation, stored);
            for screen in [(0.0, 0.0), (1280.0, 900.0), (17.5, 811.25), (640.0, 2.0)] {
                let expected = orientation.to_stored(
                    view.screen_to_image(screen),
                    (f64::from(stored.0), f64::from(stored.1)),
                );
                let actual = (
                    a * screen.0 + b * screen.1 + e,
                    c * screen.0 + d * screen.1 + f,
                );
                assert!(
                    close(actual, expected),
                    "exif {value}: {actual:?} vs {expected:?}"
                );
            }
        }
    }

    #[test]
    fn fit_centres_the_whole_image_and_follows_resizes() {
        let mut view = ViewState::new(GFX, (2000, 1500));
        assert!((view.zoom() - 2000.0 / 8256.0).abs() < 1e-12);
        assert_eq!(view.center(), (4128.0, 3096.0));
        let visible = view.visible_image_rect();
        assert_eq!((visible.x0, visible.x1), (0.0, 8256.0));
        assert!(view.set_viewport((1000, 1500)));
        assert!((view.zoom() - 1000.0 / 8256.0).abs() < 1e-12);
        assert!(!view.set_viewport((1000, 1500)));
    }

    #[test]
    fn a_manual_zoom_the_window_grows_past_becomes_fit_and_follows_shrinks() {
        let mut view = ViewState::new(GFX, (2000, 1500));
        view.zoom_at(1.1, (1000.0, 750.0));
        assert_eq!(view.mode(), ZoomMode::Manual);
        assert!(view.set_viewport((4000, 3000)));
        assert!(view.is_fit());
        assert_eq!(view.mode(), ZoomMode::Fit);
        assert!(view.set_viewport((1000, 750)));
        assert!(
            (view.zoom() - 1000.0 / 8256.0).abs() < 1e-12,
            "still fitted"
        );

        // A manual zoom above the new fit is kept.
        view.apply_preset(ZoomPreset::Full);
        assert!(view.set_viewport((3000, 2000)));
        assert_eq!((view.zoom(), view.mode()), (1.0, ZoomMode::Manual));
    }

    #[test]
    fn click_toggle_keeps_the_clicked_pixel_under_the_pointer() {
        let mut view = ViewState::new(GFX, (2000, 1500));
        let click = (1500.0, 400.0);
        let pixel = view.screen_to_image(click);
        view.toggle_at(click);
        assert_eq!(view.zoom(), 1.0);
        assert_eq!(view.mode(), ZoomMode::Manual);
        assert!(close(view.image_to_screen(pixel), click));
        view.toggle_at(click);
        assert!(view.is_fit());
        assert_eq!(view.mode(), ZoomMode::Fit);
    }

    #[test]
    fn toggle_to_zooms_in_to_a_given_zoom_closer_than_fit() {
        let mut view = ViewState::new(GFX, (2000, 1500));
        let click = (1500.0, 400.0);
        let pixel = view.screen_to_image(click);
        view.toggle_to(click, Some(0.5));
        assert_eq!(view.zoom(), 0.5);
        assert!(close(view.image_to_screen(pixel), click));
        view.toggle_to(click, Some(0.5));
        assert!(view.is_fit());
        // A zoom at or below Fit (or none, or nonsense) zooms to 100 %.
        for zoom in [None, Some(0.1), Some(f64::NAN)] {
            view.toggle_to(click, zoom);
            assert_eq!(view.zoom(), 1.0, "{zoom:?}");
            view.toggle_to(click, zoom);
            assert!(view.is_fit());
        }
    }

    #[test]
    fn click_near_an_edge_anchors_as_far_as_the_clamp_allows() {
        let mut view = ViewState::new(GFX, (2000, 1500));
        // The fitted image's top-left corner: the 100 % view clamps to the
        // corner instead of showing past the image.
        let corner = view.image_to_screen((0.0, 0.0));
        view.toggle_at(corner);
        assert_eq!(view.zoom(), 1.0);
        assert!(close(view.center(), (1000.0, 750.0)));
    }

    #[test]
    fn wheel_zoom_is_anchored_and_snaps_to_fit() {
        let mut view = ViewState::new(GFX, (2000, 1500));
        let anchor = (700.0, 900.0);
        let pixel = view.screen_to_image(anchor);
        view.zoom_at(2.0, anchor);
        assert!(close(view.image_to_screen(pixel), anchor));
        view.zoom_at(1.5, anchor);
        assert!(close(view.image_to_screen(pixel), anchor));
        view.zoom_at(0.01, anchor);
        assert!(view.is_fit());
        view.zoom_at(1e9, anchor);
        assert_eq!(view.zoom(), MAX_ZOOM);
    }

    #[test]
    fn pan_moves_the_image_with_the_pointer_and_clamps() {
        let mut view = ViewState::new(GFX, (2000, 1500));
        view.apply_preset(ZoomPreset::Full);
        let before = view.center();
        view.pan(100.0, -50.0);
        assert!(close(view.center(), (before.0 - 100.0, before.1 + 50.0)));
        view.pan(1e9, 1e9);
        assert!(close(view.center(), (1000.0, 750.0)));
        assert_eq!(view.zoom(), 1.0, "panning never zooms");
    }

    #[test]
    fn a_follower_matches_zoom_and_relative_position() {
        let viewport = (1200, 1600);
        let mut leader = ViewState::new(GFX, viewport);
        let mut same = ViewState::new(GFX, viewport);
        let mut smaller = ViewState::new((6000, 4000), viewport);
        assert!(!same.follow(&leader), "both at Fit");

        // 100 % on the leader, panned: the same camera follows exactly.
        leader.toggle_at((300.0, 900.0));
        leader.pan(-120.0, 45.0);
        assert!(same.follow(&leader));
        assert_eq!(same.zoom(), 1.0);
        assert_eq!(same.mode(), ZoomMode::Manual);
        assert!(close(same.center(), leader.center()));
        assert!(!same.follow(&leader), "already there");

        // Another size compares pixel for pixel at the same relative place.
        smaller.follow(&leader);
        assert_eq!(smaller.zoom(), 1.0);
        let relative = (
            leader.center().0 / f64::from(GFX.0),
            leader.center().1 / f64::from(GFX.1),
        );
        assert!(close(
            smaller.center(),
            (relative.0 * 6000.0, relative.1 * 4000.0)
        ));

        // Panning the leader into a corner clamps the follower in its own
        // image.
        leader.pan(-1e9, -1e9);
        smaller.follow(&leader);
        let half = (600.0, 800.0);
        assert!(close(smaller.center(), (6000.0 - half.0, 4000.0 - half.1)));

        // A zoom below the follower's fit snaps it to Fit; Fit follows Fit.
        let mut tiny = ViewState::new((800, 600), viewport);
        leader.apply_preset(ZoomPreset::Half);
        tiny.follow(&leader);
        assert!(tiny.is_fit());
        leader.fit();
        assert!(same.follow(&leader));
        assert!(same.is_fit());
    }

    #[test]
    fn presets_keep_the_centre_and_small_images_toggle_to_twice_fit() {
        let mut view = ViewState::new(GFX, (2000, 1500));
        view.apply_preset(ZoomPreset::Full);
        view.pan(-300.0, -200.0);
        let centre = view.center();
        view.apply_preset(ZoomPreset::Half);
        assert_eq!(view.zoom(), 0.5);
        assert!(close(view.center(), centre));
        view.apply_preset(ZoomPreset::Fit);
        assert!(view.is_fit());

        let mut small = ViewState::new((100, 50), (400, 400));
        assert_eq!(small.zoom(), 4.0);
        small.toggle_at((200.0, 200.0));
        assert_eq!(small.zoom(), MAX_ZOOM);
        assert_eq!(ZoomPreset::from_name("half"), Some(ZoomPreset::Half));
        assert_eq!(ZoomPreset::from_name("x"), None);
    }

    #[test]
    fn fit_frames_the_bounds_inside_the_margin_and_panning_stops_there() {
        // A 10 000 px tool square showing a 6000 x 4000 photo in its middle.
        let mut view = ViewState::new((10_000, 10_000), (1240, 840));
        assert_eq!(view.fit_zoom(), 840.0 / 10_000.0);
        let photo = RectF::new(2000.0, 3000.0, 8000.0, 7000.0);
        assert!(view.set_bounds(photo, 20.0));
        assert_eq!(view.mode(), ZoomMode::Fit);
        assert_eq!(view.zoom(), 1200.0 / 6000.0);
        assert!(close(view.center(), (5000.0, 5000.0)));
        assert!(close(view.image_to_screen((2000.0, 5000.0)), (20.0, 420.0)));
        assert!(!view.set_bounds(photo, 20.0), "nothing changed");

        // The window grows: still the bounds that fit.
        view.set_viewport((2440, 1000));
        assert_eq!(view.zoom(), 960.0 / 4000.0);

        // At 100 % the view pans as far as the bounds and the margin.
        view.apply_preset(ZoomPreset::Full);
        view.pan(1e9, 1e9);
        assert!(close(view.screen_to_image((0.0, 0.0)), (1980.0, 2980.0)));
        view.pan(-1e9, -1e9);
        assert!(close(
            view.screen_to_image((2440.0, 1000.0)),
            (8020.0, 7020.0)
        ));

        // Bounds outside the image are cut to it; none means the image.
        view.fit();
        view.set_bounds(RectF::new(-50.0, 0.0, 20_000.0, 10_000.0), 0.0);
        assert_eq!(view.bounds(), RectF::new(0.0, 0.0, 10_000.0, 10_000.0));
        view.set_bounds(RectF::new(3.0, 3.0, 3.0, 3.0), 0.0);
        assert_eq!(view.bounds(), RectF::new(0.0, 0.0, 10_000.0, 10_000.0));
    }

    #[test]
    fn new_bounds_keep_a_manual_zoom_and_only_clamp_it() {
        let mut view = ViewState::new((10_000, 10_000), (1000, 1000));
        view.apply_preset(ZoomPreset::Full);
        view.pan(1e9, 1e9);
        assert!(close(view.center(), (500.0, 500.0)));
        view.set_bounds(RectF::new(2000.0, 3000.0, 8000.0, 7000.0), 10.0);
        assert_eq!(view.zoom(), 1.0);
        assert_eq!(view.mode(), ZoomMode::Manual);
        assert!(close(view.center(), (2490.0, 3490.0)));
        // A zoom the new bounds fit at or above is Fit again.
        let mut wide = ViewState::new((10_000, 10_000), (1000, 1000));
        wide.zoom_at(1.2, (500.0, 500.0));
        wide.set_bounds(RectF::new(4000.0, 4000.0, 5000.0, 5000.0), 0.0);
        assert_eq!(wide.mode(), ZoomMode::Fit);
        assert_eq!(wide.zoom(), 1.0);
    }

    #[test]
    fn a_bounds_ease_starts_and_ends_gently_and_lands_exactly() {
        let from = RectF::new(0.0, 0.0, 100.0, 100.0);
        let to = RectF::new(100.0, 50.0, 300.0, 150.0);
        let ease = BoundsEase::new(from, to, Duration::from_millis(200));
        assert_eq!(ease.at(Duration::ZERO), (from, false));
        let (half, done) = ease.at(Duration::from_millis(100));
        assert!(!done);
        assert_eq!(half, RectF::new(50.0, 25.0, 200.0, 125.0));
        let (early, _) = ease.at(Duration::from_millis(20));
        assert!(early.x0 < 10.0 * 0.5, "slow off the mark: {early:?}");
        assert_eq!(ease.at(Duration::from_millis(200)), (to, true));
        assert_eq!(ease.at(Duration::from_secs(9)), (to, true));
        assert_eq!(
            BoundsEase::new(from, to, Duration::ZERO).at(Duration::ZERO),
            (to, true)
        );
    }

    const EASE: Duration = Duration::from_millis(200);

    fn steps(ease: &ViewEase) -> impl Iterator<Item = (Duration, ViewState)> + '_ {
        (0..=20).map(move |step| {
            let elapsed = EASE * step / 20;
            (elapsed, ease.at(elapsed).0)
        })
    }

    #[test]
    fn a_zoom_ease_eases_out_geometrically_and_lands_exactly_on_the_jump() {
        let fit = ViewState::new(GFX, (2000, 1500));
        let mut jumped = fit;
        jumped.toggle_at((1500.0, 400.0));
        let ease = ViewEase::new(fit, jumped, EASE);
        assert_eq!(ease.at(Duration::ZERO).0.zoom(), fit.zoom());
        assert!(close(ease.at(Duration::ZERO).0.center(), fit.center()));
        assert_eq!(ease.at(EASE), (jumped, true), "lands on the jump exactly");
        assert_eq!(ease.at(EASE * 3), (jumped, true));
        assert_eq!(
            ViewEase::new(fit, jumped, Duration::ZERO).at(Duration::ZERO),
            (jumped, true)
        );

        // Zoom grows monotonically, by equal ratios for equal eased steps,
        // and most of the way early (ease-out).
        let mut last = 0.0;
        for (elapsed, view) in steps(&ease) {
            assert!(view.zoom() >= last, "{elapsed:?}");
            last = view.zoom();
            if elapsed < EASE {
                assert!(!ease.at(elapsed).1);
            }
        }
        let ratio = jumped.zoom() / fit.zoom();
        let quarter = ease.step(0.25).zoom() / fit.zoom();
        let half = ease.step(0.5).zoom() / fit.zoom();
        assert!((quarter - ratio.powf(0.25)).abs() < 1e-9);
        assert!((half - ratio.sqrt()).abs() < 1e-9);
        let (early, _) = ease.at(EASE / 4);
        assert!(
            early.zoom() > fit.zoom() * ratio.powf(0.5),
            "fast off the mark: {}",
            early.zoom()
        );
        assert_eq!(ease_out(0.0), 0.0);
        assert_eq!(ease_out(1.0), 1.0);
        assert!(ease_out(0.5) > 0.5);
    }

    #[test]
    fn the_clicked_pixel_stays_under_the_pointer_all_the_way() {
        let fit = ViewState::new(GFX, (2000, 1500));
        let click = (1500.0, 400.0);
        let pixel = fit.screen_to_image(click);
        let mut zoomed = fit;
        zoomed.toggle_at(click);
        for (elapsed, view) in steps(&ViewEase::new(fit, zoomed, EASE)) {
            assert!(
                close(view.image_to_screen(pixel), click),
                "{elapsed:?}: {:?}",
                view.image_to_screen(pixel)
            );
        }
        // A preset from the centre pivots on the centre.
        let pivot = (1000.0, 750.0);
        let mut centred = fit;
        centred.apply_preset(ZoomPreset::Half);
        let centre = fit.screen_to_image(pivot);
        for (elapsed, view) in steps(&ViewEase::new(fit, centred, EASE)) {
            assert!(close(view.image_to_screen(centre), pivot), "{elapsed:?}");
        }
    }

    #[test]
    fn a_clamped_zoom_glides_through_views_between_its_ends() {
        let fit = ViewState::new(GFX, (2000, 1500));
        // The fitted image's top-left corner clamps at 100 %.
        let corner = fit.image_to_screen((0.0, 0.0));
        let mut zoomed = fit;
        zoomed.toggle_at(corner);
        let between = |view: &ViewState, outer: &ViewState, inner: &ViewState| {
            let [v, o, i] = [view, outer, inner].map(|view| {
                let (x0, y0) = view.screen_to_image((0.0, 0.0));
                let (x1, y1) = view.screen_to_image(view.viewport());
                RectF::new(x0, y0, x1, y1)
            });
            let tolerance = 1e-6;
            v.x0 >= o.x0 - tolerance
                && v.y0 >= o.y0 - tolerance
                && v.x1 <= o.x1 + tolerance
                && v.y1 <= o.y1 + tolerance
                && v.x0 <= i.x0 + tolerance
                && v.y0 <= i.y0 + tolerance
                && v.x1 >= i.x1 - tolerance
                && v.y1 >= i.y1 - tolerance
        };
        for (elapsed, view) in steps(&ViewEase::new(fit, zoomed, EASE)) {
            assert!(between(&view, &fit, &zoomed), "in {elapsed:?}");
        }
        for (elapsed, view) in steps(&ViewEase::new(zoomed, fit, EASE)) {
            assert!(between(&view, &fit, &zoomed), "out {elapsed:?}");
        }
        // A pure pan moves the centre linearly in eased time.
        let mut panned = zoomed;
        panned.pan(-400.0, -100.0);
        let ease = ViewEase::new(zoomed, panned, EASE);
        let half = ease.step(0.5);
        assert_eq!(half.zoom(), 1.0);
        let middle = (
            (zoomed.center().0 + panned.center().0) * 0.5,
            (zoomed.center().1 + panned.center().1) * 0.5,
        );
        assert!(close(half.center(), middle));
    }

    #[test]
    fn a_new_zoom_mid_ease_retargets_from_where_the_view_is() {
        let fit = ViewState::new(GFX, (2000, 1500));
        let click = (600.0, 1100.0);
        let mut zoomed = fit;
        zoomed.toggle_at(click);
        let first = ViewEase::new(fit, zoomed, EASE);
        let (midway, done) = first.at(EASE / 3);
        assert!(!done && !midway.is_fit() && midway.zoom() < 1.0);

        // Back to Fit from mid-flight: the new ease starts exactly where the
        // view is, so nothing jumps, and lands on Fit.
        let mut back = *first.target();
        back.toggle_at(click);
        assert!(back.is_fit());
        let second = ViewEase::new(midway, back, EASE);
        let (start, _) = second.at(Duration::ZERO);
        assert_eq!(start.zoom(), midway.zoom());
        assert!(close(start.center(), midway.center()));
        let (soon, _) = second.at(Duration::from_millis(16));
        assert!(soon.zoom() < midway.zoom(), "heads back out at once");
        assert!((soon.zoom() / midway.zoom()).ln().abs() < 0.5, "no jump");
        assert_eq!(second.at(EASE), (back, true));

        // On to 1:2 instead, keeping the centre the first ease was heading
        // for.
        let mut half = *first.target();
        half.apply_preset(ZoomPreset::Half);
        let third = ViewEase::new(midway, half, EASE);
        assert_eq!(third.at(EASE).0, half);
        assert!(close(half.center(), zoomed.center()));
    }
}
