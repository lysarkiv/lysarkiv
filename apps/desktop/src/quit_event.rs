//! Dock Quit and logout ask Cancel import? first (#371).
//!
//! Dock Quit, Activity Monitor's Quit and logout send the `quit` Apple
//! Event (`'aevt'`/`'quit'`), not `terminate:`. AppKit's default handler
//! for it calls `terminate:`, which cannot wait for an answer: Winit
//! 0.30's application delegate has no `applicationShouldTerminate:`, so the
//! app exits at once and `main`'s shutdown never runs. Apple documents
//! replacing that handler through `NSAppleEventManager` from
//! `applicationWillFinishLaunching:`, and suspending an event to answer it
//! later. Winit's delegate is left alone: the willFinishLaunching
//! notification is observed through `NSNotificationCenter`.
//!
//! Each request waits here until the app answers it exactly once: no when
//! the user keeps importing (a logout is then cancelled), yes just before
//! the app quits through `app.quit`. Requests arriving while one waits join
//! it without a second prompt. Force Quit and forced shutdown never ask.

use std::cell::RefCell;

/// Answers one quit request: `true` lets it quit, `false` refuses it.
pub type Answer = Box<dyn FnOnce(bool)>;

thread_local! {
    static WAITING: RefCell<Vec<Answer>> = const { RefCell::new(Vec::new()) };
}

/// Holds a quit request until [`reply`]. True for the first one waiting:
/// the caller then runs `app.quit`; later ones join it.
pub fn receive(answer: Answer) -> bool {
    WAITING.with(|waiting| {
        let mut waiting = waiting.borrow_mut();
        waiting.push(answer);
        waiting.len() == 1
    })
}

/// Answers every waiting quit request once: `proceed` lets the app quit,
/// otherwise each is refused (the import keeps running).
pub fn reply(proceed: bool) {
    let answers = WAITING.with(|waiting| std::mem::take(&mut *waiting.borrow_mut()));
    for answer in answers {
        answer(proceed);
    }
}

/// How many quit requests wait for an answer.
pub fn waiting() -> usize {
    WAITING.with(|waiting| waiting.borrow().len())
}

/// Replaces AppKit's `quit` Apple Event handler (macOS only).
pub fn install(_app: &crate::AppWindow) {
    #[cfg(all(target_os = "macos", not(test)))]
    platform::install(_app);
}

#[cfg(all(target_os = "macos", not(test)))]
mod platform {
    use std::cell::RefCell;
    use std::time::Duration;

