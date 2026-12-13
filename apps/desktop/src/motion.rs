//! Motion in the Develop view (#71): how long zooms glide, from the theme's
//! `DevelopMetrics.zoom-ease`, unless the system asks for reduced motion (macOS
//! Accessibility ▸ Display ▸ Reduce motion), when they jump.

use std::cell::Cell;
use std::time::{Duration, Instant};

use slint::ComponentHandle;

use crate::{AppWindow, Appearance, Metrics};

/// How long Fit / 1:2 / 100 %, click-to-zoom and Z glide now: zero (a
/// jump) under Reduce Motion. Read per gesture, so the setting applies at
/// once.
pub fn zoom_ease(app: &AppWindow) -> Duration {
    if reduced() {
        return Duration::ZERO;
    }
    let millis = app.global::<crate::DevelopMetrics>().get_zoom_ease();
    Duration::from_millis(u64::try_from(millis).unwrap_or(0))
}

/// How long a photo's first complete frame fades in over its stand-in
/// (#196): `DevelopMetrics.photo-crossfade`, or zero (a cut) under Reduce Motion.
pub fn photo_crossfade(app: &AppWindow) -> Duration {
    if reduced() {
        return Duration::ZERO;
    }
    let millis = app.global::<crate::DevelopMetrics>().get_photo_crossfade();
    Duration::from_millis(u64::try_from(millis).unwrap_or(0))
}

/// Whether the system asks apps to reduce motion.
pub fn reduced() -> bool {
    platform::reduce_motion()
}

thread_local! {
    static PINNED: Cell<bool> = const { Cell::new(false) };
}

/// Sets `Appearance.reduce-motion`, which the sections' expand and their
/// carets read (#264), from the system. Called at launch, before each
/// section toggle and when the window becomes active, so a change in
/// System Settings applies at once, as the zooms' does.
pub fn sync_appearance(app: &AppWindow) {
    if PINNED.get() {
        return;
    }
    app.global::<Appearance>().set_reduce_motion(reduced());
}

/// Keeps `Appearance.reduce-motion` as a test sets it on this thread,
/// whatever the system asks.
#[cfg(any(test, feature = "test-support"))]
pub fn pin_appearance(pinned: bool) {
    PINNED.set(pinned);
}

thread_local! {
    static SECTIONS_MOVED: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Notes that the Develop panel's sections or panels were opened or closed,
/// which may start their Metrics.motion-expand (#264).
pub fn note_sections_moved() {
    SECTIONS_MOVED.set(Some(Instant::now()));
}

/// Whether a section may still be growing open or shrinking shut: within
/// Metrics.motion-expand and a frame or two of the last toggle, unless
/// under Reduce Motion. A closing section's rows still show (and are
/// listed) until it is shut, so the control channel's settle waits.
pub fn sections_moving(app: &AppWindow) -> bool {
    if app.global::<Appearance>().get_reduce_motion() {
        return false;
    }
    let expand = u64::try_from(app.global::<Metrics>().get_motion_expand()).unwrap_or(0);
    let until = Duration::from_millis(expand) + Duration::from_millis(50);
    SECTIONS_MOVED.get().is_some_and(|at| at.elapsed() < until)
}

/// Follows the system's Reduce Motion each time the window becomes active.
pub fn follow_system(app: &AppWindow) {
    use slint::winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent};

    let weak = app.as_weak();
    app.window().on_winit_window_event(move |_, event| {
        if let WindowEvent::Focused(true) = event
            && let Some(app) = weak.upgrade()
        {
            sync_appearance(&app);
        }
        EventResult::Propagate
    });
}

#[cfg(target_os = "macos")]
mod platform {
    use objc2_app_kit::NSWorkspace;

    pub fn reduce_motion() -> bool {
        NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    pub fn reduce_motion() -> bool {
        false
    }
}
