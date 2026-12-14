//! The spot removal tool in Develop (#131).
//!
//! Q (or Photo ▸ Spot Removal) opens it on the open photo. A click places a
//! spot at the brush size, a drag places and sizes it; its source is found
//! automatically (`render_core::auto_source`) and shown, with a line to
//! the spot, while the spot is selected. Either circle drags. Every
//! operation is one undo step ("Add Spot", "Move Spot", …); a slider drag
//! previews and commits on release. Done closes the tool; Cancel undoes
//! back to where it opened.
//!
//! Spots are kept in the stored (sensor) frame ([`image_domain::Spot`]):
//! dust sits on the sensor, so they stay on it through crop, rotation,
//! perspective and lens warps, and land on the same dust when pasted onto
//! another frame of the shoot. [`SpotView`] maps them to the screen and
//! back through the view's framing; the overlay keeps its screen size at
//! any zoom (#147) apart from the circles, which are the spots.
//!
//! [`SpotSession`] is the Slint-free part; the `impl Editor` block connects
//! it to the edit controller and the `SpotState` global.

use std::rc::Rc;

use develop_pyramid::{Framing, ViewState};
use image_domain::{
    DEFAULT_SPOT_FEATHER, DEFAULT_SPOT_RADIUS, MAX_SPOT_RADIUS, MAX_SPOTS, MIN_SPOT_RADIUS, Spot,
    SpotMode,
};
use slint::{ComponentHandle, ModelRc, VecModel};
use viewport_renderer::SpotVisualise;

use crate::edits::Change;
use crate::{AppWindow, Editor, SpotMark, SpotState};

/// How far outside a circle (logical pixels) still grabs it.
const SPOT_REACH: f64 = 4.0;
/// The smallest circle drawn and grabbed (logical pixel radius), so a tiny
/// spot stays visible and reachable at Fit.
const MIN_MARK_RADIUS: f64 = 5.0;
/// How far (logical pixels) a press moves before it is a drag.
const DRAG_THRESHOLD: f64 = 3.0;
/// The provisional source's distance, in radii, until the automatic one is
/// found.
const PROVISIONAL_SOURCE: f64 = 2.2;

/// The Size slider runs 0..=100 over the radius on a log scale: dust is
/// small, so most of its travel goes to small spots.
pub fn size_position(radius: f32) -> f32 {
    let span = (MAX_SPOT_RADIUS / MIN_SPOT_RADIUS).ln();
    (100.0 * (radius.clamp(MIN_SPOT_RADIUS, MAX_SPOT_RADIUS) / MIN_SPOT_RADIUS).ln() / span)
        .clamp(0.0, 100.0)
}

/// The radius at Size slider position `position`.
pub fn size_radius(position: f32) -> f32 {
    let span = (MAX_SPOT_RADIUS / MIN_SPOT_RADIUS).ln();
    (MIN_SPOT_RADIUS * (span * position.clamp(0.0, 100.0) / 100.0).exp())
        .clamp(MIN_SPOT_RADIUS, MAX_SPOT_RADIUS)
}

/// What new spots are made with, and what the toolbar shows with no spot
/// selected.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpotBrush {
    pub mode: SpotMode,
    pub radius: f32,
    pub feather: f32,
    pub opacity: f32,
}

impl Default for SpotBrush {
    fn default() -> Self {
        Self {
            mode: SpotMode::Heal,
            radius: DEFAULT_SPOT_RADIUS,
            feather: DEFAULT_SPOT_FEATHER,
            opacity: 1.0,
        }
    }
}

/// The open photo's stored frame on screen: the view's framing and zoom.
#[derive(Clone, Copy, Debug)]
pub struct SpotView {
    pub framing: Framing,
    pub view: ViewState,
}

impl SpotView {
    pub fn stored(&self) -> (u32, u32) {
        self.framing.stored_size()
    }

    /// The screen point (physical pixels) of stored pixel `point`.
    pub fn to_screen(self, point: (f64, f64)) -> Option<(f64, f64)> {
        Some(
            self.view
                .image_to_screen(self.framing.stored_to_output(point)?),
        )
    }

    /// The stored pixel under screen point `screen`.
    pub fn to_stored(self, screen: (f64, f64)) -> Option<(f64, f64)> {
        self.framing
            .output_to_stored()
            .apply(self.view.screen_to_image(screen))
    }

    /// Screen pixels per stored pixel around `point`.
    fn scale_at(&self, point: (f64, f64)) -> f64 {
        let fallback = self.view.zoom();
        let (Some(a), Some(b), Some(c)) = (
            self.to_screen(point),
            self.to_screen((point.0 + 1.0, point.1)),
            self.to_screen((point.0, point.1 + 1.0)),
        ) else {
            return fallback;
        };
        let length = |p: (f64, f64)| (p.0 - a.0).hypot(p.1 - a.1);
        let scale = 0.5 * (length(b) + length(c));
        if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            fallback
        }
    }

    /// A circle of `radius` stored pixels around `centre` on screen: its
    /// centre and radius (physical pixels).
    fn circle(&self, centre: (f64, f64), radius: f64) -> Option<((f64, f64), f64)> {
        Some((self.to_screen(centre)?, radius * self.scale_at(centre)))
    }

    fn within(&self, point: (f64, f64)) -> bool {
        let (width, height) = self.stored();
        (0.0..=f64::from(width)).contains(&point.0) && (0.0..=f64::from(height)).contains(&point.1)
    }

    /// `point` (stored pixels) as fractions of the frame, clamped into it.
    fn fraction(&self, point: (f64, f64)) -> (f32, f32) {
        let (width, height) = self.stored();
        (
            (point.0 / f64::from(width)).clamp(0.0, 1.0) as f32,
            (point.1 / f64::from(height)).clamp(0.0, 1.0) as f32,
        )
    }

    fn long_side(&self) -> f64 {
        let (width, height) = self.stored();
        f64::from(width.max(height))
    }
}

