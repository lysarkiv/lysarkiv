use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{
    NSEvent, NSScreen, NSWindow, NSWindowDidEnterFullScreenNotification,
    NSWindowDidExitFullScreenNotification, NSWindowStyleMask,
    NSWindowWillEnterFullScreenNotification, NSWindowWillExitFullScreenNotification,
};
use objc2_foundation::{
    NSNotification, NSNotificationCenter, NSNotificationName, NSNumber, NSObjectProtocol, NSRect,
    ns_string,
};
use slint::ComponentHandle;
use slint::winit_030::WinitWindowAccessor;
use slint::winit_030::winit::dpi::LogicalPosition;

use super::{Flush, Frame, Settle, State, WindowAttributes, initial};
use crate::AppWindow;

const STYLE: NSWindowStyleMask = NSWindowStyleMask::Titled
    .union(NSWindowStyleMask::Resizable)
    .union(NSWindowStyleMask::Closable)
    .union(NSWindowStyleMask::Miniaturizable);

pub(super) fn largest_screen_long_edge() -> Option<u32> {
    let mtm = MainThreadMarker::new()?;
    NSScreen::screens(mtm)
        .iter()
        .map(|screen| {
            let size = screen.frame().size;
            let scale = screen.backingScaleFactor();
            (size.width.max(size.height) * scale).round() as u32
        })
        .max()
        .filter(|&edge| edge > 0)
}

fn screen_id(screen: &NSScreen) -> Option<u32> {
    let number = screen
        .deviceDescription()
        .objectForKey(ns_string!("NSScreenNumber"))?;
    number.downcast_ref::<NSNumber>().map(NSNumber::as_u32)
}

impl From<NSRect> for Frame {
    fn from(rect: NSRect) -> Self {
        Self {
            x: rect.origin.x,
            y: rect.origin.y,
            width: rect.size.width,
            height: rect.size.height,
        }
    }
}

struct Observer(Retained<ProtocolObject<dyn NSObjectProtocol>>);

impl Drop for Observer {
    fn drop(&mut self) {
        // SAFETY: unregister before dropping the token and its block.
        unsafe { NSNotificationCenter::defaultCenter().removeObserver((*self.0).as_ref()) };
    }
}

struct Tracker {
    path: Option<PathBuf>,
    current: Cell<Option<State>>,
    written: Cell<Option<State>>,
    flushed: Cell<bool>,
    transition_started: Cell<Option<Instant>>,
    settle: Cell<Settle>,
    observers: RefCell<Vec<Observer>>,
}

impl Tracker {
    /// Records the window's state; see [`Settle`]. `last` when quitting
    /// or entering full screen.
    fn capture(&self, window: &NSWindow, last: bool) {
        if self
            .transition_started
            .get()
            .is_some_and(|started| started.elapsed() < Duration::from_secs(5))
        {
            return;
        }
        self.transition_started.set(None);
        let full_screen = window.styleMask().contains(NSWindowStyleMask::FullScreen);
        let previous = self.current.get();
        let zoomed = if full_screen {
            previous.is_some_and(|previous| previous.zoomed)
        } else {
            window.isZoomed()
        };
        let regular = !zoomed && !full_screen;
        let (normal, screen) = if regular {
            let Some(screen) = window.screen().as_deref().and_then(screen_id) else {
                return;
            };
            (
                window.contentRectForFrameRect(window.frame()).into(),
                screen,
            )
        } else {
            let Some(previous) = previous else {
                return;
            };
            (previous.normal, previous.screen)
        };
        let state = State {
            normal,
            screen,
            zoomed,
            full_screen,
        };
        // A held button covers a move, which isn't a live resize.
        let by_user = window.inLiveResize() || NSEvent::pressedMouseButtons() & 1 != 0;
        let mut settle = self.settle.get();
        if last {
            self.current.set(Some(settle.last(
                state,
                by_user,
                self.current.get(),
                Instant::now(),
            )));
        } else if let Some(state) = settle.offer(state, Instant::now(), by_user) {
            self.current.set(Some(state));
        }
        self.settle.set(settle);
    }

    fn save(&self, flush: Flush) {
        let (Some(state), Some(path)) = (self.current.get(), self.path.as_deref()) else {
            return;
        };
        if self.written.get() == Some(state) && (self.flushed.get() || flush == Flush::Cache) {
            return;
        }
        match state.write(path, flush) {
            Ok(()) => {
                self.written.set(Some(state));
                self.flushed.set(flush == Flush::Durable);
            }
            Err(error) => eprintln!("window: could not save {}: {error}", path.display()),
        }
    }

    fn observe(self: &Rc<Self>, window: &Retained<NSWindow>) {
        for (name, will, fullscreen) in [
            (
                unsafe { NSWindowWillEnterFullScreenNotification },
                true,
                true,
            ),
            (
                unsafe { NSWindowDidEnterFullScreenNotification },
                false,
                true,
            ),
            (
                unsafe { NSWindowWillExitFullScreenNotification },
                true,
                false,
            ),
            (
                unsafe { NSWindowDidExitFullScreenNotification },
                false,
                false,
            ),
        ] {
            let name: &NSNotificationName = name;
            let tracker = Rc::downgrade(self);
            let observed = window.clone();
            let block = RcBlock::new(move |_: std::ptr::NonNull<NSNotification>| {
                if let Some(tracker) = tracker.upgrade() {
                    if will && fullscreen {
                        tracker.capture(&observed, true);
                    }
                    tracker.transition_started.set(will.then(Instant::now));
                    // Quitting in full screen starts an exit that never
                    // finishes, so only a finished transition changes it.
                    if !will && let Some(mut state) = tracker.current.get() {
                        state.full_screen = fullscreen;
                        tracker.current.set(Some(state));
                    }
                }
            });
            // SAFETY: filter to a main-thread NSWindow's notifications,
            // delivered synchronously on its thread (no queue).
            let token = unsafe {
                NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                    Some(name),
                    Some(window),
                    None,
                    &block,
                )
            };
            self.observers.borrow_mut().push(Observer(token));
        }
    }
}

