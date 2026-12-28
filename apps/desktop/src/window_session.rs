//! The main window belongs to the app, not to a catalog (#369).

use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use develop_settings::files::{Flush, write_atomically};
use serde::{Deserialize, Serialize};
use slint::ComponentHandle;
use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::winit::keyboard::ModifiersState;
use slint::winit_030::winit::window::WindowAttributes;
use slint::winit_030::{EventResult, WinitWindowAccessor};

use crate::AppWindow;

const PREFERRED: (f64, f64) = (1440.0, 900.0);
const MINIMUM: (f64, f64) = (900.0, 560.0);

/// Content rectangle in macOS screen points (origin at the bottom left).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Frame {
    fn contains(self, frame: Self) -> bool {
        frame.width >= MINIMUM.0
            && frame.height >= MINIMUM.1
            && frame.x >= self.x
            && frame.y >= self.y
            && frame.x + frame.width <= self.x + self.width
            && frame.y + frame.height <= self.y + self.height
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub normal: Frame,
    pub screen: u32,
    pub zoomed: bool,
    pub full_screen: bool,
}

impl State {
    pub fn read(path: &Path) -> io::Result<Option<Self>> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(Into::into),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub fn write(self, path: &Path, flush: Flush) -> io::Result<()> {
        write_atomically(path, &serde_json::to_vec(&self)?, flush)
    }
}

/// How long a state must hold before it is kept. A zoom animates through
/// frames that AppKit doesn't report as zoomed yet (#369).
pub const SETTLED: Duration = Duration::from_millis(500);

/// Keeps a window state once it has held for [`SETTLED`], or at once
/// if it came from the user dragging the window.
#[derive(Clone, Copy, Debug, Default)]
pub struct Settle {
    seen: Option<Seen>,
}

#[derive(Clone, Copy, Debug)]
struct Seen {
    state: State,
    since: Instant,
    /// Seen while the user was moving or resizing the window.
    by_user: bool,
}

impl Settle {
    /// The state to keep while the app runs, if any: `state` once it has
    /// held for [`SETTLED`]. `by_user` notes a live move or resize.
    pub fn offer(&mut self, state: State, now: Instant, by_user: bool) -> Option<State> {
        match &mut self.seen {
            Some(seen) if seen.state == state => {
                seen.by_user |= by_user;
                (now.saturating_duration_since(seen.since) >= SETTLED).then_some(state)
            }
            _ => {
                self.seen = Some(Seen {
                    state,
                    since: now,
                    by_user,
                });
                None
            }
        }
    }

    /// The state to keep when quitting or entering full screen, given the
    /// last kept `current`. A newer frame is kept if the user moved or
    /// resized the window to it, if it has held for [`SETTLED`], or if it
    /// has the same size (a move: a zoom always changes the size).
    /// Otherwise the window may be in the middle of a zoom: keep
    /// `current`'s frame and take only the flags.
    pub fn last(&self, state: State, by_user: bool, current: Option<State>, now: Instant) -> State {
        let held = self.seen.is_some_and(|seen| {
            seen.state == state
                && (seen.by_user || now.saturating_duration_since(seen.since) >= SETTLED)
        });
        match current {
            Some(current)
                if !by_user
                    && !held
                    && (current.normal.width, current.normal.height)
                        != (state.normal.width, state.normal.height) =>
            {
                State {
                    normal: current.normal,
                    screen: current.screen,
                    ..state
                }
            }
            _ => state,
        }
    }
}

/// The first screen is primary. The usable rectangles already allow for
/// the menu bar, Dock and the window's title bar.
pub fn initial(saved: Option<State>, screens: &[(u32, Frame)]) -> Option<State> {
    let &(screen, usable) = screens.first()?;
    if let Some(state) = saved
        && screens
            .iter()
            .any(|(id, available)| *id == state.screen && available.contains(state.normal))
    {
        return Some(state);
    }
    let width = PREFERRED.0.min(usable.width).max(MINIMUM.0);
    let height = PREFERRED.1.min(usable.height).max(MINIMUM.1);
    Some(State {
        normal: Frame {
            x: usable.x + ((usable.width - width) * 0.5).max(0.0),
            y: usable.y + ((usable.height - height) * 0.5).max(0.0),
            width,
            height,
        },
        screen,
        zoomed: saved.is_some_and(|state| state.zoomed),
        full_screen: saved.is_some_and(|state| state.full_screen),
    })
}

#[cfg(target_os = "macos")]
pub(crate) use macos::WindowSession;