/// Which circle of a spot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpotPart {
    Spot,
    Source,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Grab {
    /// A new spot: a drag sizes it from its centre (stored pixels).
    Create { index: usize, centre: (f64, f64) },
    /// A circle, held `offset` stored pixels from its centre.
    Move {
        index: usize,
        part: SpotPart,
        offset: (f64, f64),
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Drag {
    grab: Grab,
    from: (f64, f64),
    moved: bool,
}

/// What a release did, to record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Release {
    /// Nothing to record (a press that only selected).
    None,
    /// A new spot, which still needs its automatic source.
    Added(usize),
    Moved(SpotPart),
}

/// What the overlay draws for one spot, in physical viewport pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mark {
    pub index: usize,
    pub centre: (f64, f64),
    pub radius: f64,
    /// The source, drawn while the spot is selected.
    pub source: Option<((f64, f64), f64)>,
    pub selected: bool,
    pub mode: SpotMode,
}

/// One spot tool session on the open photo.
#[derive(Debug)]
pub struct SpotSession {
    /// The step undo would revert when the tool opened: Cancel undoes back
    /// to it.
    opened_at: Option<u64>,
    selected: Option<usize>,
    drag: Option<Drag>,
    pub brush: SpotBrush,
    pub visualise: SpotVisualise,
    /// The label to commit a slider's preview with on release.
    adjusting: Option<&'static str>,
}

impl SpotSession {
    pub fn new(opened_at: Option<u64>, brush: SpotBrush) -> Self {
        Self {
            opened_at,
            selected: None,
            drag: None,
            brush,
            visualise: SpotVisualise {
                enabled: false,
                threshold: SpotVisualise::DEFAULT_THRESHOLD,
            },
            adjusting: None,
        }
    }

    pub fn opened_at(&self) -> Option<u64> {
        self.opened_at
    }

    /// The selected spot, if it is still one of `count`.
    pub fn selected(&self, count: usize) -> Option<usize> {
        self.selected.filter(|&index| index < count)
    }

    pub fn select(&mut self, index: Option<usize>) {
        self.selected = index;
    }

    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// The overlay's marks.
    pub fn marks(&self, spots: &[Spot], view: &SpotView, scale_factor: f64) -> Vec<Mark> {
        let stored = view.stored();
        let selected = self.selected(spots.len());
        let least = MIN_MARK_RADIUS * scale_factor;
        spots
            .iter()
            .enumerate()
            .filter_map(|(index, spot)| {
                let radius = spot.radius_px(stored);
                let (centre, on_screen) = view.circle(spot.centre_px(stored), radius)?;
                let source = (selected == Some(index))
                    .then(|| view.circle(spot.source_px(stored), radius))
                    .flatten()
                    .map(|(at, size)| (at, size.max(least)));
                Some(Mark {
                    index,
                    centre,
                    radius: on_screen.max(least),
                    source,
                    selected: selected == Some(index),
                    mode: spot.mode,
                })
            })
            .collect()
    }

    /// The circle under `screen` whose centre is nearest: the spots and
    /// the selected spot's source (small circles at fit overlap). On a tie
    /// the spot wins, the last placed on top.
    pub fn hit(
        &self,
        spots: &[Spot],
        view: &SpotView,
        screen: (f64, f64),
        scale_factor: f64,
    ) -> Option<(usize, SpotPart)> {
        let reach = SPOT_REACH * scale_factor;
        let marks = self.marks(spots, view, scale_factor);
        let distance = |centre: (f64, f64)| (screen.0 - centre.0).hypot(screen.1 - centre.1);
        let circles = marks.iter().rev().flat_map(|mark| {
            let spot = (mark.index, SpotPart::Spot, mark.centre, mark.radius);
            let source = mark
                .source
                .map(|(centre, radius)| (mark.index, SpotPart::Source, centre, radius));
            std::iter::once(spot).chain(source)
        });
        let mut best: Option<(usize, SpotPart, f64)> = None;
        for (index, part, centre, radius) in circles {
            let away = distance(centre);
            if away <= radius + reach && best.is_none_or(|(_, _, nearest)| away < nearest) {
                best = Some((index, part, away));
            }
        }
        best.map(|(index, part, _)| (index, part))
    }

