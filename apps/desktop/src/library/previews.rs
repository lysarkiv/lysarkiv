//! Offline previews in the Library (#227, step 3): the policy, rules,
//! budget and marks `library.previews.*` set, and what `ui.inspect`
//! reports of them. The catalog keeps the settings; the background pass
//! ([`library_index::OfflinePreviews`]) is poked to plan again after each.

use catalog_sqlite::{
    CollectionId, OfflineMark, PreviewPolicy, PreviewRules, PreviewScope, ThumbnailKeeping,
    VolumeId,
};
use library_index::{PolicyCost, VolumePreviewStatus};
use serde_json::{Value, json};

use super::{LibraryController, Place};

/// The smallest budget for viewed previews: 1 GB.
pub const MIN_PREVIEW_BUDGET: u64 = 1_000_000_000;

impl LibraryController {
    fn catalog_for_previews(&mut self) -> Result<&mut catalog_sqlite::Library, String> {
        self.catalog
            .as_mut()
            .map_err(|error| format!("offline previews are unavailable: {error}"))
    }

    fn previews_saved(
        &self,
        outcome: Result<(), catalog_sqlite::CatalogError>,
    ) -> Result<(), String> {
        outcome.map_err(|error| format!("could not save offline previews: {error}"))?;
        self.previews_changed();
        Ok(())
    }

    /// `library.previews.policy`: a volume's policy, and its rules for
    /// Selected when given. Only network and external volumes have one.
    pub fn set_preview_policy(
        &mut self,
        volume: VolumeId,
        policy: PreviewPolicy,
        rules: Option<PreviewRules>,
    ) -> Result<String, String> {
        let known = self.known_volume(volume)?;
        if !known.kind.offline_capable() {
            return Err(format!(
                "{} is on this Mac: its photos never go offline",
                known.display_name()
            ));
        }
        let name = known.display_name();
        let outcome =
            self.catalog_for_previews()?
                .set_preview_policy(volume, policy, rules.as_ref());
        self.previews_saved(outcome)?;
        Ok(format!("Offline previews for {name}: {}", policy.label()))
    }

    /// A volume's rules for Selected (the defaults if unknown).
    pub fn preview_rules(&self, volume: VolumeId) -> PreviewRules {
        self.catalog
            .as_ref()
            .ok()
            .and_then(|catalog| catalog.volume_previews().ok())
            .and_then(|volumes| {
                volumes
                    .into_iter()
                    .find(|previews| previews.volume == volume)
            })
            .map(|previews| previews.rules)
            .unwrap_or_default()
    }

    /// `library.previews.budget`: the budget for viewed previews.
    pub fn set_preview_budget(&mut self, bytes: u64) -> Result<String, String> {
        let bytes = bytes.max(MIN_PREVIEW_BUDGET);
        let outcome = self.catalog_for_previews()?.set_preview_budget(bytes);
        self.previews_saved(outcome)?;
        Ok(format!("Viewed previews may use {}", format_bytes(bytes)))
    }

    /// `library.previews.thumbnails`: where thumbnails of network and
    /// external photos are kept.
    pub fn set_thumbnail_keeping(&mut self, keeping: ThumbnailKeeping) -> Result<String, String> {
        let outcome = self.catalog_for_previews()?.set_thumbnail_keeping(keeping);
        self.previews_saved(outcome)?;
        Ok(match keeping {
            ThumbnailKeeping::Durable => "Thumbnails are kept for offline use".to_owned(),
            ThumbnailKeeping::Cache => "Thumbnails are kept in the cache".to_owned(),
        })
    }

    /// `library.previews.offline` on a folder or volume: Available Offline
    /// (`Some(Pin)`), Not Offline (`Some(Exclude)`) or as its parent.
    pub fn set_place_offline(
        &mut self,
        place: &Place,
        mark: Option<OfflineMark>,
    ) -> Result<String, String> {
        let (volume, relative) = match place {
            Place::Volume(volume) => (*volume, String::new()),
            Place::Folder(volume, relative) => (*volume, relative.clone()),
        };
        let known = self.known_volume(volume)?;
        if !known.kind.offline_capable() {
            return Err(format!(
                "{} is on this Mac: its photos never go offline",
                known.display_name()
            ));
        }
        let name = if relative.is_empty() {
            known.display_name()
        } else {
            relative.rsplit('/').next().unwrap_or(&relative).to_owned()
        };
        let outcome = self
            .catalog_for_previews()?
            .set_folder_offline(volume, &relative, mark);
        self.previews_saved(outcome)?;
        self.offline_marks_changed();
        self.folders_stale(false);
        Ok(mark_message(&name, mark))
    }

