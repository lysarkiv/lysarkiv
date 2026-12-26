#[cfg(target_os = "macos")]
mod platform {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSEvent, NSEventModifierFlags, NSEventType, NSMenu};
    use objc2_foundation::{NSPoint, NSString};

    fn main_menu() -> Result<objc2::rc::Retained<NSMenu>, String> {
        let main = MainThreadMarker::new().ok_or("Native menu needs the main thread")?;
        NSApplication::sharedApplication(main)
            .mainMenu()
            .ok_or_else(|| "No native menu".into())
    }

    pub(super) fn settings_shortcut() -> Result<bool, String> {
        let menu = main_menu()?;
        let comma = NSString::from_str(",");
        let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            NSEventType::KeyDown, NSPoint::new(0.0, 0.0), NSEventModifierFlags::Command,
            0.0, 0, None, &comma, &comma, false, 43,
        ).ok_or("Could not create Cmd-, event")?;
        Ok(menu.performKeyEquivalent(&event))
    }

    pub(super) fn open_about() -> Result<(), String> {
        let app_menu = main_menu()?
            .itemAtIndex(0)
            .and_then(|item| item.submenu())
            .ok_or("No native application menu")?;
        let index = app_menu.indexOfItemWithTitle(&NSString::from_str("About Lysarkiv"));
        if index < 0 {
            return Err("About Lysarkiv is missing from the native application menu".into());
        }
        app_menu.performActionForItemAtIndex(index);
        Ok(())
    }
}

pub(crate) fn settings_shortcut() -> Result<bool, String> {
    #[cfg(target_os = "macos")]
    return platform::settings_shortcut();
    #[cfg(not(target_os = "macos"))]
    Err("Native Settings shortcut check requires macOS".into())
}

pub(crate) fn open_about() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    return platform::open_about();
    #[cfg(not(target_os = "macos"))]
    Err("Native About menu check requires macOS".into())
}
