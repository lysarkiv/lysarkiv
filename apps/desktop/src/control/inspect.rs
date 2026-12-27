//! `ui.inspect` (#30): what the app shows and how the renderer is doing, as
//! JSON. Durations are in milliseconds.

pub(super) mod develop;
pub(super) mod diagnostics;
pub(super) mod library;
pub(super) mod lightroom_state;
pub(super) mod output;
pub(super) mod tools;
pub(super) mod view_state;

use std::time::Duration;

use catalog_sqlite::{ColorLabel, Culling, Flag, PhotoFilter};
use develop_pyramid::{Framing, LruStats, Quality, ViewState};
use serde_json::{Value, json};
use slint::Model;

use crate::LightroomState;
use crate::develop::{FrameClock, RenderReport};
use crate::library::culling::label_name;
use crate::library::filter::{AvailabilityChoice, FLAG_NAMES};

pub fn ms(duration: Duration) -> Value {
    json!((duration.as_secs_f64() * 1000.0 * 100.0).round() / 100.0)
}

fn optional_ms(duration: Option<Duration>) -> Value {
    duration.map_or(Value::Null, ms)
}

pub fn frames(clock: &FrameClock) -> Value {
    let mean = (clock.count > 0).then(|| clock.total / clock.count as u32);
    json!({
        "count": clock.count,
        "last_ms": ms(clock.last),
        "max_ms": ms(clock.max),
        "mean_ms": optional_ms(mean),
    })
}

/// A culling decision in the `cull.*` commands' words.
pub fn culling(culling: &Culling) -> Value {
    let flag = match culling.flag {
        Flag::Picked => "pick",
        Flag::Rejected => "reject",
        Flag::Unflagged => "none",
    };
    let label = (culling.color_label != ColorLabel::None)
        .then(|| label_name(culling.color_label).to_lowercase());
    json!({ "flag": flag, "rating": culling.rating, "label": label })
}

/// The Library filter in `library.filter`'s words.
pub fn filter(filter: &PhotoFilter, availability: Option<AvailabilityChoice>) -> Value {
    let flags: Vec<&str> = FLAG_NAMES
        .iter()
        .filter(|(_, flag)| filter.flags.contains(flag))
        .map(|(name, _)| *name)
        .collect();
    let labels: Vec<String> = filter
        .color_labels
        .iter()
        .map(|label| label_name(*label).to_lowercase())
        .collect();
    json!({
        "active": !filter.is_empty() || availability.is_some(),
        "flags": flags,
        "availability": availability.map(AvailabilityChoice::name),
        "rating": filter.min_rating,
        "labels": labels,
        "unreviewed": filter.unreviewed_only,
    })
}

/// The status line of what shows: the Library's, or Develop's. The
/// Library's is empty before a folder opens.
pub fn status(in_library: bool, library: &str, develop: &str) -> String {
    match (in_library, library) {
        (true, "") => "No folder open".to_owned(),
        (true, library) => library.to_owned(),
        (false, _) => develop.to_owned(),
    }
}

fn lru(stats: &LruStats) -> Value {
    json!({
        "entries": stats.entries,
        "bytes": stats.bytes,
        "budget": stats.budget,
        "high_water": stats.high_water,
        "hits": stats.hits,
        "misses": stats.misses,
        "evictions": stats.evictions,
        "refused": stats.refused,
    })
}

