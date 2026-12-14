//! Imports a Lightroom Classic catalog's metadata (#185, phase 1) and shows
//! Lightroom's own previews as references (phase 2).
//!
//! Strictly read-only towards Lightroom: [`Catalog::read`] opens the
//! `.lrcat` through SQLite's read-only, `immutable` URI, so neither the
//! catalog nor its `.lrcat.lock` is touched, and no journal or WAL file is
//! created beside it. Only files on disk are needed; Lightroom itself is not.
//!
//! [`Plan::new`] is the dry run: it matches each master image by its
//! recorded absolute path (a moved root folder can be replaced with
//! [`Plan::remap`]) and [`Plan::report`] counts, per field, what Lightroom
//! has, what conflicts with this catalog and what a [`Policy`] would change.
//! [`Plan::apply`] then writes flags, ratings, colour labels, title,
//! caption, creator and copyright in one catalog transaction, and links
//! each photo to its Lightroom image (id and UUID, keyword and collection
//! paths with Lightroom's item ids). Virtual copies of matched masters
//! become versions (#320). Files in unsupported formats are skipped.
//!
//! Since #319 the import can also bring each photo's develop settings as a
//! starting point ([`develop`]): [`Plan::scan_develop`] converts every
//! matched image's newest `Adobe_imageDevelopSettings` row with the
//! Lightroom-field mapping that preset import uses (#175), in its per-photo
//! mode (crop and straighten, lens corrections on or off, custom white
//! balance, linear and radial masks, spots), and [`Plan::report_with`] and
//! [`Plan::apply_with`] take a [`DevelopPolicy`]: only photos not yet edited
//! here, or overwrite. The develops are written in the import's transaction
//! and undone with it, and each photo keeps a [`PhotoReport`] of what was
//! carried and what was not (AI masks and AI Denoise never are, by the
//! no-AI rule; brush masks not yet). [`measure_develop_delta_e`] then
//! records the mean ΔE of this app's render against Lightroom's preview.
//!
//! Since #228 step 4 the import also brings Lightroom's keyword tree (the
//! keywords applied in Lightroom with their parents, synonyms and export
//! flags; the unused ones when asked) and all its sets and collections,
//! empty ones too, merged by path at the top level; Lightroom's Quick
//! Collection becomes "Quick Collection (Lightroom)". Since step 5 a smart
//! collection is imported with its rules when every rule has an equivalent
//! here ([`map_smart`]); the others are listed as skipped, with the first
//! rule that does not map. [`Backfill`] applies the keywords and collections
//! the first imports' links stored to the photos they imported.
//!
//! Phase 2 reads the `… Previews.lrdata` beside the catalog, as read-only
//! as the catalog itself (see [`previews`]): the dry run counts the matched
//! photos with and without a Lightroom preview, and [`ensure_reference`]
//! extracts a linked photo's preview once into this catalog's preview cache
//! (kind `reference`), the reference for its old Lightroom develop.

mod backfill;
mod catalog;
pub mod delta_e;
pub mod develop;
mod labels;
mod plan;
pub mod previews;
mod progress;
mod reference;
pub mod roots;
mod smart;
pub mod synthetic;
pub mod thumbnails;
mod xmp;

pub use backfill::{Backfill, BackfillReport, BackfillRun, BackfillSource, backfill_keywords};
pub use catalog::{
    Catalog, Collection, CollectionCounts, CollectionKind, ExportFlags, Image, Keyword, ReadError,
    Root, SmartRule, develop_settings, read_only_uri, smart_rules,
};
pub use delta_e::{DeltaE, DeltaEProgress, DeltaETask, measure_develop_delta_e};
pub use develop::{
    DevelopFieldCount, DevelopPolicy, DevelopReader, DevelopScan, DevelopSection, DevelopSummary,
    FieldOutcome, LightroomDevelop, PhotoReport, sentence,
};
pub use labels::{LABEL_NAMES, color_label, color_name};
pub use plan::{
    Applied, CopyReport, Field, FieldReport, Found, LabelReport, Match, Plan, Policy,
    PreviewReport, QUICK_COLLECTION, Report, RootPlan, RootReport, TreeReport, Values, decide,
    keyword_name, same_keywords,
};
pub use previews::{
    PreviewEntry, PreviewIndex, PreviewSource, PreviewState, Previews, PreviewsError,
    previews_beside,
};
pub use progress::{ReadObserver, ReadProgress};
pub use reference::{
    NoReference, Provenance, REFERENCE_LONG_EDGE, REFERENCE_PIPELINE_VERSION, Reference, Source,
    cached_reference, ensure_reference, preview_status, reference_link,
};
pub use smart::{SmartEntry, SmartGroup, Unmapped, map_smart, smart_group};
pub use xmp::{packet as xmp_packet, title as xmp_title};
