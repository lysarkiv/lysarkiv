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
//! [`Plan::apply`] then writes flags, ratings, colour labels, keywords
//! (flattened), title, caption, creator and copyright in one catalog
//! transaction, and links each photo to its Lightroom image (id and UUID,
//! keyword paths, collections). Virtual copies and unsupported formats are
//! reported and skipped; develop settings are not read.
//!
//! Phase 2 reads the `… Previews.lrdata` beside the catalog, as read-only
//! as the catalog itself (see [`previews`]): the dry run counts the matched
//! photos with and without a Lightroom preview, and [`ensure_reference`]
//! extracts a linked photo's preview once into this catalog's preview cache
//! (kind `reference`), the reference for its old Lightroom develop.

mod catalog;
mod labels;
mod plan;
pub mod previews;
mod reference;
pub mod synthetic;
mod xmp;

pub use catalog::{Catalog, CollectionCounts, Image, ReadError, Root, read_only_uri};
pub use labels::{LABEL_NAMES, color_label, color_name};
pub use plan::{
    Applied, Field, FieldReport, Found, LabelReport, Match, Plan, Policy, PreviewReport, Report,
    RootPlan, RootReport, Values, decide,
};
pub use previews::{
    PreviewEntry, PreviewIndex, PreviewSource, PreviewState, Previews, PreviewsError,
    previews_beside,
};
pub use reference::{
    NoReference, Provenance, REFERENCE_LONG_EDGE, REFERENCE_PIPELINE_VERSION, Reference, Source,
    cached_reference, ensure_reference, preview_status, reference_link,
};
pub use xmp::{packet as xmp_packet, title as xmp_title};