    /// A press: grabs a circle, or places a new spot at the brush size.
    /// Returns whether `spots` changed.
    pub fn pointer_down(
        &mut self,
        spots: &mut Vec<Spot>,
        view: &SpotView,
        screen: (f64, f64),
        scale_factor: f64,
    ) -> bool {
        self.drag = None;
        let stored = view.stored();
        if let Some((index, part)) = self.hit(spots, view, screen, scale_factor) {
            self.selected = Some(index);
            let centre = match part {
                SpotPart::Spot => spots[index].centre_px(stored),
                SpotPart::Source => spots[index].source_px(stored),
            };
            let offset = view
                .to_stored(screen)
                .map_or((0.0, 0.0), |at| (at.0 - centre.0, at.1 - centre.1));
            self.drag = Some(Drag {
                grab: Grab::Move {
                    index,
                    part,
                    offset,
                },
                from: screen,
                moved: false,
            });
            return false;
        }
        let Some(centre) = view.to_stored(screen).filter(|at| view.within(*at)) else {
            self.selected = None;
            return false;
        };
        if spots.len() >= MAX_SPOTS {
            self.selected = None;
            return false;
        }
        let (x, y) = view.fraction(centre);
        let mut spot = Spot {
            mode: self.brush.mode,
            x,
            y,
            source_x: x,
            source_y: y,
            radius: self.brush.radius,
            feather: self.brush.feather,
            opacity: self.brush.opacity,
        };
        place_provisional_source(&mut spot, view);
        spots.push(spot);
        let index = spots.len() - 1;
        self.selected = Some(index);
        self.drag = Some(Drag {
            grab: Grab::Create { index, centre },
            from: screen,
            moved: false,
        });
        true
    }

    /// Continues a drag; returns whether `spots` changed.
    pub fn pointer_move(
        &mut self,
        spots: &mut [Spot],
        view: &SpotView,
        screen: (f64, f64),
        scale_factor: f64,
    ) -> bool {
        let Some(drag) = self.drag.as_mut() else {
            return false;
        };
        if !drag.moved {
            let distance = (screen.0 - drag.from.0).hypot(screen.1 - drag.from.1);
            if distance <= DRAG_THRESHOLD * scale_factor {
                return false;
            }
            drag.moved = true;
        }
        let Some(at) = view.to_stored(screen) else {
            return false;
        };
        match drag.grab {
            Grab::Create { index, centre } => {
                let Some(spot) = spots.get_mut(index) else {
                    return false;
                };
                let radius = (at.0 - centre.0).hypot(at.1 - centre.1) / view.long_side();
                spot.radius = (radius as f32).clamp(MIN_SPOT_RADIUS, MAX_SPOT_RADIUS);
                place_provisional_source(spot, view);
                true
            }
            Grab::Move {
                index,
                part,
                offset,
            } => {
                let Some(spot) = spots.get_mut(index) else {
                    return false;
                };
                let (x, y) = view.fraction((at.0 - offset.0, at.1 - offset.1));
                let before = *spot;
                match part {
                    SpotPart::Spot => (spot.x, spot.y) = (x, y),
                    SpotPart::Source => (spot.source_x, spot.source_y) = (x, y),
                }
                *spot != before
            }
        }
    }

    /// Ends a drag: what to record.
    pub fn pointer_up(&mut self) -> Release {
        match self.drag.take() {
            Some(Drag {
                grab: Grab::Create { index, .. },
                ..
            }) => Release::Added(index),
            Some(Drag {
                grab: Grab::Move { part, .. },
                moved: true,
                ..
            }) => Release::Moved(part),
            _ => Release::None,
        }
    }

    /// Forgets a drag (the tool closes, or another photo opens).
    pub fn forget_drag(&mut self) {
        self.drag = None;
    }
}

/// Puts `spot`'s source a little way off, inside the frame, until the
/// automatic one is found: right, left, below or above.
fn place_provisional_source(spot: &mut Spot, view: &SpotView) {
    let stored = view.stored();
    let centre = spot.centre_px(stored);
    let radius = spot.radius_px(stored);
    let distance = PROVISIONAL_SOURCE * radius;
    let fits = |point: (f64, f64)| {
        point.0 - radius >= 0.0
            && point.1 - radius >= 0.0
            && point.0 + radius <= f64::from(stored.0)
            && point.1 + radius <= f64::from(stored.1)
    };
    let candidates = [
        (centre.0 + distance, centre.1),
        (centre.0 - distance, centre.1),
        (centre.0, centre.1 + distance),
        (centre.0, centre.1 - distance),
    ];
    let source = candidates
        .into_iter()
        .find(|point| fits(*point))
        .unwrap_or(candidates[0]);
    (spot.source_x, spot.source_y) = view.fraction(source);
}

/// The pointer shape over the photo: "move" over a circle, else "add".
pub fn cursor(hit: Option<(usize, SpotPart)>) -> &'static str {
    if hit.is_some() { "move" } else { "add" }
}

impl Editor {
    pub(crate) fn spotting(&self) -> bool {
        self.spots.borrow().is_some()
    }

    fn spot_scale_factor(&self) -> f64 {
        self.app
            .upgrade()
            .map_or(1.0, |app| f64::from(app.window().scale_factor()))
    }

    fn spot_view(&self) -> Option<SpotView> {
        Some(SpotView {
            framing: self.develop.framing()?,
            view: self.develop.view_state()?,
        })
    }

    /// Opens the spot tool on the open photo, once it is developed (not
    /// while comparing).
    pub(crate) fn open_spots(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        if self.spotting() || self.comparing() || !app.get_controls_enabled() {
            return;
        }
        if self.develop.crop_source().is_none() {
            return;
        }
        self.finish_crop_tool();
        self.finish_masks();
        let dropped = self.edits.borrow_mut().cancel_preview();
        if dropped.needs_render() {
            self.apply(Ok(dropped));
        }
        if self.before.get() {
            self.set_before(&app, false);
            self.render(&app);
        }
        let opened_at = self.edits.borrow().undo_seq();
        let brush = self.spot_brush.get();
        *self.spots.borrow_mut() = Some(SpotSession::new(opened_at, brush));
        let state = app.global::<SpotState>();
        state.set_size_default(size_position(DEFAULT_SPOT_RADIUS));
        state.set_active(true);
        self.publish_spots();
    }