/// The develop renderer: GPU state, the open photo's render status,
/// stage timings, queue depths and caches.
pub fn render(report: &RenderReport, error: Option<&str>) -> Value {
    let renderer = if error.is_some() {
        "unavailable"
    } else if report.started {
        "gpu"
    } else {
        "not_started"
    };
    let status = if error.is_some() {
        "failed"
    } else if report.path.is_none() {
        "idle"
    } else if report.settled {
        "settled"
    } else if !report.opened {
        "decoding"
    } else if report.presented.is_none() {
        "composing"
    } else {
        "draft"
    };
    let mut render = json!({
        "renderer": renderer,
        "adapter": report.adapter,
        "error": error,
        "status": status,
        "settled": report.settled,
        "photo": report.path.as_ref().map(|path| path.display().to_string()),
        "current_frame": report.current.map(|identity| identity.to_string()),
        "presented_frame": report.presented.map(|identity| identity.to_string()),
        // How the open photo's first frame replaced its stand-in (#196):
        // incomplete frames held back under it, and whether the one shown
        // was complete.
        "handover": {
            "held_frames": report.handover.held,
            "over_standin": report.handover.over_standin,
            "shown": report.handover.shown.map(|shown| json!({
                "level": shown.target.label(),
                "visible_tiles": shown.visible_tiles,
                "visible_resident": shown.visible_resident,
                "complete": !crate::develop::is_draft(&shown),
            })),
        },
    });
    if let Some(stats) = &report.stats {
        let service = &stats.service;
        render["view"] = stats.report.map_or(Value::Null, |report| {
            json!({
                "level": report.target.label(),
                "quality": match report.quality {
                    Quality::Draft => "draft",
                    Quality::Settled => "settled",
                },
                "zoom": report.zoom,
                "draws": report.draws,
                "visible_tiles": report.visible_tiles,
                "visible_resident": report.visible_resident,
                "compose_cpu_ms": ms(report.elapsed),
            })
        });
        render["timings"] = json!({
            "decode_ms": optional_ms(service.decode),
            "draft_ready_ms": optional_ms(service.draft_ready),
            "fit_ready_ms": optional_ms(service.fit_ready),
            "first_frame_ms": optional_ms(stats.first_frame_after),
            "last_tile_ms": optional_ms(service.last_tile_produce),
        });
        render["queues"] = json!({
            "pending": stats.pending,
            "queued": service.queued,
            "in_flight": service.in_flight,
        });
        render["stage_runs"] = json!({
            "source": stats.runs.source,
            // Planes the spots were blended over and spots healed (#131).
            "spots": stats.runs.spots,
            "heals": stats.runs.heals,
            "linear": stats.runs.linear,
            "spatial": stats.runs.spatial,
            "final": stats.runs.final_pass,
            "histogram": stats.runs.histogram,
        });
        render["caches"] = json!({
            "gpu": lru(&stats.gpu),
            "cpu_tiles": lru(&service.cpu_cache),
            "cpu_cache_hits": service.cpu_cache_hits,
            "uploads": service.uploads,
        });
        render["rejected_presentations"] = json!(stats.rejected_presentations);
        // Frames too large for the GPU are composed on the CPU (#25), the
        // only path that reads frames back.
        render["fallback"] = json!({
            "cpu_frames": stats.cpu_fallback_frames,
            "readbacks": stats.readbacks.0,
            "readback_bytes": stats.readbacks.1,
            // 4 KiB each, never a frame (#144).
            "histogram_readbacks": stats.histogram_readbacks,
        });
        let pool = &stats.frame_pool;
        render["caches"]["frame_pool"] = json!({
            "textures": pool.textures,
            "in_use": pool.in_use,
            "bytes": pool.bytes,
            "budget": pool.budget,
            "high_water": pool.high_water,
            "allocations": pool.allocations,
            "reuses": pool.reuses,
        });
    }
    if let Some(pool) = &report.pool {
        render["pool"] = json!({
            "parked": pool.parked,
            "decoding": pool.decoding,
            "retiring": pool.retiring,
            "mosaic_bytes": pool.mosaic_bytes,
            "gpu_bytes": pool.gpu_bytes,
            "visible_opens": pool.visible_opens,
            "prefetch_opens": pool.prefetch_opens,
            "raw_reads": pool.raw_reads,
            "prefetch_hits": pool.prefetch_hits,
            "prefetch_wasted": pool.prefetch_wasted,
            "companion": pool.companion,
        });
    }
    render
}

/// A pane's view for `ui.inspect`: the zoom, and the centre as a fraction
/// of the framed image.
pub fn view(view: ViewState) -> Value {
    let ((x, y), (width, height)) = (view.center(), view.image_size());
    json!({
        "zoom": view.zoom(),
        "fit": view.is_fit(),
        "center": [x / width, y / height],
    })
}

/// The background task that makes offline photos' thumbnails from
/// Lightroom's previews (#227 step 5); null when it is not running.
pub fn lightroom_thumbnails(progress: Option<lightroom_import::thumbnails::Progress>) -> Value {
    progress.map_or(Value::Null, |progress| {
        json!({
            "busy": progress.busy,
            "queued": progress.queued,
            "made": progress.made,
            "without_preview": progress.without_preview,
            "failed": progress.failed,
            "references_queued": progress.references_queued,
            "references": progress.references,
            "elapsed_ms": progress.elapsed_ms,
            "last_error": progress.last_error,
        })
    })
}

