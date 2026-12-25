//! Slint 1.17 had no application-menu roles (1.19 adds `MenuItem`'s `role`;
//! not used here yet). Add our own Settings item to
//! its generated macOS app menu and hide Slint's fallback submenu. Never
//! remove or relocate muda-owned items: its rebuild still owns them. Its
//! Quit item is only pointed at `app.quit` (#364), which asks Cancel
//! import? while a Lightroom import runs; `terminate:` cannot be refused.

#[cfg(all(target_os = "macos", not(test)))]
mod platform {
    use std::cell::{Cell, RefCell};
    use std::time::Duration;

    use crate::{AppWindow, Commands};
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObject};
    use objc2::{AnyThread, MainThreadMarker, define_class, msg_send, sel};
    use objc2_app_kit::{
        NSApplication, NSEvent, NSEventModifierFlags, NSEventType, NSMenuDidAddItemNotification,
        NSMenuItem, NSWindowDidBecomeKeyNotification,
    };
    use objc2_foundation::{NSNotification, NSNotificationCenter, NSPoint, NSString};
    use slint::ComponentHandle;

    thread_local! {
        static OBSERVER: RefCell<Option<Observer>> = const { RefCell::new(None) };
        static QUEUED: Cell<bool> = const { Cell::new(false) };
        static WARNED: Cell<bool> = const { Cell::new(false) };
        static APP: RefCell<Option<slint::Weak<AppWindow>>> = const { RefCell::new(None) };
    }

    fn schedule() {
        if MainThreadMarker::new().is_none() || QUEUED.replace(true) {
            return;
        }
        slint::Timer::single_shot(Duration::ZERO, || {
            repair();
            QUEUED.set(false);
        });
    }

    fn repair() {
        let Some(main) = MainThreadMarker::new() else {
            return;
        };
        let Some(menu) = NSApplication::sharedApplication(main).mainMenu() else {
            warn();
            return;
        };
        if menu.numberOfItems() == 0 {
            warn();
            return;
        }
        let fallback = (1..menu.numberOfItems()).find_map(|index| {
            let item = menu.itemAtIndex(index)?;
            (item.title().to_string() == "Photo Workflow Lab").then_some(item)
        });
        let Some(fallback) = fallback else {
            warn();
            return;
        };
        // Any failure below leaves the normal Slint item accessible.
        fallback.setHidden(false);
        let source_has_settings = fallback.submenu().is_some_and(|source| {
            (0..source.numberOfItems()).any(|index| {
                source
                    .itemAtIndex(index)
                    .is_some_and(|item| item.title().to_string() == "Settings…")
            })
        });
        let Some(app_menu) = menu.itemAtIndex(0).and_then(|item| item.submenu()) else {
            warn();
            return;
        };
        let quits = |item: &NSMenuItem| {
            item.action() == Some(sel!(terminate:)) || item.action() == Some(sel!(quitApp:))
        };
        if !source_has_settings
            || !(0..app_menu.numberOfItems())
                .any(|index| app_menu.itemAtIndex(index).is_some_and(|item| quits(&item)))
        {
            warn();
            return;
        }
        OBSERVER.with(|slot| {
            let slot = slot.borrow();
            let Some(observer) = slot.as_ref() else {
                return;
            };
            for index in 0..app_menu.numberOfItems() {
                let Some(item) = app_menu.itemAtIndex(index) else {
                    continue;
                };
                if item.action() == Some(sel!(terminate:)) {
                    let target: &AnyObject = &observer.0;
                    // SAFETY: Observer outlives the menu and its action
                    // accepts the sender argument.
                    unsafe {
                        item.setTarget(Some(target));
                        item.setAction(Some(sel!(quitApp:)));
                    }
                }
            }
        });
        let already_present = (0..app_menu.numberOfItems()).any(|index| {
            app_menu
                .itemAtIndex(index)
                .is_some_and(|item| item.title().to_string() == "Settings…")
        });
        if !already_present {
            let installed = OBSERVER.with(|slot| {
                let slot = slot.borrow();
                let Some(observer) = slot.as_ref() else {
                    return false;
                };
                let settings = NSMenuItem::new(main);
                settings.setTitle(&NSString::from_str("Settings…"));
                settings.setKeyEquivalent(&NSString::from_str(","));
                settings.setKeyEquivalentModifierMask(NSEventModifierFlags::Command);
                let target: &AnyObject = &observer.0;
                // SAFETY: Observer outlives the menu and its action accepts
                // the sender argument. Only this item is ours.
                unsafe {
                    settings.setTarget(Some(target));
                    settings.setAction(Some(sel!(openSettings:)));
                }
                app_menu.insertItem_atIndex(&settings, 1.min(app_menu.numberOfItems()));
                true
            });
            if !installed {
                warn();
                return;
            }
        }
        fallback.setHidden(true);
    }

    fn warn() {
        if !WARNED.replace(true) {
            eprintln!(
                "settings: could not find the generated app menu or Settings item; leaving Slint's Settings menu and Cmd-, shortcut unchanged"
            );
        }
    }

    pub fn shortcut() -> Result<bool, String> {
        let main = MainThreadMarker::new().ok_or("Settings shortcut needs the main thread")?;
        let menu = NSApplication::sharedApplication(main)
            .mainMenu()
            .ok_or("No native menu")?;
        let comma = NSString::from_str(",");
        let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            NSEventType::KeyDown, NSPoint::new(0.0, 0.0), NSEventModifierFlags::Command,
            0.0, 0, None, &comma, &comma, false, 43,
        ).ok_or("Could not create Cmd-, event")?;
        Ok(menu.performKeyEquivalent(&event))
    }

    define_class!(
        // SAFETY: NSObject has no subclassing requirements.
        #[unsafe(super(NSObject))]
        #[name = "PWLSettingsMenuObserver"]
        struct MenuObserver;

        impl MenuObserver {
            #[unsafe(method(menuChanged:))]
            fn menu_changed(&self, _notification: &NSNotification) {
                schedule();
            }

            #[unsafe(method(quitApp:))]
            fn quit_app(&self, _sender: &AnyObject) {
                let app = APP.with(|slot| slot.borrow().as_ref().and_then(slint::Weak::upgrade));
                match app {
                    Some(app) => app.global::<Commands>().invoke_run("app.quit".into(), "".into()),
                    None => {
                        if let Some(main) = MainThreadMarker::new() {
                            NSApplication::sharedApplication(main).terminate(None);
                        }
                    }
                }
            }

            #[unsafe(method(openSettings:))]
            fn open_settings(&self, _sender: &AnyObject) {
                let app = APP.with(|slot| slot.borrow().as_ref().and_then(slint::Weak::upgrade));
                if let Some(app) = app {
                    app.global::<Commands>().invoke_run("app.settings".into(), "".into());
                }
            }
        }
    );

    struct Observer(Retained<MenuObserver>);

    impl Drop for Observer {
        fn drop(&mut self) {
            let target: &AnyObject = &self.0;
            // SAFETY: removes the registration before freeing its target.
            unsafe { NSNotificationCenter::defaultCenter().removeObserver(target) };
        }
    }

    pub fn install(app: &AppWindow) {
        APP.with(|slot| *slot.borrow_mut() = Some(app.as_weak()));
        OBSERVER.with(|slot| {
            if slot.borrow().is_some() {
                return;
            }
            // SAFETY: NSObject's init on a freshly allocated object.
            let observer: Retained<MenuObserver> =
                unsafe { msg_send![MenuObserver::alloc(), init] };
            let target: &AnyObject = &observer;
            // SAFETY: the selector accepts one notification; Observer owns
            // the target and unregisters it before release.
            unsafe {
                for name in [
                    NSMenuDidAddItemNotification,
                    NSWindowDidBecomeKeyNotification,
                ] {
                    NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                        target,
                        sel!(menuChanged:),
                        Some(name),
                        None,
                    );
                }
            }
            *slot.borrow_mut() = Some(Observer(observer));
        });
        schedule();
    }
}

pub fn install(_app: &crate::AppWindow) {
    #[cfg(all(target_os = "macos", not(test)))]
    platform::install(_app);
}

pub fn shortcut() -> Result<bool, String> {
    #[cfg(all(target_os = "macos", not(test)))]
    return platform::shortcut();
    #[cfg(not(all(target_os = "macos", not(test))))]
    Err("Native Settings shortcut check requires macOS".into())
}
