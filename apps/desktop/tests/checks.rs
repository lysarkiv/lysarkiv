use develop_settings::WhiteBalanceMode;
use edits::EditController;
use library::LibraryController;
use photo_workflow_desktop::*;

mod ui_check;

/// Turns on the app's test mode (no Trash, preferences, browser or Finder)
/// as this binary loads, before any check runs: a constructor in the
/// platform's init section (Mach-O, ELF or the Windows CRT).
#[used]
#[cfg_attr(
    target_vendor = "apple",
    unsafe(link_section = "__DATA,__mod_init_func")
)]
#[cfg_attr(
    any(target_os = "linux", target_os = "android"),
    unsafe(link_section = ".init_array")
)]
#[cfg_attr(windows, unsafe(link_section = ".CRT$XCU"))]
static TEST_MODE: extern "C" fn() = {
    extern "C" fn enable() {
        photo_workflow_desktop::test_support::enable();
    }
    enable
};

#[cfg(not(any(
    target_vendor = "apple",
    target_os = "linux",
    target_os = "android",
    windows
)))]
compile_error!("the checks' test mode constructor needs an init section for this target");

/// Fails a check that would otherwise run against the user's Trash,
/// preferences, browser or Finder.
fn assert_test_mode() {
    assert!(
        photo_workflow_desktop::test_support::enabled(),
        "test mode is off: the init-section constructor in tests/checks.rs did not run"
    );
}

#[test]
fn test_mode_is_on() {
    assert_test_mode();
}
