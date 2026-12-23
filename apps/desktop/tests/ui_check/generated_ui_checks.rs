//! The generated UI's size (#338). Slint turns the `.slint` sources into one
//! Rust module, and the compiler's memory for it grows with its size: about
//! 0.13–0.15 GB per MB. Two things make it grow fast:
//!
//! - a component copied into every place that uses it, as Slint does when
//!   its root element sets `opacity`, `visible`, a drop shadow or an
//!   animated public property (#396: Button);
//! - `if` and `for` bodies, about 15 KB each however small. Outside layouts
//!   a purely drawn element can use `visible` instead (see FocusRing's
//!   `shown`), but only where its component isn't used in many places:
//!   then every use pays for the hidden element.
//!
//! If a change trips a limit, check which of these it added (the sizes are
//! in `GENERATED_UI`, from build.rs). Raise the limit only for real new UI,
//! and say so in the pull request.

const MAX_BYTES: usize = 37_100_000;
const MAX_BODIES: usize = 590;

#[test]
fn the_generated_ui_stays_within_its_size_limits() {
    let ui = photo_workflow_desktop_ui::GENERATED_UI;
    assert!(
        ui.bytes <= MAX_BYTES,
        "the generated UI module is {} bytes, over its limit of {MAX_BYTES}",
        ui.bytes
    );
    assert!(
        ui.bodies <= MAX_BODIES,
        "the generated UI has {} `if`/`for` bodies, over its limit of {MAX_BODIES}",
        ui.bodies
    );
}