/// How long a full screen restore waits for the window's first frame.
const FIRST_FRAME_WAIT: Duration = Duration::from_secs(2);

fn enter_full_screen_when_drawn(
    window: Retained<NSWindow>,
    rendered: impl Fn() -> u64 + 'static,
    deadline: Instant,
) {
    if rendered() > 0 || Instant::now() >= deadline {
        window.toggleFullScreen(None);
        return;
    }
    slint::Timer::single_shot(Duration::from_millis(16), move || {
        enter_full_screen_when_drawn(window, rendered, deadline);
    });
}

pub(crate) struct WindowSession {
    tracker: Rc<Tracker>,
    launch: Option<State>,
    primary_top: f64,
    timer: slint::Timer,
}

impl WindowSession {
    pub fn load() -> Self {
        let path = crate::preferences::path().map(|mut path| {
            path.as_mut_os_string().push(".window");
            path
        });
        let saved = path.as_deref().and_then(|path| {
            State::read(path)
                .inspect_err(|error| eprintln!("window: ignoring {}: {error}", path.display()))
                .ok()
                .flatten()
        });
        let mtm = MainThreadMarker::new().expect("window startup runs on the main thread");
        let screens = NSScreen::screens(mtm);
        let primary_top = screens.firstObject().map_or(0.0, |screen| {
            let frame = screen.frame();
            frame.origin.y + frame.size.height
        });
        let screens: Vec<_> = screens
            .iter()
            .filter_map(|screen| {
                let usable =
                    NSWindow::contentRectForFrameRect_styleMask(screen.visibleFrame(), STYLE, mtm);
                Some((screen_id(&screen)?, usable.into()))
            })
            .collect();
        let launch = initial(saved, &screens);
        Self {
            tracker: Rc::new(Tracker {
                path,
                current: Cell::new(launch),
                written: Cell::new(saved),
                flushed: Cell::new(true),
                transition_started: Cell::new(None),
                settle: Cell::new(Settle::default()),
                observers: RefCell::new(Vec::new()),
            }),
            launch,
            primary_top,
            timer: slint::Timer::default(),
        }
    }

    pub fn attributes(&self) -> impl Fn(WindowAttributes) -> WindowAttributes + 'static + use<> {
        let main_window = Cell::new(self.launch);
        let primary_top = self.primary_top;
        move |attrs| {
            // AppWindow is the first adapter. Don't apply its geometry to dialogs.
            let Some(state) = main_window.take() else {
                return attrs;
            };
            let frame = state.normal;
            attrs
                .with_position(LogicalPosition::new(
                    frame.x,
                    primary_top - frame.y - frame.height,
                ))
                .with_maximized(state.zoomed)
        }
    }

    pub fn size(&self) -> Option<slint::LogicalSize> {
        self.launch.map(|state| {
            slint::LogicalSize::new(state.normal.width as f32, state.normal.height as f32)
        })
    }

    pub fn frame_observer(&self) -> impl Fn(&AppWindow) + 'static + use<> {
        let tracker = Rc::downgrade(&self.tracker);
        move |app| {
            if let Some(tracker) = tracker.upgrade()
                && let Some(window) = crate::library::picker::ns_window(app)
            {
                tracker.capture(&window, false);
            }
        }
    }

    /// `rendered` counts the window's frames: a full screen restore waits
    /// for the first, so macOS doesn't animate an empty window into it.
    pub fn start(
        &self,
        app: &AppWindow,
        rendered: impl Fn() -> u64 + 'static,
    ) -> Result<(), slint::EventLoopError> {
        let weak = app.as_weak();
        let tracker = Rc::clone(&self.tracker);
        let fullscreen = self.launch.is_some_and(|state| state.full_screen);
        slint::spawn_local(async move {
            let Some(app) = weak.upgrade() else { return };
            if let Err(error) = app.window().winit_window().await {
                eprintln!("window: could not track native window: {error}");
                return;
            }
            let Some(window) = crate::library::picker::ns_window(&app) else {
                return;
            };
            tracker.capture(&window, false);
            tracker.observe(&window);
            if fullscreen {
                enter_full_screen_when_drawn(window, rendered, Instant::now() + FIRST_FRAME_WAIT);
            }
        })?;

        let weak = app.as_weak();
        let tracker = Rc::clone(&self.tracker);
        self.timer.start(
            slint::TimerMode::Repeated,
            Duration::from_secs(1),
            move || {
                if let Some(window) = weak
                    .upgrade()
                    .and_then(|app| crate::library::picker::ns_window(&app))
                {
                    tracker.capture(&window, false);
                    tracker.save(Flush::Cache);
                }
            },
        );
        Ok(())
    }

    pub fn save_at_quit(&self, app: &AppWindow) {
        self.timer.stop();
        if let Some(window) = crate::library::picker::ns_window(app) {
            self.tracker.capture(&window, true);
        }
        self.tracker.save(Flush::Durable);
    }
}
