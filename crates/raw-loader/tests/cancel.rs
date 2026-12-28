//! Cancellation points (#234): a decode or a source build that is
//! cancelled stops at its next check instead of running to the end.

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use raw_loader::{
    ChromaticCorrection, DevelopError, DevelopOptions, MosaicSource, RawDecodeError, RawDecoder,
};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/raw")
        .join(name)
}

const XPRO2: &str = "fujifilm-x-pro2-iso500-compressed.raf";

#[test]
fn a_cancelled_decode_reads_nothing() {
    let cancel = AtomicBool::new(true);
    let missing = fixture("not-there.raf");
    // Cancelled before the file is opened: no I/O error for a missing file.
    assert!(matches!(
        RawDecoder.decode_with(&missing, Some(&cancel)),
        Err(RawDecodeError::Cancelled)
    ));
    require_raw_fixtures!([XPRO2]);
    cancel.store(false, Ordering::Relaxed);
    assert!(
        RawDecoder
            .decode_with(fixture(XPRO2), Some(&cancel))
            .is_ok()
    );
}

/// The lateral chromatic aberration correction is the source build's long
/// loop; cancelled midway it stops within a batch of rows.
#[test]
fn a_source_build_stops_soon_after_it_is_cancelled() {
    require_raw_fixtures!([XPRO2]);
    let camera = RawDecoder.decode(fixture(XPRO2)).expect("decode");
    let options = DevelopOptions {
        chromatic: ChromaticCorrection::Embedded,
        ..DevelopOptions::LATEST
    };
    let cancel = AtomicBool::new(true);
    assert!(matches!(
        MosaicSource::with_options_cancellable(camera.clone(), options, Some(&cancel)),
        Err(DevelopError::Cancelled)
    ));

    // Uncancelled, as a reference.
    let started = Instant::now();
    let source =
        MosaicSource::with_options_cancellable(camera.clone(), options, None).expect("source");
    let whole = started.elapsed();
    drop(source);

    let cancel = AtomicBool::new(false);
    let cancelled_at = std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            let outcome = MosaicSource::with_options_cancellable(camera, options, Some(&cancel));
            (outcome.err(), Instant::now())
        });
        std::thread::sleep(whole / 4);
        cancel.store(true, Ordering::Relaxed);
        let at = Instant::now();
        let (error, returned) = worker.join().expect("worker");
        // It may have finished before the flag was set on a fast machine.
        if let Some(error) = error {
            assert!(matches!(error, DevelopError::Cancelled), "{error}");
        }
        returned.saturating_duration_since(at)
    });
    // A batch is a small part of the frame; generous for loaded machines.
    assert!(
        cancelled_at < Duration::from_secs(2).max(whole / 2),
        "returned {cancelled_at:?} after the cancel (whole build {whole:?})"
    );
}