    /// `library.previews.offline` on a collection or set.
    pub fn set_collection_offline(
        &mut self,
        id: CollectionId,
        offline: bool,
    ) -> Result<String, String> {
        let name = self.name_of(id);
        let outcome = self
            .catalog_for_previews()?
            .set_collection_offline(id, offline);
        self.previews_saved(outcome)?;
        self.offline_marks_changed();
        Ok(if offline {
            mark_message(&name, Some(OfflineMark::Pin))
        } else {
            format!("{name} is no longer available offline")
        })
    }

    /// `library.previews.discard`: pinned previews come back in the
    /// background.
    pub fn discard_previews(&mut self, scope: PreviewScope) -> Result<String, String> {
        let offline = self.offline_pass()?;
        offline.discard(scope);
        Ok("Discarding offline previews".to_owned())
    }

    /// `library.previews.free`: evicts viewed previews down to the budget
    /// now, offline volumes' too.
    pub fn free_preview_space(&mut self) -> Result<String, String> {
        self.offline_pass()?.free_space_now();
        Ok("Freeing space used by viewed previews".to_owned())
    }

    fn offline_pass(&self) -> Result<&library_index::OfflinePreviews, String> {
        self.offline.as_deref().ok_or_else(|| {
            let reason = self.catalog.as_ref().err().cloned().unwrap_or_default();
            format!("offline previews are unavailable: {reason}")
        })
    }

    /// `ui.inspect`'s `library.offline_previews`.
    pub fn previews_report(&self) -> Value {
        let Some(offline) = &self.offline else {
            return Value::Null;
        };
        let status = offline.status();
        json!({
            "activity": status.activity.as_str(),
            "message": status.message,
            "settled": offline.settled(),
            "budget": status.budget,
            "unpinned_bytes": status.unpinned_bytes,
            "free_bytes": status.free_bytes,
            "thumbnails": status.keeping.as_str(),
            "average_preview_bytes": status.average_preview_bytes,
            "made": status.made,
            "evicted": status.evicted,
            "moved_thumbnails": status.moved_thumbnails,
            "passes": status.passes,
            "volumes": status.volumes.iter().map(volume_report).collect::<Vec<_>>(),
        })
    }
}

fn mark_message(name: &str, mark: Option<OfflineMark>) -> String {
    match mark {
        Some(OfflineMark::Pin) => format!("{name} is available offline"),
        Some(OfflineMark::Exclude) => format!("{name} is not kept offline"),
        None => format!("{name} follows its volume's offline previews"),
    }
}

fn volume_report(status: &VolumePreviewStatus) -> Value {
    json!({
        "volume": status.volume.value(),
        "policy": status.policy.as_str(),
        "rules": rules_report(&status.rules),
        "online": status.online,
        "photos": status.photos,
        "offline_previews": status.offline_previews,
        "bytes": status.bytes,
        "pinned": status.pinned,
        "queued": status.queued,
        "stale": status.stale,
        "thumbnail_only": status.thumbnail_only,
        "no_preview": status.no_preview,
        "durable_thumbnails": status.durable_thumbnails,
        "durable_thumbnail_bytes": status.durable_thumbnail_bytes,
        "choices": status.choices.iter().map(cost_report).collect::<Vec<_>>(),
    })
}

pub fn rules_report(rules: &PreviewRules) -> Value {
    json!({
        "picked": rules.picked,
        "rating": rules.min_rating,
        "months": rules.recent_months,
        "collection": rules.in_collection,
    })
}

fn cost_report(cost: &PolicyCost) -> Value {
    json!({
        "policy": cost.policy.as_str(),
        "pinned": cost.pinned,
        "missing": cost.missing,
        "missing_developed": cost.missing_developed,
        "disk_bytes": cost.disk_bytes,
        "more_disk_bytes": cost.more_disk_bytes,
        "read_bytes": cost.read_bytes,
    })
}

/// `bytes` as the UI shows sizes: "820 MB", "14.2 GB".
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["kB", "MB", "GB", "TB"];
    if bytes < 1_000 {
        return format!("{bytes} bytes");
    }
    let mut value = bytes as f64 / 1_000.0;
    let mut unit = 0;
    while value >= 1_000.0 && unit + 1 < UNITS.len() {
        value /= 1_000.0;
        unit += 1;
    }
    if value < 10.0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_as_the_ui_shows_them() {
        assert_eq!(format_bytes(512), "512 bytes");
        assert_eq!(format_bytes(820_000_000), "820 MB");
        assert_eq!(format_bytes(14_200_000_000), "14 GB");
        assert_eq!(format_bytes(1_500_000_000), "1.5 GB");
        assert_eq!(format_bytes(20_000_000_000), "20 GB");
    }

    #[test]
    fn marks_read_as_sentences() {
        assert_eq!(
            mark_message("2024", Some(OfflineMark::Pin)),
            "2024 is available offline"
        );
        assert_eq!(
            mark_message("Trips", None),
            "Trips follows its volume's offline previews"
        );
    }
}
