//! Motion in the Develop view (#71): how long zooms glide, from the theme's
//! `Metrics.zoom-ease`, unless the system asks for reduced motion (macOS
//! Accessibility ▸ Display ▸ Reduce motion), when they jump.

use std::time::Duration;

use slint::ComponentHandle;

use crate::{AppWindow, Metrics};

/// How long Fit / 1:2 / 100 %, click-to-zoom and Z glide now: zero (a
/// jump) under Reduce Motion. Read per gesture, so the setting applies at
/// once.
pub fn zoom_ease(app: &AppWindow) -> Duration {
    if reduced() {
        return Duration::ZERO;
    }
    let millis = app.global::<Metrics>().get_zoom_ease();
    Duration::from_millis(u64::try_from(millis).unwrap_or(0))
}

/// How long a photo's first complete frame fades in over its stand-in
/// (#196): `Metrics.photo-crossfade`, or zero (a cut) under Reduce Motion.
pub fn photo_crossfade(app: &AppWindow) -> Duration {
    if reduced() {
        return Duration::ZERO;
    }
    let millis = app.global::<Metrics>().get_photo_crossfade();
    Duration::from_millis(u64::try_from(millis).unwrap_or(0))
}

/// Whether the system asks apps to reduce motion.
pub fn reduced() -> bool {
    platform::reduce_motion()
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
