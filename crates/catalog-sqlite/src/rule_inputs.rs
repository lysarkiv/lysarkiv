//! A counter of changes to what smart collection rules read (#518), for
//! the desktop's smart counts.
//!
//! The counts used to follow SQLite's `data_version`, which moves with
//! every commit of another connection: while 100,000 thumbnails were
//! made from Lightroom's previews, every batch made the app count every
//! smart collection again. Library v20 adds `catalog_changes`, one row
//! whose `rule_inputs` triggers raise on every insert, update or delete
//! in the tables rules read ([`RULE_INPUT_TABLES`]). Previews, thumbnails,
//! scans and the like write none of them.
//!
//! A migration that rebuilds one of these tables must create its
//! triggers again ([`create_triggers`]); a test checks every one is there.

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
        transaction.execute_batch(&format!(
            "DROP TRIGGER IF EXISTS {name};
             CREATE TRIGGER {name} AFTER {event} ON {table} BEGIN
                 UPDATE catalog_changes SET rule_inputs = rule_inputs + 1 WHERE id = 1;
             END;",
            name = trigger_name(table, event)
        ))?;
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
