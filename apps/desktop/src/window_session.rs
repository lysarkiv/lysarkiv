//! The main window belongs to the app, not to a catalog (#369).

use std::io;
use std::path::Path;

use develop_settings::files::{Flush, write_atomically};
use serde::{Deserialize, Serialize};
use slint::winit_030::winit::window::WindowAttributes;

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
    pub fn start(&self, _: &crate::AppWindow) -> Result<(), slint::EventLoopError> {
        Ok(())
    }
    pub fn save_at_quit(&self, _: &crate::AppWindow) {}
}

pub fn enabled(control: bool) -> bool {
    !control && !crate::test_support::enabled()
}

pub(crate) fn control_size() -> slint::LogicalSize {
    slint::LogicalSize::new(PREFERRED.0 as f32, PREFERRED.1 as f32)
}

#[cfg(target_os = "macos")]
mod macos;