/// The long edge of the largest screen, in pixels (#526): what saved
/// previews are sized for. `None` off the main thread or with no screen.
#[cfg(target_os = "macos")]
pub(crate) fn largest_screen_long_edge() -> Option<u32> {
    macos::largest_screen_long_edge()
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn largest_screen_long_edge() -> Option<u32> {
    None
}

#[cfg(not(target_os = "macos"))]
pub(crate) struct WindowSession;

#[cfg(not(target_os = "macos"))]
impl WindowSession {
    pub fn load() -> Self {
        Self
    }
    pub fn attributes(&self) -> impl Fn(WindowAttributes) -> WindowAttributes + 'static + use<> {
        |attrs| attrs
    }
    pub fn size(&self) -> Option<slint::LogicalSize> {
        None
    }
    pub fn frame_observer(&self) -> impl Fn(&AppWindow) + 'static + use<> {
        |_| {}
    }
    pub fn start(
        &self,
        _: &crate::AppWindow,
        _: impl Fn() -> u64 + 'static,
    ) -> Result<(), slint::EventLoopError> {
        Ok(())
    }
    pub fn save_at_quit(&self, _: &crate::AppWindow) {}
}

pub(crate) fn follow_events(app: &AppWindow, session: Option<&WindowSession>) {
    let observer = session.map(WindowSession::frame_observer);
    let handle = event_handler(app, move |app| {
        if let Some(observe) = &observer {
            observe(app);
        }
    });
    // Slint has one event filter per window; both features share it.
    app.window()
        .on_winit_window_event(move |_, event| handle(event));
}

#[doc(hidden)]
pub fn event_handler<F: Fn(&AppWindow) + 'static>(
    app: &AppWindow,
    observe_frame: F,
) -> impl Fn(&WindowEvent) -> EventResult + 'static + use<F> {
    let weak = app.as_weak();
    move |event| {
        if let Some(app) = weak.upgrade() {
            match event {
                WindowEvent::Focused(focused) => {
                    if *focused {
                        crate::motion::sync_appearance(&app);
                    }
                    if let Some(held) = held_modifiers() {
                        release_modifiers_not_held(&app, held);
                    }
                }
                WindowEvent::ModifiersChanged(modifiers) => {
                    release_modifiers_not_held(&app, modifiers.state());
                }
                WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                    crate::key_focus::reclaim(&app);
                }
                WindowEvent::Moved(_) | WindowEvent::Resized(_) => observe_frame(&app),
                _ => {}
            }
        }
        EventResult::Propagate
    }
}

/// Sends Slint the release of every modifier key that `held` says is up
/// (#397). Slint 1.17 knew which modifiers were held only from their key
/// presses and releases, and dropped winit's `ModifiersChanged`. A release
/// it never gets, such as Cmd let go while the native photo menu is open
/// or while another window is active, leaves Cmd held for every later
/// click and key: a plain click adds to the selection and the arrows stop
/// moving. Releasing a key that is already up changes nothing.
///
/// Slint 1.19, which we now use, does this itself on `ModifiersChanged`
/// (slint-ui/slint#14668), so that arm is now redundant. Dropping it also
/// means dropping the two `modifier_checks` that drive it: the headless
/// checks don't run Slint's winit code. Keep the `Focused` arm: it also
/// covers releases winit never reports.
fn release_modifiers_not_held(app: &AppWindow, held: ModifiersState) {
    use slint::platform::{Key, WindowEvent};
    // On macOS Slint names Cmd its Control key and Ctrl its Meta key.
    let (control, meta) = if cfg!(target_os = "macos") {
        (held.super_key(), held.control_key())
    } else {
        (held.control_key(), held.super_key())
    };
    let keys: [(bool, &[Key]); 4] = [
        (control, &[Key::Control, Key::ControlR]),
        (meta, &[Key::Meta, Key::MetaR]),
        (held.shift_key(), &[Key::Shift, Key::ShiftR]),
        (held.alt_key(), &[Key::Alt]),
    ];
    for (held, keys) in keys {
        if held {
            continue;
        }
        for key in keys {
            app.window().dispatch_event(WindowEvent::KeyReleased {
                text: (*key).into(),
            });
        }
    }
}

/// The modifier keys held right now, whichever window or menu has the
/// keyboard.
#[cfg(target_os = "macos")]
fn held_modifiers() -> Option<ModifiersState> {
    use objc2_app_kit::{NSEvent, NSEventModifierFlags};
    let flags = NSEvent::modifierFlags_class();
    let mut held = ModifiersState::empty();
    for (flag, modifier) in [
        (NSEventModifierFlags::Command, ModifiersState::SUPER),
        (NSEventModifierFlags::Control, ModifiersState::CONTROL),
        (NSEventModifierFlags::Option, ModifiersState::ALT),
        (NSEventModifierFlags::Shift, ModifiersState::SHIFT),
    ] {
        held.set(modifier, flags.contains(flag));
    }
    Some(held)
}

#[cfg(not(target_os = "macos"))]
fn held_modifiers() -> Option<ModifiersState> {
    None
}

pub fn enabled(control: bool) -> bool {
    !control && !crate::test_support::enabled()
}

pub(crate) fn control_size() -> slint::LogicalSize {
    slint::LogicalSize::new(PREFERRED.0 as f32, PREFERRED.1 as f32)
}

#[cfg(target_os = "macos")]
mod macos;
