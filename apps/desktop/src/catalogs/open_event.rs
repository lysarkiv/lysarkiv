//! Finder sends an Open Documents Apple Event, not a command-line argument.

use std::error::Error;
use std::path::PathBuf;
use std::rc::Rc;

pub fn startup(_wait_for_document: bool) -> Result<Option<PathBuf>, Box<dyn Error>> {
    #[cfg(target_os = "macos")]
    if crate::launch::running_from_app_bundle() {
        return macos::startup(_wait_for_document);
    }
    Ok(None)
}

pub fn connect(_app: &crate::AppWindow, _commands: &Rc<crate::commands::Registry>) {
    #[cfg(target_os = "macos")]
    macos::connect(_app, _commands);
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use std::cell::RefCell;
    use std::time::Duration;

    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObject};
    use objc2::{AnyThread, define_class, msg_send, sel};
    use objc2_app_kit::{NSApplicationWillFinishLaunchingNotification, NSRunningApplication};
    use objc2_foundation::{
        NSAppleEventDescriptor, NSAppleEventManager, NSNotification, NSNotificationCenter,
    };
    use slint::ComponentHandle;

    type Document = Result<PathBuf, String>;
    type Open = Box<dyn Fn(Document)>;

    thread_local! {
        static HANDLER: RefCell<Option<Retained<OpenHandler>>> = const { RefCell::new(None) };
        static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
        static PENDING: RefCell<Option<Document>> = const { RefCell::new(None) };
    }

    define_class!(
        // SAFETY: NSObject has no subclassing requirements.
        #[unsafe(super(NSObject))]
        #[name = "LysarkivOpenEventHandler"]
        struct OpenHandler;

        impl OpenHandler {
            #[unsafe(method(willFinishLaunching:))]
            fn will_finish_launching(&self, _notification: &NSNotification) {
                register(self);
            }

            #[unsafe(method(openDocuments:withReplyEvent:))]
            fn open_documents(&self, event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
                // SAFETY: takes an AEKeyword, returns an optional descriptor.
                let list: Option<Retained<NSAppleEventDescriptor>> =
                    unsafe { msg_send![event, paramDescriptorForKeyword: u32::from_be_bytes(*b"----")] };
                let document = list
                    .filter(|list| list.numberOfItems() == 1)
                    .and_then(|list| list.descriptorAtIndex(1))
                    .and_then(|file| file.fileURLValue())
                    .and_then(|url| url.path())
                    .map(|path| PathBuf::from(path.to_string()))
                    .ok_or_else(|| "Finder could not open the archive. Open one .lysarkiv bundle at a time.".to_owned());
                OPEN.with(|open| match &*open.borrow() {
                    Some(open) => open(document),
                    None => PENDING.with(|pending| *pending.borrow_mut() = Some(document)),
                });
            }
        }
    );

    fn register(handler: &OpenHandler) {
        let manager = NSAppleEventManager::sharedAppleEventManager();
        let target: &AnyObject = handler;
        // SAFETY: the selector takes (event, reply); HANDLER keeps the target alive.
        unsafe {
            let _: () = msg_send![
                &*manager,
                setEventHandler: target,
                andSelector: sel!(openDocuments:withReplyEvent:),
                forEventClass: u32::from_be_bytes(*b"aevt"),
                andEventID: u32::from_be_bytes(*b"odoc")
            ];
        }
    }

    pub(super) fn startup(wait_for_document: bool) -> Result<Option<PathBuf>, Box<dyn Error>> {
        HANDLER.with(|slot| {
            // SAFETY: NSObject's init on a freshly allocated object.
            let handler: Retained<OpenHandler> = unsafe { msg_send![OpenHandler::alloc(), init] };
            if NSRunningApplication::currentApplication().isFinishedLaunching() {
                register(&handler);
            } else {
                let target: &AnyObject = &handler;
                // SAFETY: the selector takes one notification; HANDLER keeps the observer alive.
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
        if !wait_for_document {
            return Ok(None);
        }
        // AppKit delivers the launch's Open Documents event as it starts.
        // Give it a turn before opening the last or default archive.
        slint::Timer::single_shot(Duration::ZERO, || {
            if let Err(error) = slint::quit_event_loop() {
                eprintln!("archive open event: {error}");
            }
        });
        slint::run_event_loop()?;
        Ok(PENDING
            .with(|pending| pending.borrow_mut().take())
            .transpose()?)
    }

    pub(super) fn connect(app: &crate::AppWindow, commands: &Rc<crate::commands::Registry>) {
        if !HANDLER.with(|slot| slot.borrow().is_some()) {
            return;
        }
        let app = app.as_weak();
        let commands = Rc::downgrade(commands);
        let open = move |document: Document| {
            let (app, commands) = (app.clone(), commands.clone());
            // Leave AppKit's event dispatch before touching the UI.
            slint::Timer::single_shot(Duration::ZERO, move || {
                if let (Some(app), Some(commands)) = (app.upgrade(), commands.upgrade()) {
                    let result = document.and_then(|path| {
                        commands
                            .execute("catalog.open", &serde_json::json!({"path": path}))
                            .map_err(|error| error.to_string())
                    });
                    if let Err(error) = result {
                        crate::help::show_problem(&app, &error);
                    }
                }
            });
        };
        if let Some(document) = PENDING.with(|pending| pending.borrow_mut().take()) {
            open(document);
        }
        OPEN.with(|slot| *slot.borrow_mut() = Some(Box::new(open)));
    }
}