    /// Commits a spot drag or slider preview in flight as its step; the
    /// tool stays open.
    pub(crate) fn settle_spots(&self) {
        let label = {
            let mut spots = self.spots.borrow_mut();
            let Some(session) = spots.as_mut() else {
                return;
            };
            let label = match session.pointer_up() {
                Release::Added(_) => Some("Add Spot"),
                Release::Moved(SpotPart::Spot) => Some("Move Spot"),
                Release::Moved(SpotPart::Source) => Some("Move Spot Source"),
                Release::None => None,
            };
            label.or(session.adjusting.take())
        };
        if let Some(label) = label {
            let change = self.edits.borrow_mut().commit(label);
            self.apply(Ok(change));
        }
    }

    /// Closes the spot tool, keeping its steps. Returns whether it was
    /// open.
    pub(crate) fn finish_spots(&self) -> bool {
        if !self.spotting() {
            return false;
        }
        self.settle_spots();
        self.close_spots();
        true
    }

    /// Closes the spot tool, undoing its steps.
    pub(crate) fn cancel_spots(&self) {
        if !self.spotting() {
            return;
        }
        if self.refuse_paused_edit() {
            return;
        }
        self.settle_spots();
        let opened_at = self
            .spots
            .borrow()
            .as_ref()
            .and_then(SpotSession::opened_at);
        let mut change = Change::None;
        {
            let mut edits = self.edits.borrow_mut();
            // Steps are numbered in order: undo every one made since.
            while edits.undo_seq() > opened_at {
                let before = edits.undo_seq();
                change = edits.undo();
                if edits.undo_seq() >= before {
                    drop(edits);
                    self.apply(Ok(change));
                    return;
                }
            }
        }
        self.close_spots();
        self.apply(Ok(change));
    }

    /// Leaves the tool without recording anything (its edits were
    /// replaced).
    pub(crate) fn close_spots(&self) {
        let Some(session) = self.spots.borrow_mut().take() else {
            return;
        };
        self.spot_brush.set(session.brush);
        self.develop.set_spot_visualise(SpotVisualise::OFF);
        if let Some(app) = self.app.upgrade() {
            let state = app.global::<SpotState>();
            state.set_active(false);
            state.set_visualise(false);
            state.set_spots(ModelRc::default());
            app.invoke_focus_current();
        }
    }

    /// Runs `change` on the session and the live spots; previews the
    /// result, committing it as `commit` when given.
    pub(crate) fn change_spots(
        &self,
        commit: Option<&str>,
        change: impl FnOnce(&mut SpotSession, &mut Vec<Spot>) -> bool,
    ) -> bool {
        let mut spots = self.edits.borrow().spots().to_vec();
        let changed = {
            let mut session = self.spots.borrow_mut();
            let mut detached = None;
            let session = match session.as_mut() {
                Some(session) => session,
                // Commands edit spots with the tool closed too.
                None => detached.insert(SpotSession::new(None, self.spot_brush.get())),
            };
            change(session, &mut spots)
        };
        if changed {
            let result = {
                let mut edits = self.edits.borrow_mut();
                edits.preview_spots(&spots).map(|preview| match commit {
                    Some(label) => match edits.commit(label) {
                        Change::None => preview,
                        committed => committed,
                    },
                    None => preview,
                })
            };
            self.apply(result);
        }
        self.publish_spots();
        changed
    }

    /// Mirrors the session and the spots into `SpotState`.
    pub(crate) fn publish_spots(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let state = app.global::<SpotState>();
        let spots = self.edits.borrow().spots().to_vec();
        let session = self.spots.borrow();
        let Some(session) = session.as_ref() else {
            return;
        };
        let selected = session.selected(spots.len());
        let shown = selected.map_or(session.brush, |index| {
            let spot = spots[index];
            SpotBrush {
                mode: spot.mode,
                radius: spot.radius,
                feather: spot.feather,
                opacity: spot.opacity,
            }
        });
        state.set_count(spots.len() as i32);
        state.set_selected(selected.is_some());
        state.set_mode(shown.mode.id().into());
        state.set_size(size_position(shown.radius));
        let stored = self
            .develop
            .crop_source()
            .map_or((1, 1), |(stored, ..)| stored);
        let pixels = f64::from(shown.radius) * f64::from(stored.0.max(stored.1));
        state.set_size_label(format!("{pixels:.0} px").into());
        state.set_feather(shown.feather * 100.0);
        state.set_opacity(shown.opacity * 100.0);
        state.set_visualise(session.visualise.enabled);
        state.set_threshold(f32::from(session.visualise.threshold));
        let marks = self.spot_view().map_or_else(Vec::new, |view| {
            session.marks(&spots, &view, self.spot_scale_factor())
        });
        let marks: Vec<SpotMark> = marks
            .into_iter()
            .map(|mark| {
                let (source, source_radius) = mark.source.unwrap_or((mark.centre, 0.0));
                SpotMark {
                    x: mark.centre.0 as f32,
                    y: mark.centre.1 as f32,
                    r: mark.radius as f32,
                    sx: source.0 as f32,
                    sy: source.1 as f32,
                    sr: source_radius as f32,
                    selected: mark.selected,
                    clone: mark.mode == SpotMode::Clone,
                }
            })
            .collect();
        state.set_spots(ModelRc::new(VecModel::from(marks)));
    }

