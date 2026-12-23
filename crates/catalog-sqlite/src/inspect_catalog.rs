//! Read-only preflight for File > Open Catalog. Never migrates an unrelated
//! SQLite database, nor changes a newer catalog's journal mode.

use std::path::Path;

use rusqlite::{Connection, OpenFlags};

use crate::{CatalogError, DEVELOP_COMPONENT_VERSION, LIBRARY_COMPONENT_VERSION};

pub fn check_catalog(path: &Path) -> Result<(), CatalogError> {
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let table = |name: &str| -> Result<bool, CatalogError> {
        Ok(connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
            [name],
            |row| row.get(0),
        )?)
    };
    if !table("photos")? || !table("develop_state")? {
        return Err(CatalogError::InvalidValue(
            "not a Photo Workflow Lab archive",
        ));
    }
    // These columns also identify the original develop-only catalogs.
    connection.prepare("SELECT id, source_path FROM photos LIMIT 0")?;
    connection.prepare("SELECT settings_json FROM develop_state LIMIT 0")?;
    // Keyed by photo before library v17, by version since.
    if connection
        .prepare("SELECT photo_id FROM develop_state LIMIT 0")
        .is_err()
    {
        connection.prepare("SELECT version_id FROM develop_state LIMIT 0")?;
    }
    if table("catalog_components")? {
        for (component, supported) in [
            ("develop", DEVELOP_COMPONENT_VERSION),
            ("library", LIBRARY_COMPONENT_VERSION),
        ] {
            let found: i64 = connection.query_row(
                "SELECT coalesce(max(version), 0) FROM catalog_components WHERE component=?1",
                [component],
                |row| row.get(0),
            )?;
            if found > supported {
                return Err(CatalogError::NewerSchema {
                    component,
                    found,
                    supported,
                });
            }
        }
    }
    Ok(())
}
