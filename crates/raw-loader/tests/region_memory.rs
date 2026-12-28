//! Allocation bounds of the regional develop and binned-level contract.
//!
//! A counting global allocator records the largest single allocation. This
//! file holds a single test so that no concurrently running test pollutes the
//! measurement.

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

use std::alloc::{GlobalAlloc, Layout, System};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use raw_loader::{MosaicSource, PixelRect, RawDecoder};

struct LargestAllocation;

static LARGEST: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call forwards unchanged to the system allocator; the wrapper
// only records the requested size.
unsafe impl GlobalAlloc for LargestAllocation {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LARGEST.fetch_max(layout.size(), Ordering::Relaxed);
        // SAFETY: the caller upholds `GlobalAlloc::alloc`'s contract.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        LARGEST.fetch_max(layout.size(), Ordering::Relaxed);
        // SAFETY: the caller upholds `GlobalAlloc::alloc_zeroed`'s contract.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        LARGEST.fetch_max(new_size, Ordering::Relaxed);
        // SAFETY: the caller upholds `GlobalAlloc::realloc`'s contract.
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the caller upholds `GlobalAlloc::dealloc`'s contract.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: LargestAllocation = LargestAllocation;

fn largest_since_reset<T>(work: impl FnOnce() -> T) -> (T, usize) {
    LARGEST.store(0, Ordering::Relaxed);
    let value = work();
    (value, LARGEST.load(Ordering::Relaxed))
}

const SLACK: usize = 64 * 1024;
const RGB_F32_BYTES: usize = 12;

#[test]
fn regional_develop_and_binning_never_allocate_a_whole_frame() {
    require_raw_fixtures!([
        "pentax-k10d-iso100.pef",
        "fujifilm-x-pro2-iso500-compressed.raf",
        "fujifilm-gfx-50r-iso100-compressed.raf",
        "nikon-z-50-iso250-14bit-lossless.nef"
    ]);
    for file_name in [
        "pentax-k10d-iso100.pef",
        "fujifilm-x-pro2-iso500-compressed.raf",
        "fujifilm-gfx-50r-iso100-compressed.raf",
        "nikon-z-50-iso250-14bit-lossless.nef",
    ] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/raw")
            .join(file_name);
        let (camera, decode_peak) =
            largest_since_reset(|| RawDecoder.decode(&path).expect("reviewed RAW decodes"));
        let (source, wrap_peak) = largest_since_reset(|| {
            MosaicSource::new(camera).expect("reviewed RAW is a supported mosaic")
        });
        let mosaic = source.mosaic_bytes();
        let dimensions = source.developed_dimensions();
        let whole_frame_rgb =
            dimensions.width() as usize * dimensions.height() as usize * RGB_F32_BYTES;
        let margin = source.demosaic_margin() as usize;

        // A 1:1 zoom tile with a halo, away from the frame edges.
        let (side, x, y) = (544_u32, dimensions.width() / 3, dimensions.height() / 3);
        let (_, region_peak) = largest_since_reset(|| {
            source
                .develop_region(PixelRect::new(x, y, side, side))
                .expect("region develops")
        });
        let expanded = (side as usize + 2 * margin).pow(2);
        let region_bound = expanded * RGB_F32_BYTES + SLACK;

        let mut bin_peaks = Vec::new();
        for &factor in source.layout().bin_factors() {
            let (level, peak) = largest_since_reset(|| source.bin(factor).expect("level bins"));
            let output = level.image().pixel_count() * RGB_F32_BYTES;
            bin_peaks.push((factor, peak, output));
        }

        eprintln!(
            "{file_name}: mosaic {mosaic} B, whole-frame RGB {whole_frame_rgb} B; largest \
             allocation: decode {decode_peak} B, wrap {wrap_peak} B, region {side}x{side} \
             {region_peak} B (bound {region_bound} B), bins {bin_peaks:?}"
        );
        assert!(
            decode_peak <= mosaic,
            "{file_name}: decode allocates {decode_peak} B, more than the {mosaic} B mosaic"
        );
        // From process 12 wrapping a RAF corrects its lateral chromatic
        // aberration in place (#167), a batch of rows at a time.
        let wrap_bound = if source.corrects_chromatic_aberration() {
            mosaic / 16
        } else {
            SLACK
        };
        assert!(
            wrap_peak <= wrap_bound,
            "{file_name}: wrapping the mosaic allocates {wrap_peak} B, bound {wrap_bound} B"
        );
        assert!(
            region_peak <= region_bound,
            "{file_name}: a {side}x{side} region allocates {region_peak} B, bound {region_bound} B"
        );
        for (factor, peak, output) in bin_peaks {
            assert!(
                peak <= output + SLACK,
                "{file_name}: k={factor} allocates {peak} B for a {output} B level"
            );
        }
        assert!(mosaic + region_bound < whole_frame_rgb);
    }
}
