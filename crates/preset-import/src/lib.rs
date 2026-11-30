//! Lightroom and Camera Raw develop presets into PWL presets (#175, step
//! 1): `.lrtemplate` files (Lua tables, read by a small bounded parser and
//! never executed, [`lua`]) and `.xmp` presets (`crs:` fields, through
//! `raw_loader`'s bounded XMP reader), mapped field by field
//! ([`mapping`]) into normal, partial PWL presets with a report of what
//! was mapped, approximated or skipped and which PWL tools are missing.
//!
//! The mapping is the one Lightroom-field → PWL mapping: the Lightroom
//! catalog import reads a photo's develop settings through it too
//! ([`read_develop_text`]).
//!
//! The desktop app's Presets ▸ Import Lightroom Presets… and the `pwl
//! presets import` command both use [`plan`] (the dry run) then
//! [`apply`].

mod fields;
pub mod lua;
pub mod mapping;
mod plan;

pub use fields::{
    CRS_NAMESPACE, FieldValue, LightroomSettings, ReadError, format_number, read_develop_text,
    read_lrtemplate, read_xmp_preset,
};
pub use mapping::{Conversion, Counts, FieldReport, Outcome, Skip, Tool, convert};
pub use plan::{
    Action, FALLBACK_GROUP, Format, MAX_FILE_BYTES, MAX_FILES, MAX_FOLDER_DEPTH, Plan, Planned,
    ToolUse, Written, apply, find_files, plan, read_file, remove_written, report, restore_written,
};
