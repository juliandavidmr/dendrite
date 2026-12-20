use rusqlite::{Connection, TransactionBehavior};

use crate::StoreError;

/// Current schema version. There are no upgrade paths during the beta: a database with any
/// other version is rejected and must be recreated.
const SCHEMA_VERSION: i64 = 3;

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
    tx.commit()?;
    Ok(())
}
