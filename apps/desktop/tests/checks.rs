use develop_settings::WhiteBalanceMode;
use edits::EditController;
use library::LibraryController;
use photo_workflow_desktop::*;

mod ui_check;

/// Turns on the app's test mode (no Trash, preferences, browser or Finder)
/// as this binary loads, before any check runs.
#[used]
#[cfg_attr(
    target_vendor = "apple",
    unsafe(link_section = "__DATA,__mod_init_func")
)]
#[cfg_attr(not(target_vendor = "apple"), unsafe(link_section = ".init_array"))]
static TEST_MODE: extern "C" fn() = {
    extern "C" fn enable() {
        photo_workflow_desktop::test_support::enable();
    }
    enable
};