    fn spot_pointer_down(&self, screen: (f64, f64)) {
        self.develop.hover(screen);
        if let Some(app) = self.app.upgrade() {
            app.invoke_focus_current();
        }
        let Some(view) = self.spot_view() else {
            return;
        };
        let scale = self.spot_scale_factor();
        self.change_spots(None, |session, spots| {
            session.pointer_down(spots, &view, screen, scale)
        });
    }

    fn spot_pointer_move(&self, screen: (f64, f64)) {
        self.develop.hover(screen);
        let Some(view) = self.spot_view() else {
            return;
        };
        let scale = self.spot_scale_factor();
        let dragging = self
            .spots
            .borrow()
            .as_ref()
            .is_some_and(SpotSession::is_dragging);
        if dragging {
            self.change_spots(None, |session, spots| {
                session.pointer_move(spots, &view, screen, scale)
            });
            return;
        }
        let hit = {
            let spots = self.edits.borrow().spots().to_vec();
            self.spots
                .borrow()
                .as_ref()
                .map(|session| session.hit(&spots, &view, screen, scale))
        };
        if let (Some(app), Some(hit)) = (self.app.upgrade(), hit) {
            app.global::<SpotState>().set_cursor(cursor(hit).into());
        }
    }

    fn spot_pointer_up(&self) {
        let release = self
            .spots
            .borrow_mut()
            .as_mut()
            .map_or(Release::None, SpotSession::pointer_up);
        match release {
            Release::None => self.publish_spots(),
            Release::Added(index) => {
                self.auto_source(index);
                let change = self.edits.borrow_mut().commit("Add Spot");
                self.apply(Ok(change));
            }
            Release::Moved(part) => {
                let label = match part {
                    SpotPart::Spot => "Move Spot",
                    SpotPart::Source => "Move Spot Source",
                };
                let change = self.edits.borrow_mut().commit(label);
                self.apply(Ok(change));
            }
        }
    }

    /// Gives spot `index` the source with the least boundary mismatch,
    /// as a preview. A photo not yet decoded keeps the provisional one.
    pub(crate) fn auto_source(&self, index: usize) {
        let Some(mosaic) = self.develop.mosaic() else {
            return;
        };
        let Some(spot) = self.edits.borrow().spots().get(index).copied() else {
            return;
        };
        match render_core::auto_source(&mosaic, spot) {
            Ok(Some((x, y))) => {
                self.change_spots(None, |_, spots| {
                    let spot = &mut spots[index];
                    (spot.source_x, spot.source_y) = (x, y);
                    true
                });
            }
            Ok(None) => {}
            Err(error) => eprintln!("photo-workflow warning: spot source: {error}"),
        }
    }

    /// Sets the selected spot's (else the brush's) mode, size, feather or
    /// opacity: a preview while `commit` is `None` (a slider drag), else
    /// one step.
    pub(crate) fn adjust_spot(
        &self,
        label: &'static str,
        commit: bool,
        change: impl Fn(&mut SpotBrush),
    ) {
        let stored = self.spots.borrow_mut().as_mut().is_some_and(|session| {
            session.adjusting = (!commit).then_some(label);
            true
        });
        if !stored {
            return;
        }
        self.change_spots(commit.then_some(label), |session, spots| {
            match session.selected(spots.len()) {
                Some(index) => {
                    let spot = &mut spots[index];
                    let mut brush = SpotBrush {
                        mode: spot.mode,
                        radius: spot.radius,
                        feather: spot.feather,
                        opacity: spot.opacity,
                    };
                    change(&mut brush);
                    let before = *spot;
                    spot.mode = brush.mode;
                    spot.radius = brush.radius.clamp(MIN_SPOT_RADIUS, MAX_SPOT_RADIUS);
                    spot.feather = brush.feather.clamp(0.0, 1.0);
                    spot.opacity = brush.opacity.clamp(0.0, 1.0);
                    *spot != before
                }
                None => {
                    change(&mut session.brush);
                    session.brush.radius =
                        session.brush.radius.clamp(MIN_SPOT_RADIUS, MAX_SPOT_RADIUS);
                    false
                }
            }
        });
    }

    /// A slider released: commits its preview.
    pub(crate) fn spot_slider_released(&self) {
        let label = self
            .spots
            .borrow_mut()
            .as_mut()
            .and_then(|session| session.adjusting.take());
        if let Some(label) = label {
            let change = self.edits.borrow_mut().commit(label);
            self.apply(Ok(change));
        }
        self.publish_spots();
    }

    /// Removes the selected spot as one step.
    pub(crate) fn remove_selected_spot(&self) -> bool {
        self.change_spots(Some("Remove Spot"), |session, spots| {
            let Some(index) = session.selected(spots.len()) else {
                return false;
            };
            spots.remove(index);
            session.select(None);
            true
        })
    }

    /// Removes every spot as one step.
    pub(crate) fn reset_spots(&self) {
        if let Some(session) = self.spots.borrow_mut().as_mut() {
            session.select(None);
            session.forget_drag();
        }
        let change = self.edits.borrow_mut().reset_spots();
        self.apply(Ok(change));
    }