/// The Lightroom import dialog (#185): its dry-run report's counts by
/// label (with "Lightroom previews"), the root folders, the per-field
/// table and the notes, as shown.
pub fn lightroom(state: &LightroomState) -> Value {
    let counts: serde_json::Map<String, Value> = state
        .get_counts()
        .iter()
        .map(|count| (count.label.to_string(), json!(count.value.as_str())))
        .collect();
    let roots: Vec<Value> = state
        .get_roots()
        .iter()
        .map(|root| {
            json!({
                "index": root.index,
                "recorded": root.recorded.as_str(),
                "folder": root.folder.as_str(),
                "found": root.found,
                // On a volume that is not connected (#227 step 5).
                "offline": root.offline,
                "status": root.status.as_str(),
            })
        })
        .collect();
    let fields: serde_json::Map<String, Value> = state
        .get_fields()
        .iter()
        .map(|field| {
            let value = json!({
                "in_lightroom": field.in_lightroom.as_str(),
                "conflicts": field.conflicts.as_str(),
                "changes": field.changes.as_str(),
            });
            (field.label.to_string(), value)
        })
        .collect();
    // COLLECTIONS AND KEYWORDS (#228 step 4).
    let tree: serde_json::Map<String, Value> = state
        .get_tree()
        .iter()
        .map(|count| (count.label.to_string(), json!(count.value.as_str())))
        .collect();
    json!({
        "dialog_open": state.get_dialog_open(),
        // Apply Lightroom Collections and Keywords… rather than an import.
        "backfill": state.get_backfill(),
        "busy": state.get_busy(),
        "importing": state.get_importing(),
        "catalog": state.get_catalog_name().as_str(),
        "has_report": state.get_has_report(),
        "counts": counts,
        "copy_details": state.get_copy_details().iter().map(|detail| detail.to_string()).collect::<Vec<_>>(),
        "roots": roots,
        // Choose…'s choices when a volume is not connected, by id
        // (`folder`, `volume-<id>`); empty when it picks a folder.
        "root_choices": state
            .get_root_choices()
            .iter()
            .map(|item| json!({"id": item.id.as_str(), "label": item.label.as_str()}))
            .collect::<Vec<_>>(),
        "fields": fields,
        "tree": tree,
        "unused_label": state.get_unused_label().as_str(),
        "include_unused": state.get_include_unused(),
        "details": state
            .get_details()
            .iter()
            .map(|detail| detail.to_string())
            .collect::<Vec<_>>(),
        // Including which photos Lightroom has no preview of.
        "notes": state
            .get_notes()
            .iter()
            .map(|note| note.to_string())
            .collect::<Vec<_>>(),
        "policy": state.get_policy(),
        "problem": state.get_problem().as_str(),
        "import_label": state.get_import_label().as_str(),
        // Import develop settings (#319): the option, its policy, the
        // DEVELOP SETTINGS rows by label, their details and the note.
        "develop": {
            "import": state.get_import_develop(),
            "policy": state.get_develop_policy(),
            "counts": state
                .get_develop()
                .iter()
                .map(|count| (count.label.to_string(), json!({
                    "value": count.value.as_str(),
                    "detail": count.detail.as_str(),
                })))
                .collect::<serde_json::Map<String, Value>>(),
            "details": state
                .get_develop_details()
                .iter()
                .map(|detail| detail.to_string())
                .collect::<Vec<_>>(),
            "note": state.get_develop_note().as_str(),
            "warning": state.get_develop_warning(),
        },
    })
}

/// The background measurement of imported develop settings against
/// Lightroom's previews (#319); null when none runs.
pub fn lightroom_delta_e(progress: Option<lightroom_import::DeltaEProgress>) -> Value {
    progress.map_or(Value::Null, |progress| {
        json!({
            "busy": progress.busy,
            "queued": progress.queued,
            "measured": progress.measured,
            "unmeasured": progress.unmeasured,
            "mean": progress.mean(),
            "elapsed_ms": progress.elapsed_ms,
            "last_error": progress.last_error,
        })
    })
}

