//! A counter of changes to what smart collection rules read (#518), for
//! the desktop's smart counts.
//!
//! The counts used to follow SQLite's `data_version`, which moves with
//! every commit of another connection: while 100,000 thumbnails were
//! made from Lightroom's previews, every batch made the app count every
//! smart collection again. Library v20 adds `catalog_changes`, one row
//! whose `rule_inputs` triggers raise on every insert, update or delete
//! in the tables rules read ([`RULE_INPUT_TABLES`]). Previews, thumbnails
//! and the like write none of them.
//!
//! A scan does write `photos`: for every file it finds again, unchanged,
//! it marks the photo seen (`seen_scan`), and each scan opens its folder
//! again (`library_roots.last_opened_unix_ms`), so a rescan of 100,000 photos
//! counted every smart collection again for as long as it ran. Library v22
//! leaves the counter alone when an update changes only such scan
//! bookkeeping ([`SCAN_BOOKKEEPING`]), which no rule reads.
//!
//! A migration that rebuilds one of these tables, or adds a column to
//! one with scan bookkeeping, must create its triggers again
//! ([`create_triggers`]); tests check every trigger is there and watches
//! every column.

use rusqlite::Transaction;

use crate::{CatalogError, Library};

/// The tables smart collection rules read (see `crate::smart`).
pub const RULE_INPUT_TABLES: [&str; 13] = [
    "photos",
    "folders",
    "volumes",
    "library_roots",
    "photo_metadata",
    "photo_descriptive_edits",
    "keywords",
    "photo_keywords",
    "collections",
    "collection_photos",
    "develop_state",
    "versions",
    "lightroom_links",
];

/// Columns a scan writes for files it finds unchanged, which no rule reads:
/// an update changing only these leaves the counter alone. Every other
/// column of the table is watched, so a column added later counts until
/// it is listed here.
pub const SCAN_BOOKKEEPING: [(&str, &[&str]); 2] = [
    ("photos", &["seen_scan"]),
    ("library_roots", &["last_opened_unix_ms"]),
];

/// Library v20: the counter and its triggers. It may run again over them
/// (an archive set back to an older version by hand, as tests do), so it
/// keeps what is there.
pub(crate) fn migrate(transaction: &Transaction<'_>) -> Result<(), CatalogError> {
    transaction.execute_batch(
        "CREATE TABLE IF NOT EXISTS catalog_changes (
             id INTEGER PRIMARY KEY CHECK (id = 1),
             rule_inputs INTEGER NOT NULL
         );
         INSERT OR IGNORE INTO catalog_changes (id, rule_inputs) VALUES (1, 0);",
    )?;
    for table in RULE_INPUT_TABLES {
        create_triggers(transaction, table)?;
    }
    Ok(())
}

/// Creates, or creates again, `table`'s three triggers raising the counter.
pub(crate) fn create_triggers(
    transaction: &Transaction<'_>,
    table: &str,
) -> Result<(), CatalogError> {
    for event in ["INSERT", "UPDATE", "DELETE"] {
        let when = match event {
            "UPDATE" => watched_change(transaction, table)?,
            _ => String::new(),
        };
        transaction.execute_batch(&format!(
            "DROP TRIGGER IF EXISTS {name};
             CREATE TRIGGER {name} AFTER {event} ON {table}{when} BEGIN
                 UPDATE catalog_changes SET rule_inputs = rule_inputs + 1 WHERE id = 1;
             END;",
            name = trigger_name(table, event)
        ))?;
    }
    Ok(())
}

/// For a table with scan bookkeeping, a `WHEN` clause that holds if any
/// other column changed; otherwise nothing, so every update counts.
fn watched_change(transaction: &Transaction<'_>, table: &str) -> Result<String, CatalogError> {
    let Some((_, ignored)) = SCAN_BOOKKEEPING.iter().find(|(name, _)| *name == table) else {
        return Ok(String::new());
    };
    let columns: Vec<String> = transaction
        .prepare("SELECT name FROM pragma_table_info(?1)")?
        .query_map([table], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let changed: Vec<String> = columns
        .iter()
        .filter(|column| !ignored.contains(&column.as_str()))
        .map(|column| format!("OLD.\"{column}\" IS NOT NEW.\"{column}\""))
        .collect();
    Ok(format!(
        "\n                 WHEN {}",
        changed.join("\n                   OR ")
    ))
}

/// Library v22: the update triggers skip scan bookkeeping.
pub(crate) fn migrate_scan_bookkeeping(transaction: &Transaction<'_>) -> Result<(), CatalogError> {
    for (table, _) in SCAN_BOOKKEEPING {
        create_triggers(transaction, table)?;
    }
    Ok(())
}

/// The name of `table`'s trigger for `event`.
pub fn trigger_name(table: &str, event: &str) -> String {
    format!("rule_inputs_{table}_{}", event.to_lowercase())
}

impl Library {
    /// A number that moves whenever anything smart collection rules read
    /// changes, on any connection.
    pub fn rule_input_changes(&self) -> Result<i64, CatalogError> {
        Ok(self.connection.query_row(
            "SELECT rule_inputs FROM catalog_changes WHERE id = 1",
            [],
            |row| row.get(0),
        )?)
    }
}
