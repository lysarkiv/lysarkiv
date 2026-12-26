//! Lightroom and Camera Raw develop presets into Lysarkiv presets (#175, step
//! 1): `.lrtemplate` files (Lua tables, read by a small bounded parser and
//! never executed, [`lua`]) and `.xmp` presets (`crs:` fields, through
//! `raw_loader`'s bounded XMP reader), mapped field by field
//! ([`mapping`]) into normal, partial Lysarkiv presets with a report of what
//! was mapped, approximated or skipped and which Lysarkiv tools are missing.
//!
//! The mapping is the one Lightroom-field → Lysarkiv mapping: the Lightroom
//! catalog import reads a photo's develop settings through it too
//! ([`read_develop_text`]).
//!
//! The desktop app's Import Presets… and the `pwl presets import` command
//! both use [`plan`] (the dry run) then [`apply`]. A file's format is read
//! from its content, not its extension (#255), and Lysarkiv's own presets are
//! planned alongside Lightroom's ([`read_preset`]).

mod fields;
pub mod local;
pub mod lua;
pub mod mapping;
pub mod migrate;
mod plan;
pub mod profiles;

pub use fields::{
    CRS_NAMESPACE, FieldValue, LightroomSettings, ReadError, format_number, read_develop_text,
    read_lrtemplate, read_xmp_preset,
};
pub use mapping::{
    Conversion, Counts, FieldReport, Outcome, PhotoFrame, Skip, Tool, convert, convert_photo,
    not_carried,
};
pub use plan::{
    Action, EXTENSIONS, Existing, FALLBACK_GROUP, Format, MAX_FILE_BYTES, MAX_FILES,
    MAX_FOLDER_DEPTH, Plan, Planned, ToolUse, Written, apply, apply_with, find_files, find_pack,
    plan, plan_found, read_file, read_preset, remove_written, report, restore_written, to_write,
};