/// The open photo's framing (#121): the output (export) size, the crop in
/// effect on the canvas, the crop's centre, the perspective and distortion
/// sliders, whether they warp (`warped`) and whether the lens profile does
/// (`lens_profile`, #92), and how many output pixel centres on the outline
/// (64 per edge plus the corners) map to no stored pixel. Constrain crop
/// keeps that last count at 0, so the photo never shows a corner without
/// image.
pub fn framing(framing: &Framing) -> Value {
    let geometry = framing.geometry();
    let crop = framing.crop();
    let (w, h) = framing.output_size();
    let (stored_w, stored_h) = framing.stored_size();
    let map = framing.output_to_stored();
    let (right, bottom) = (f64::from(w) - 0.5, f64::from(h) - 0.5);
    const SAMPLES: u32 = 64;
    let mut outline = Vec::new();
    for i in 0..=SAMPLES {
        let t = f64::from(i) / f64::from(SAMPLES);
        let x = 0.5 + (right - 0.5) * t;
        let y = 0.5 + (bottom - 0.5) * t;
        outline.extend([(x, 0.5), (x, bottom), (0.5, y), (right, y)]);
    }
    let outside = outline
        .into_iter()
        .filter(|&point| {
            map.apply(point).is_none_or(|(x, y)| {
                !(0.0..=f64::from(stored_w)).contains(&x)
                    || !(0.0..=f64::from(stored_h)).contains(&y)
            })
        })
        .count();
    let (cx, cy) = framing.crop_centre();
    json!({
        "output": [w, h],
        "crop": [crop.x, crop.y, crop.width, crop.height],
        "centre": [cx, cy],
        "warp": geometry.warp_sliders(),
        "warped": framing.fit_warp().is_some(),
        "lens_profile": framing.lens().is_some(),
        "outline_outside": outside,
    })
}