    use crate::{AppWindow, Commands};
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObject};
    use objc2::{AnyThread, define_class, msg_send, sel};
    use objc2_app_kit::{NSApplicationWillFinishLaunchingNotification, NSRunningApplication};
    use objc2_foundation::{
        NSAppleEventDescriptor, NSAppleEventManager, NSAppleEventManagerSuspensionID,
        NSNotification, NSNotificationCenter,
    };
    use slint::ComponentHandle;

    const fn code(tag: &[u8; 4]) -> u32 {
        u32::from_be_bytes(*tag)
    }
    const CORE_EVENT_CLASS: u32 = code(b"aevt");
    const QUIT_APPLICATION: u32 = code(b"quit");
    const QUIT_REASON: u32 = code(b"why?");
    const ERROR_NUMBER: u32 = code(b"errn");
    const TYPE_APPLE_EVENT: u32 = code(b"aevt");
    const USER_CANCELED: i32 = -128;

    thread_local! {
        // The Apple Event manager and notification center do not retain
        // their targets, so this keeps the handler for the process.
        static HANDLER: RefCell<Option<Retained<QuitHandler>>> = const { RefCell::new(None) };
        static APP: RefCell<Option<slint::Weak<AppWindow>>> = const { RefCell::new(None) };
    }

    define_class!(
        // SAFETY: NSObject has no subclassing requirements.
        #[unsafe(super(NSObject))]
        #[name = "LysarkivQuitEventHandler"]
        struct QuitHandler;

        impl QuitHandler {
            #[unsafe(method(willFinishLaunching:))]
            fn will_finish_launching(&self, _notification: &NSNotification) {
                register(self);
            }

            #[unsafe(method(handleQuit:withReplyEvent:))]
            fn handle_quit(&self, event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
                // SAFETY: takes an AEKeyword, returns an optional descriptor.
                let reason: Option<Retained<NSAppleEventDescriptor>> =
                    unsafe { msg_send![event, paramDescriptorForKeyword: QUIT_REASON] };
                let reason = reason.map_or_else(
                    || "none".to_owned(),
                    |reason| String::from_utf8_lossy(&reason.enumCodeValue().to_be_bytes()).into_owned(),
                );
                eprintln!("quit-event: received (reason {reason})");
                let id = NSAppleEventManager::sharedAppleEventManager().suspendCurrentAppleEvent();
                // Raw pointers are not 'static-safe in closures; the ID is
                // only an opaque token handed back to the manager.
                let id = id as usize;
                if !super::receive(Box::new(move |proceed| resume(id as _, proceed))) {
                    return;
                }
                // Leave AppKit's Apple Event dispatch before touching the UI.
                slint::Timer::single_shot(Duration::ZERO, || {
                    match APP.with(|slot| slot.borrow().as_ref().and_then(slint::Weak::upgrade)) {
                        Some(app) => app.global::<Commands>().invoke_run("app.quit".into(), "".into()),
                        None => super::reply(true),
                    }
                });
            }
        }
    );

    fn register(handler: &QuitHandler) {
        let manager = NSAppleEventManager::sharedAppleEventManager();
        let target: &AnyObject = handler;
        // SAFETY: the selector takes (event, reply); HANDLER keeps the
        // target alive. Replaces AppKit's default `quit` handler.
        unsafe {
            let _: () = msg_send![
                &*manager,
                setEventHandler: target,
                andSelector: sel!(handleQuit:withReplyEvent:),
                forEventClass: CORE_EVENT_CLASS,
                andEventID: QUIT_APPLICATION
            ];
        }
    }

    fn resume(id: NSAppleEventManagerSuspensionID, proceed: bool) {
        let manager = NSAppleEventManager::sharedAppleEventManager();
        if !proceed {
            // SAFETY: `id` came from suspendCurrentAppleEvent and is
            // resumed below, once.
            let answer = unsafe { manager.replyAppleEventForSuspensionID(id) };
            // SAFETY: plain descriptor getter and setter. A sender that
            // wants no reply gets a null descriptor, left alone.
            unsafe {
                let kind: u32 = msg_send![&*answer, descriptorType];
                if kind == TYPE_APPLE_EVENT {
                    let error = NSAppleEventDescriptor::descriptorWithInt32(USER_CANCELED);
                    let _: () =
                        msg_send![&*answer, setParamDescriptor: &*error, forKeyword: ERROR_NUMBER];
                }
            }
        }
        // SAFETY: as above; each ID reaches here exactly once.
        unsafe { manager.resumeWithSuspensionID(id) };
        eprintln!(
            "quit-event: answered {}",
            if proceed { "quit" } else { "keep running" }
        );
    }

    pub fn install(app: &AppWindow) {
        APP.with(|slot| *slot.borrow_mut() = Some(app.as_weak()));
        HANDLER.with(|slot| {
            if slot.borrow().is_some() {
                return;
            }
            // SAFETY: NSObject's init on a freshly allocated object.
            let handler: Retained<QuitHandler> = unsafe { msg_send![QuitHandler::alloc(), init] };
            if NSRunningApplication::currentApplication().isFinishedLaunching() {
                register(&handler);
            } else {
                let target: &AnyObject = &handler;
                // SAFETY: the selector takes one notification; HANDLER
                // keeps the observer alive for the process.
                unsafe {
                    NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                        target,
                        sel!(willFinishLaunching:),
                        Some(NSApplicationWillFinishLaunchingNotification),
                        None,
                    );
                }
            }
            *slot.borrow_mut() = Some(handler);
        });
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    #[test]
    fn each_waiting_request_is_answered_once() {
        let answers = Rc::new(RefCell::new(Vec::new()));
        let request = |n: u8| {
            let answers = Rc::clone(&answers);
            super::receive(Box::new(move |proceed| {
                answers.borrow_mut().push((n, proceed))
            }))
        };
        assert!(request(1), "the first asks");
        assert!(!request(2), "a second joins it");
        super::reply(false);
        super::reply(true);
        assert_eq!(*answers.borrow(), [(1, false), (2, false)]);
        assert!(request(3), "asks again once answered");
        super::reply(true);
        assert_eq!(answers.borrow().last(), Some(&(3, true)));
        assert_eq!(super::waiting(), 0);
    }
}
