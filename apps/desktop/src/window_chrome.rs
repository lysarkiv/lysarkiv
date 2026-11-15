//! Checks that the main window is opaque behind its title bar (#70).
//!
//! Slint's winit backend asks for transparent windows; on macOS winit then
//! makes the `NSWindow` non-opaque with a clear background, and the system
//! title bar has nothing behind it, so the desktop shows through.
//! [`slint_render_bridge::select_wgpu_backend`] turns that request off. This
//! module reads the resulting native window properties back: a non-opaque
//! window is reported on stderr (and fails a debug assertion), and with
//! `PHOTO_WORKFLOW_DEVELOP_TRACE` set the properties are printed at startup
//! and on every Library ↔ Develop switch.

use std::time::Duration;

use slint::ComponentHandle;

use crate::AppWindow;

/// How often, and how many times, the startup check looks for the native
/// window, which only exists once the event loop has started.
const STARTUP_RETRY: Duration = Duration::from_millis(20);
const STARTUP_ATTEMPTS: u32 = 100;

/// Checks the window once it exists. Call before `run()`.
pub fn check_when_shown(app: &AppWindow) {
    schedule_startup_check(app.as_weak(), STARTUP_ATTEMPTS);
}

fn schedule_startup_check(app: slint::Weak<AppWindow>, attempts_left: u32) {
    let delay = if attempts_left == STARTUP_ATTEMPTS {
        Duration::ZERO
    } else {
        STARTUP_RETRY
    };
    slint::Timer::single_shot(delay, move || {
        let Some(window) = app.upgrade() else {
            return;
        };
        if !check(&window, "startup") && attempts_left > 1 {
            schedule_startup_check(app, attempts_left - 1);
        }
    });
}

/// Checks the window now, labelled `moment` in the trace. Returns `false`
/// when there is no native window to check yet (or on platforms without a
/// check).
pub fn check(app: &AppWindow, moment: &str) -> bool {
    let Some(chrome) = platform::inspect(app.window()) else {
        return false;
    };
    if crate::develop::trace_enabled() {
        eprintln!("window chrome ({moment}): {chrome}");
    }
    if !chrome.is_opaque() {
        eprintln!(
            "photo-workflow warning: the window is not opaque; the title bar will show the desktop through it ({chrome})"
        );
    }
    debug_assert!(chrome.is_opaque(), "window is not opaque: {chrome}");
    true
}

#[cfg(target_os = "macos")]
mod platform {
    use std::fmt;

    use objc2::runtime::NSObjectProtocol;
    use objc2_app_kit::{NSColor, NSView, NSWindowStyleMask};
    use slint::winit_030::WinitWindowAccessor;
    use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    /// The `NSWindow` properties that decide whether the title bar has an
    /// opaque backing.
    pub struct Chrome {
        opaque: bool,
        background: String,
        background_alpha: f64,
        background_is_clear: bool,
        titlebar_appears_transparent: bool,
        style_mask: NSWindowStyleMask,
    }

    impl Chrome {
        pub fn is_opaque(&self) -> bool {
            self.opaque
                && !self.background_is_clear
                && self.background_alpha >= 1.0
                && !self.titlebar_appears_transparent
        }
    }

    impl fmt::Display for Chrome {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(
                formatter,
                "isOpaque={} backgroundColor={:?} (alpha {:.2}) titlebarAppearsTransparent={} \
                 styleMask={:?} fullSizeContentView={}",
                self.opaque,
                self.background,
                self.background_alpha,
                self.titlebar_appears_transparent,
                self.style_mask,
                self.style_mask
                    .contains(NSWindowStyleMask::FullSizeContentView),
            )
        }
    }

    /// Reads the `NSWindow` behind Slint's winit window; `None` until the
    /// window has been created.
    pub fn inspect(window: &slint::Window) -> Option<Chrome> {
        window
            .with_winit_window(|winit_window| {
                let handle = winit_window.window_handle().ok()?;
                let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
                    return None;
                };
                // SAFETY: winit's AppKit handle points at the window's
                // content `NSView`, which lives as long as the winit window
                // borrowed here; Slint calls this on the main thread.
                let view: &NSView = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
                let ns_window = view.window()?;
                let background = ns_window.backgroundColor();
                Some(Chrome {
                    opaque: ns_window.isOpaque(),
                    background: format!("{background:?}"),
                    background_alpha: background.alphaComponent(),
                    background_is_clear: background.isEqual(Some(&NSColor::clearColor())),
                    titlebar_appears_transparent: ns_window.titlebarAppearsTransparent(),
                    style_mask: ns_window.styleMask(),
                })
            })
            .flatten()
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use std::fmt;

    /// No native check yet on this platform.
    pub enum Chrome {}

    impl Chrome {
        pub fn is_opaque(&self) -> bool {
            match *self {}
        }
    }

    impl fmt::Display for Chrome {
        fn fmt(&self, _formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            match *self {}
        }
    }

    pub fn inspect(_window: &slint::Window) -> Option<Chrome> {
        None
    }
}
