//! The clipboard (#385), through Slint's platform: the window's backend
//! writes the system clipboard, and the headless checks' platform keeps
//! the text to itself, so a check never touches the user's clipboard.

use i_slint_core::window::WindowInner;
use slint::ComponentHandle;
use slint::platform::{Clipboard, Platform};

use crate::AppWindow;

/// Puts `text` on the clipboard.
pub fn set_text(app: &AppWindow, text: &str) {
    platform(app).set_clipboard_text(text, Clipboard::DefaultClipboard);
}

/// The clipboard's text, if any.
pub fn text(app: &AppWindow) -> Option<String> {
    platform(app).clipboard_text(Clipboard::DefaultClipboard)
}

fn platform(app: &AppWindow) -> &dyn Platform {
    WindowInner::from_pub(app.window()).context().platform()
}
