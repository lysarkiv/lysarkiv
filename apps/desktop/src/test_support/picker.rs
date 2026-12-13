//! A pending native-panel stand-in for headless checks. It is only used
//! when the process is already in test mode; no OS panel is opened.

use std::cell::RefCell;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub prompt: String,
    pub message: String,
    pub directories: bool,
    pub files: bool,
    pub create_directories: bool,
    pub start: Option<PathBuf>,
    pub save_name: Option<String>,
}

type Complete = Box<dyn Fn(Result<Option<PathBuf>, String>)>;

thread_local! {
    static PENDING: RefCell<Option<(Request, Complete)>> = const { RefCell::new(None) };
}

pub(crate) fn show(request: Request, complete: impl Fn(Result<Option<PathBuf>, String>) + 'static) {
    assert!(super::enabled(), "fake panels require test mode");
    PENDING.with(|pending| {
        assert!(pending.borrow().is_none(), "a panel is already showing");
        *pending.borrow_mut() = Some((request, Box::new(complete)));
    });
}

/// The panel's options while its caller is suspended.
pub fn pending() -> Option<Request> {
    PENDING.with(|pending| {
        pending
            .borrow()
            .as_ref()
            .map(|(request, _)| request.clone())
    })
}

/// Delivers Choose, Cancel, or a native-panel failure. App code resumes
/// when the UI executor next runs, not inside this call.
pub fn complete(result: Result<Option<PathBuf>, String>) {
    let (_, complete) =
        PENDING.with(|pending| pending.borrow_mut().take().expect("a pending panel"));
    complete(result);
}

/// Whether panels are sheets on `app`'s window.
pub fn parent_is(app: &crate::AppWindow) -> bool {
    use slint::ComponentHandle;
    crate::library::picker::parent().is_ok_and(|parent| std::ptr::eq(parent.window(), app.window()))
}
