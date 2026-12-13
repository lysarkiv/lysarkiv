//! Slint 1.17 has no application-menu roles. Move its Settings item into
//! the generated macOS app menu, retaining Slint's target and shortcut.
//! Menu rebuild notifications schedule one repair after Slint finishes.

#[cfg(all(target_os = "macos", not(test)))]
mod platform {
    use std::cell::{Cell, RefCell};
    use std::time::Duration;

    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObject};
    use objc2::{AnyThread, MainThreadMarker, define_class, msg_send, sel};
    use objc2_app_kit::{
        NSApplication, NSEvent, NSEventModifierFlags, NSEventType, NSMenuDidAddItemNotification,
        NSWindowDidBecomeKeyNotification,
    };
    use objc2_foundation::{NSNotification, NSNotificationCenter, NSPoint, NSString};

    thread_local! {
        static OBSERVER: RefCell<Option<Observer>> = const { RefCell::new(None) };
        static QUEUED: Cell<bool> = const { Cell::new(false) };
        static WARNED: Cell<bool> = const { Cell::new(false) };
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
        let Some(app_menu) = menu.itemAtIndex(0).and_then(|item| item.submenu()) else {
            warn();
            return;
        };
        if !(0..app_menu.numberOfItems()).any(|index| {
            app_menu
                .itemAtIndex(index)
                .is_some_and(|item| item.action() == Some(sel!(terminate:)))
        }) {
            warn();
            return;
        }
        // Already repaired, or a secondary window without its own menu.
        let already_present = (0..app_menu.numberOfItems()).any(|index| {
            app_menu
                .itemAtIndex(index)
                .is_some_and(|item| item.title().to_string() == "Settings…")
        });
        for index in 1..menu.numberOfItems() {
            let Some(item) = menu.itemAtIndex(index) else {
                continue;
            };
            if item.title().to_string() != "Photo Workflow Lab" {
                continue;
            }
            let Some(source) = item.submenu() else {
                continue;
            };
            if source.numberOfItems() == 0 {
                continue;
            }
            let Some(settings) = source.itemAtIndex(0) else {
                continue;
            };
            if settings.title().to_string() != "Settings…" {
                continue;
            }
            source.removeItem(&settings);
            // A rebuild usually replaces the app menu, but do not duplicate
            // the item if a backend updates the existing menu instead.
            for old_index in (0..app_menu.numberOfItems()).rev() {
                if let Some(old) = app_menu.itemAtIndex(old_index)
                    && old.title().to_string() == "Settings…"
                {
                    app_menu.removeItem(&old);
                }
            }
            app_menu.insertItem_atIndex(&settings, 1.min(app_menu.numberOfItems()));
            menu.removeItem(&item);
            return;
        }
        if !already_present {
            warn();
        }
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

    pub fn install() {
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
    platform::install();
}

pub fn shortcut() -> Result<bool, String> {
    #[cfg(all(target_os = "macos", not(test)))]
    return platform::shortcut();
    #[cfg(not(all(target_os = "macos", not(test))))]
    Err("Native Settings shortcut check requires macOS".into())
}
