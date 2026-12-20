use rusqlite::{Connection, TransactionBehavior};

use crate::StoreError;

/// Current schema version. There are no upgrade paths during the beta: a database with any
/// other version is rejected and must be recreated.
const SCHEMA_VERSION: i64 = 3;

/// Data derived from other tables that can be recomputed at any time.
const DERIVED_CACHES: &str = "
CREATE TABLE IF NOT EXISTS asset_text (
    hash TEXT PRIMARY KEY NOT NULL REFERENCES assets(hash) ON DELETE CASCADE,
    engine TEXT NOT NULL,
    text_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);
";

pub(crate) fn initialize(connection: &mut Connection) -> Result<(), StoreError> {
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    match tx.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))? {
        SCHEMA_VERSION => {}
        0 => {
            tx.execute_batch(include_str!("schema.sql"))?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
        version => return Err(StoreError::UnsupportedSchema(version)),
    }
    // Rebuildable caches are added without a version bump, so existing databases keep working.
    tx.execute_batch(DERIVED_CACHES)?;
    tx.commit()?;
    Ok(())
}