    pub(crate) fn set_spot_visualise(&self, enabled: Option<bool>, threshold: Option<u8>) {
        let visualise = {
            let mut spots = self.spots.borrow_mut();
            let Some(session) = spots.as_mut() else {
                return;
            };
            if let Some(enabled) = enabled {
                session.visualise.enabled = enabled;
            }
            if let Some(threshold) = threshold {
                session.visualise.threshold = threshold.min(100);
            }
            session.visualise
        };
        self.develop.set_spot_visualise(visualise);
        self.publish_spots();
    }

    /// The spot tool for `ui.inspect`: the selection, the brush, the
    /// visualise mode and each spot on screen (physical viewport pixels).
    pub(crate) fn inspect_spot_tool(&self) -> Option<serde_json::Value> {
        let session = self.spots.borrow();
        let session = session.as_ref()?;
        let spots = self.edits.borrow().spots().to_vec();
        let round = |value: f64| (value * 10.0).round() / 10.0;
        let marks: Vec<serde_json::Value> = self
            .spot_view()
            .map(|view| session.marks(&spots, &view, self.spot_scale_factor()))
            .unwrap_or_default()
            .iter()
            .map(|mark| {
                serde_json::json!({
                    "centre": [round(mark.centre.0), round(mark.centre.1)],
                    "radius": round(mark.radius),
                    "source": mark.source.map(|(at, _)| [round(at.0), round(at.1)]),
                })
            })
            .collect();
        Some(serde_json::json!({
            "selected": session.selected(spots.len()),
            "dragging": session.is_dragging(),
            "brush": {
                "mode": session.brush.mode.id(),
                "radius": session.brush.radius,
                "feather": session.brush.feather,
                "opacity": session.brush.opacity,
            },
            "visualise": {
                "enabled": session.visualise.enabled,
                "threshold": session.visualise.threshold,
            },
            "on_screen": marks,
        }))
    }
}

/// The spots for `ui.inspect`, as stored (fractions of the stored frame).
pub(crate) fn inspect_spots(spots: &[Spot], framing: Option<Framing>) -> Vec<serde_json::Value> {
    spots
        .iter()
        .map(|spot| {
            let mut json = serde_json::json!({
                "mode": spot.mode.id(),
                "x": spot.x,
                "y": spot.y,
                "source_x": spot.source_x,
                "source_y": spot.source_y,
                "radius": spot.radius,
                "feather": spot.feather,
                "opacity": spot.opacity,
            });
            // Where it lands in the developed (cropped, turned, warped)
            // frame an export shows: fractions of its width and height,
            // the radius a fraction of its long side.
            if let Some(framing) = framing {
                let stored = framing.stored_size();
                let output = framing.output_size();
                let output = (f64::from(output.0), f64::from(output.1));
                let fraction = |point: (f64, f64)| (point.0 / output.0, point.1 / output.1);
                let centre = framing.stored_to_output(spot.centre_px(stored));
                let source = framing.stored_to_output(spot.source_px(stored));
                let edge = framing.stored_to_output({
                    let (x, y) = spot.centre_px(stored);
                    (x + spot.radius_px(stored), y)
                });
                if let (Some(centre), Some(source), Some(edge)) = (centre, source, edge) {
                    let radius = (edge.0 - centre.0).hypot(edge.1 - centre.1);
                    let (x, y) = fraction(centre);
                    let (source_x, source_y) = fraction(source);
                    json["output"] = serde_json::json!({
                        "x": x,
                        "y": y,
                        "source_x": source_x,
                        "source_y": source_y,
                        "radius": radius / output.0.max(output.1),
                    });
                }
            }
            json
        })
        .collect()
}

