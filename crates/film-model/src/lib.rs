// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! Spectral film simulation: a CPU reference port of
//! [spektrafilm](https://github.com/andreavolpato/spektrafilm) by Andrea
//! Volpato.
//!
//! The crate reads film data as bytes (profiles, presets, spectral tables,
//! filter curves), builds a [`Plan`] for one [`Look`], and renders linear
//! RGB images with it: whole, one region at a time, or in bands. It has no I/O of its own and no
//! dependency on the rest of the workspace.

pub mod balance;
pub mod colour;
pub mod couplers;
pub mod curves;
pub mod data;
mod diffusion;
pub mod error;
mod fastmath;
pub mod gamut;
pub mod gpu;
pub mod grain;
pub mod interp;
pub mod look;
mod memo;
pub mod plan;
pub mod render;
pub mod spatial;
pub mod spectral;

pub use balance::NeutralShifts;
pub use colour::{ColourSpace, Encoding};
pub use error::{Error, Result};
pub use look::{Look, Output, StockData};
pub use plan::Plan;
pub use render::{Region, RenderOptions};
pub use spectral::EnlargerFilters;
