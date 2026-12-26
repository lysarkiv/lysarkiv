use std::fs;
use std::path::Path;

use develop_settings::film::{FilmData, FilmLook};
use film_model::data::{
    filter::{FilterCurve, Scale},
    presets::{CouplerPresets, GrainPresets},
    profile::Profile,
    table::SpectralTable,
};
use film_model::{EnlargerFilters, Look, Output, StockData};

use super::store::{FilmStore, Result};

fn optional<T>(
    dir: &Path,
    path: &str,
    parse: impl FnOnce(&[u8]) -> film_model::Result<T>,
) -> Result<Option<T>> {
    match fs::read(dir.join(path)) {
        Ok(bytes) => Ok(Some(parse(&bytes)?)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

pub(super) fn neutral(
    store: &FilmStore,
    look: &FilmLook,
    paper: &FilmData,
    preset: &FilmData,
    illuminant: String,
    base: [f64; 3],
) -> Result<[f32; 3]> {
    let path = |pin: &FilmData| {
        store
            .resolve(&pin.sha256)
            .ok_or_else(|| format!("{} is not installed.", pin.name))
    };
    let dir = path(preset)?;
    let table = path(&look.table)?;
    let table = SpectralTable::load(&fs::read(&table)?, &fs::read(table.with_extension("toml"))?)?;
    let filters = EnlargerFilters {
        kg3: optional(&dir, "filters/heat_absorbing/schott/KG3.csv", |b| {
            FilterCurve::from_csv(b, Scale::Fraction)
        })?,
        lens: optional(
            &dir,
            "filters/lens_transmission/canon/canon_24_f28_is.csv",
            |b| FilterCurve::from_csv(b, Scale::Percent),
        )?,
        dichroics: None,
    };
    let data = StockData {
        couplers: optional(&dir, "presets/couplers.toml", CouplerPresets::load)?,
        grain: optional(&dir, "presets/grain.toml", GrainPresets::load)?,
        neutral_filters: None,
    };
    let film = Profile::load(&fs::read(path(&look.stock)?)?)?;
    let paper = Profile::load(&fs::read(path(paper)?)?)?;
    let mut model = Look::new(film, Output::Print(Box::new(paper)), &data)?;
    model.enlarger.illuminant = illuminant;
    model.enlarger.neutral_filters = base;
    let shifts = model.solve_neutral_filter_shifts(&table, &filters)?;
    Ok([
        base[0],
        base[1] + shifts.m_filter_shift,
        base[2] + shifts.y_filter_shift,
    ]
    .map(|value| value as f32))
}