/// Routes `SpotState` callbacks to `editor`.
pub fn install_callbacks(app: &AppWindow, editor: &Rc<Editor>) {
    let state = app.global::<SpotState>();
    let weak = Rc::downgrade(editor);
    state.on_toggle(move || {
        if let Some(editor) = weak.upgrade()
            && !editor.finish_spots()
        {
            editor.open_spots();
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_done(move || {
        if let Some(editor) = weak.upgrade() {
            editor.finish_spots();
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_cancel(move || {
        if let Some(editor) = weak.upgrade() {
            editor.cancel_spots();
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_pointer_down(move |x, y| {
        if let Some(editor) = weak.upgrade() {
            editor.spot_pointer_down((f64::from(x), f64::from(y)));
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_pointer_move(move |x, y| {
        if let Some(editor) = weak.upgrade() {
            editor.spot_pointer_move((f64::from(x), f64::from(y)));
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_pointer_up(move |_, _| {
        if let Some(editor) = weak.upgrade() {
            editor.spot_pointer_up();
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_set_mode(move |mode| {
        let (Some(editor), Some(mode)) = (weak.upgrade(), SpotMode::from_id(&mode)) else {
            return;
        };
        editor.adjust_spot("Spot Mode", true, |brush| brush.mode = mode);
    });
    let weak = Rc::downgrade(editor);
    state.on_size_changed(move |position| {
        if let Some(editor) = weak.upgrade() {
            editor.adjust_spot("Resize Spot", false, |brush| {
                brush.radius = size_radius(position);
            });
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_feather_changed(move |percent| {
        if let Some(editor) = weak.upgrade() {
            editor.adjust_spot("Spot Feather", false, |brush| {
                brush.feather = percent / 100.0;
            });
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_opacity_changed(move |percent| {
        if let Some(editor) = weak.upgrade() {
            editor.adjust_spot("Spot Opacity", false, |brush| {
                brush.opacity = percent / 100.0;
            });
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_slider_released(move || {
        if let Some(editor) = weak.upgrade() {
            editor.spot_slider_released();
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_slider_reset(move |slider| {
        let Some(editor) = weak.upgrade() else {
            return;
        };
        let defaults = SpotBrush::default();
        match slider.as_str() {
            "size" => editor.adjust_spot("Resize Spot", true, |brush| {
                brush.radius = defaults.radius;
            }),
            "feather" => editor.adjust_spot("Spot Feather", true, |brush| {
                brush.feather = defaults.feather;
            }),
            "opacity" => editor.adjust_spot("Spot Opacity", true, |brush| {
                brush.opacity = defaults.opacity;
            }),
            _ => {}
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_remove(move || {
        if let Some(editor) = weak.upgrade() {
            editor.remove_selected_spot();
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_reset(move || {
        if let Some(editor) = weak.upgrade() {
            editor.reset_spots();
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_toggle_visualise(move || {
        if let Some(editor) = weak.upgrade() {
            let enabled = editor.develop.spot_visualise().enabled;
            editor.set_spot_visualise(Some(!enabled), None);
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_threshold_changed(move |threshold| {
        if let Some(editor) = weak.upgrade() {
            editor.set_spot_visualise(None, Some(threshold.round().clamp(0.0, 100.0) as u8));
        }
    });
}

#[cfg(test)]
mod tests {
    use develop_pyramid::Orientation;
    use image_domain::Geometry;

    use super::*;

    fn view() -> SpotView {
        let framing = Framing::new((4000, 3000), Orientation::NORMAL, Geometry::default(), None);
        // Fit: 1000 × 750 on screen.
        SpotView {
            framing,
            view: ViewState::new(framing.output_size(), (1000, 750)),
        }
    }

    #[test]
    fn the_size_slider_is_logarithmic_and_round_trips() {
        assert_eq!(size_position(MIN_SPOT_RADIUS), 0.0);
        assert!((size_position(MAX_SPOT_RADIUS) - 100.0).abs() < 1e-3);
        let default = size_position(DEFAULT_SPOT_RADIUS);
        assert!((40.0..50.0).contains(&default), "{default}");
        for position in [0.0, 12.5, 43.0, 99.0] {
            assert!((size_position(size_radius(position)) - position).abs() < 1e-3);
        }
    }

    #[test]
    fn a_click_places_a_spot_and_a_drag_sizes_it() {
        let view = view();
        let mut session = SpotSession::new(None, SpotBrush::default());
        let mut spots = Vec::new();
        assert!(session.pointer_down(&mut spots, &view, (500.0, 375.0), 1.0));
        assert_eq!(spots.len(), 1);
        assert!((spots[0].x - 0.5).abs() < 1e-4 && (spots[0].y - 0.5).abs() < 1e-4);
        assert_eq!(spots[0].radius, DEFAULT_SPOT_RADIUS);
        assert!(
            spots[0].source_x > spots[0].x,
            "provisional source to the right"
        );
        // Within the drag threshold: still a click.
        assert!(!session.pointer_move(&mut spots, &view, (502.0, 375.0), 1.0));
        assert!(session.pointer_move(&mut spots, &view, (520.0, 375.0), 1.0));
        // 20 screen px = 80 stored px of a 4000 px long side.
        assert!((spots[0].radius - 0.02).abs() < 1e-4, "{}", spots[0].radius);
        assert_eq!(session.pointer_up(), Release::Added(0));
        assert_eq!(session.selected(1), Some(0));

        // A press on the spot grabs it and moves only its centre.
        let source = (spots[0].source_x, spots[0].source_y);
        assert!(!session.pointer_down(&mut spots, &view, (505.0, 375.0), 1.0));
        assert!(session.pointer_move(&mut spots, &view, (605.0, 375.0), 1.0));
        assert!((spots[0].x - 0.6).abs() < 1e-4);
        assert_eq!((spots[0].source_x, spots[0].source_y), source);
        assert_eq!(session.pointer_up(), Release::Moved(SpotPart::Spot));

        // The selected spot's source drags on its own.
        let at = view
            .to_screen(spots[0].source_px(view.stored()))
            .expect("on screen");
        assert_eq!(
            session.hit(&spots, &view, at, 1.0),
            Some((0, SpotPart::Source))
        );
        assert!(!session.pointer_down(&mut spots, &view, at, 1.0));
        assert!(session.pointer_move(&mut spots, &view, (at.0, at.1 + 50.0), 1.0));
        assert_eq!(session.pointer_up(), Release::Moved(SpotPart::Source));
        assert!((spots[0].x - 0.6).abs() < 1e-4, "the spot stays");
        // A press that does not move records nothing.
        assert!(!session.pointer_down(&mut spots, &view, (600.0, 375.0), 1.0));
        assert_eq!(session.pointer_up(), Release::None);
        // Outside the photo nothing is placed.
        let mut letterboxed = view;
        letterboxed.view = ViewState::new(view.framing.output_size(), (1400, 750));
        assert!(!session.pointer_down(&mut spots, &letterboxed, (10.0, 10.0), 1.0));
        assert_eq!(spots.len(), 1);
    }

    #[test]
    fn spots_keep_their_screen_size_floor_and_follow_the_zoom() {
        let mut view = view();
        let session = SpotSession::new(None, SpotBrush::default());
        let spot = Spot {
            mode: SpotMode::Clone,
            x: 0.25,
            y: 0.25,
            source_x: 0.3,
            source_y: 0.25,
            radius: MIN_SPOT_RADIUS,
            feather: 0.5,
            opacity: 1.0,
        };
        let fit = session.marks(&[spot], &view, 2.0);
        assert_eq!(fit[0].radius, MIN_MARK_RADIUS * 2.0, "never smaller");
        assert!(fit[0].source.is_none(), "not selected");
        view.view.apply_preset(develop_pyramid::ZoomPreset::Full);
        let full = session.marks(&[spot], &view, 1.0);
        // 0.0005 × 4000 = 2 stored px at 100 %: the floor still holds.
        assert_eq!(full[0].radius, MIN_MARK_RADIUS);
        assert_eq!(full[0].mode, SpotMode::Clone);
    }

    #[test]
    fn a_spot_drawn_over_a_turned_photo_lands_on_the_sensor() {
        let framing = Framing::new(
            (4000, 3000),
            Orientation::NORMAL,
            Geometry {
                quarter_turns: 1,
                ..Geometry::default()
            },
            None,
        );
        let view = SpotView {
            framing,
            view: ViewState::new(framing.output_size(), (750, 1000)),
        };
        let mut session = SpotSession::new(None, SpotBrush::default());
        let mut spots = Vec::new();
        // The top-left of the turned (portrait) view.
        assert!(session.pointer_down(&mut spots, &view, (75.0, 100.0), 1.0));
        let back = view
            .to_screen(spots[0].centre_px(view.stored()))
            .expect("on screen");
        assert!((back.0 - 75.0).abs() < 0.5 && (back.1 - 100.0).abs() < 0.5);
        // Turned clockwise, the view's top-left is the sensor's bottom-left.
        assert!(spots[0].x < 0.5 && spots[0].y > 0.5, "{:?}", spots[0]);
    }

    /// Spots are kept in the sensor frame, so with the lens profile (#92)
    /// on or off they stay on the dust they were drawn on; the overlay
    /// shows them where the warp takes it.
    #[test]
    fn a_spot_stays_on_its_dust_with_the_lens_profile_on_and_off() {
        let stored = (6000, 4000);
        let lens = image_domain::LensDistortion::new(stored, [-0.04, 0.0, 0.006]).expect("barrel");
        let view = |geometry| {
            let framing =
                Framing::with_lens(stored, Orientation::NORMAL, geometry, None, Some(lens));
            assert_eq!(framing.output_size(), stored, "the profile fills the frame");
            SpotView {
                framing,
                view: ViewState::new(framing.output_size(), (1500, 1000)),
            }
        };
        let on = view(Geometry::default());
        let off = view(Geometry {
            profile_corrections: false,
            ..Geometry::default()
        });
        assert_ne!(on.framing.lens(), off.framing.lens());

        // Near a corner, where the profile moves content most.
        let click = (150.0, 120.0);
        let mut placed = Vec::new();
        for view in [on, off] {
            let mut spots = Vec::new();
            let mut session = SpotSession::new(None, SpotBrush::default());
            assert!(session.pointer_down(&mut spots, &view, click, 1.0));
            session.pointer_up();
            let spot = spots[0];
            let back = view.to_screen(spot.centre_px(stored)).expect("on screen");
            assert!(
                (back.0 - click.0).hypot(back.1 - click.1) < 0.05,
                "{back:?}"
            );
            placed.push(spot);
        }
        // The same click lands on different dust: the corrected view shows
        // other sensor pixels away from the centre.
        let (on_spot, off_spot) = (placed[0], placed[1]);
        let apart = (on_spot.centre_px(stored).0 - off_spot.centre_px(stored).0)
            .hypot(on_spot.centre_px(stored).1 - off_spot.centre_px(stored).1);
        assert!(apart > 10.0, "{placed:?}");

        // A spot kept on the sensor shows on its dust either way: where
        // the profile moves it, or where the uncorrected frame has it.
        let dust = on_spot.centre_px(stored);
        let shown_on = on.to_screen(dust).expect("on");
        let shown_off = off.to_screen(dust).expect("off");
        assert!((shown_on.0 - click.0).hypot(shown_on.1 - click.1) < 0.05);
        let expected_off = (dust.0 / 4.0, dust.1 / 4.0);
        assert!(
            (shown_off.0 - expected_off.0).hypot(shown_off.1 - expected_off.1) < 1e-6,
            "{shown_off:?} {expected_off:?}"
        );
        // The circle keeps about its size.
        let (centre, radius) = on.circle(dust, 40.0).expect("circle");
        assert!((centre.0 - click.0).abs() < 0.05);
        assert!((radius - 10.0).abs() < 1.0, "{radius}");
        // What an export shows: the same place in the developed frame.
        let inspected = inspect_spots(&placed[..1], Some(on.framing));
        let x = inspected[0]["output"]["x"].as_f64().expect("output");
        assert!((x - click.0 / 1500.0).abs() < 1e-4, "{inspected:?}");
    }
}