fn extend(report: &mut Value, fields: Value) {
    let Value::Object(fields) = fields else {
        unreachable!("an inspection area contributes an object");
    };
    report
        .as_object_mut()
        .expect("inspection object")
        .extend(fields);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report() -> RenderReport {
        RenderReport {
            started: false,
            adapter: None,
            path: None,
            opened: false,
            current: None,
            presented: None,
            settled: true,
            stats: None,
            pool: None,
            frames: FrameClock::default(),
            handover: crate::develop::Handover::default(),
        }
    }

    #[test]
    fn the_render_status_follows_the_report() {
        assert_eq!(render(&report(), None)["renderer"], "not_started");
        assert_eq!(render(&report(), None)["status"], "idle");
        let failed = render(&report(), Some("no GPU"));
        assert_eq!(
            (&failed["renderer"], &failed["status"], &failed["error"]),
            (&json!("unavailable"), &json!("failed"), &json!("no GPU"))
        );
        let decoding = RenderReport {
            started: true,
            path: Some("photo.raf".into()),
            settled: false,
            ..report()
        };
        assert_eq!(render(&decoding, None)["status"], "decoding");
        assert_eq!(render(&decoding, None)["renderer"], "gpu");
    }

    #[test]
    fn a_warped_framing_fits_inside_the_photo_and_returns_exactly() {
        use develop_pyramid::Orientation;
        use image_domain::{CropRect, Geometry};
        let frame = |geometry| Framing::new((6000, 4000), Orientation::NORMAL, geometry, None);
        let cropped = Geometry {
            crop: Some(CropRect::new(0.1, 0.05, 0.8, 0.9)),
            ..Geometry::default()
        };
        let before = framing(&frame(cropped));
        assert_eq!(before["outline_outside"], 0);
        assert_eq!(before["warped"], false);
        assert_eq!(before["output"], json!([4800, 3600]));
        let warped = framing(&frame(Geometry {
            perspective_vertical: -60.0,
            distortion: 40.0,
            ..cropped
        }));
        assert_eq!(warped["warped"], true);
        assert_eq!(warped["outline_outside"], 0, "{warped}");
        let (w, h) = (
            warped["output"][0].as_u64().expect("w"),
            warped["output"][1].as_u64().expect("h"),
        );
        assert!(w < 4800 && h < 3600, "{warped}");
        assert!((w as f64 / h as f64 - 4.0 / 3.0).abs() < 0.01, "{warped}");
        // Without constraining, the crop's corners would leave the photo.
        let unconstrained = Framing::new(
            (6000, 4000),
            Orientation::NORMAL,
            Geometry {
                perspective_vertical: -60.0,
                ..Geometry::default()
            },
            None,
        );
        // The whole canvas is not: some corner of it has no image.
        let warp = Geometry {
            perspective_vertical: -60.0,
            ..Geometry::default()
        }
        .warp((6000, 4000))
        .expect("warp");
        let empty_corner = [(0.5, 0.5), (5999.5, 0.5), (0.5, 3999.5), (5999.5, 3999.5)]
            .into_iter()
            .any(|corner| {
                warp.to_source(corner).is_none_or(|(x, y)| {
                    !(0.0..=6000.0).contains(&x) || !(0.0..=4000.0).contains(&y)
                })
            });
        assert!(
            empty_corner,
            "the uncropped canvas shows a corner without image"
        );
        assert_eq!(framing(&unconstrained)["outline_outside"], 0);
        assert_eq!(framing(&frame(cropped)), before, "back to 0");
    }

    #[test]
    fn the_lens_profile_alone_is_reported_apart_from_the_warp_sliders() {
        use develop_pyramid::Orientation;
        use image_domain::{Geometry, LensDistortion};
        let lens = LensDistortion::new((6000, 4000), [0.0106, 0.002, -0.0029]);
        let frame = |geometry, lens| {
            framing(&Framing::with_lens(
                (6000, 4000),
                Orientation::NORMAL,
                geometry,
                None,
                lens,
            ))
        };
        let plain = frame(Geometry::default(), None);
        let profile = frame(Geometry::default(), lens);
        assert_eq!(
            (&profile["warped"], &profile["lens_profile"]),
            (&json!(false), &json!(true))
        );
        assert_eq!(profile["outline_outside"], 0, "{profile}");
        assert_eq!(profile["output"], plain["output"]);
        let off = Geometry {
            profile_corrections: false,
            ..Geometry::default()
        };
        assert_eq!(frame(off, lens), plain);
        let both = frame(
            Geometry {
                distortion: 40.0,
                ..Geometry::default()
            },
            lens,
        );
        assert_eq!(
            (&both["warped"], &both["lens_profile"]),
            (&json!(true), &json!(true))
        );
        assert_eq!(both["outline_outside"], 0, "{both}");
    }

    #[test]
    fn frame_timings_are_in_milliseconds() {
        let clock = FrameClock {
            count: 2,
            last: Duration::from_micros(1500),
            max: Duration::from_millis(3),
            total: Duration::from_millis(4),
        };
        let timings = frames(&clock);
        assert_eq!(timings["last_ms"], 1.5);
        assert_eq!(timings["mean_ms"], 2.0);
        assert_eq!(frames(&FrameClock::default())["mean_ms"], Value::Null);
    }

    #[test]
    fn the_filter_uses_the_commands_words() {
        let filter = PhotoFilter {
            flags: vec![Flag::Rejected, Flag::Picked],
            min_rating: 3,
            color_labels: vec![ColorLabel::Red],
            unreviewed_only: true,
            ..PhotoFilter::default()
        };
        assert_eq!(
            super::filter(&filter, None),
            json!({
                "active": true,
                "flags": ["pick", "reject"],
                "rating": 3,
                "labels": ["red"],
                "unreviewed": true,
                "availability": null,
            })
        );
        assert_eq!(
            super::filter(&PhotoFilter::default(), None)["active"],
            false
        );
        let offline = super::filter(
            &PhotoFilter::default(),
            Some(AvailabilityChoice::AvailableOffline),
        );
        assert_eq!(offline["active"], true);
        assert_eq!(offline["availability"], "available_offline");
    }

    #[test]
    fn the_status_is_the_showing_modes() {
        assert_eq!(status(true, "", "No photo open"), "No folder open");
        assert_eq!(status(true, "3 photos", "No photo open"), "3 photos");
        assert_eq!(status(false, "3 photos", "Decoding RAW"), "Decoding RAW");
    }

    #[test]
    fn culling_uses_the_commands_words() {
        let culling = |flag, rating, color_label| Culling {
            flag,
            rating,
            color_label,
            reviewed: true,
        };
        assert_eq!(
            super::culling(&culling(Flag::Picked, 4, ColorLabel::Purple)),
            json!({ "flag": "pick", "rating": 4, "label": "purple" })
        );
        assert_eq!(
            super::culling(&culling(Flag::Unflagged, 0, ColorLabel::None)),
            json!({ "flag": "none", "rating": 0, "label": null })
        );
    }
}
