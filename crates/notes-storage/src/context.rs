//! Context engine persistence: cached entity facts and bell notifications. Values are
//! opaque JSON owned by `notes-context`; storage only keys and timestamps them.

use rusqlite::{OptionalExtension, params};

use crate::{SqliteNoteStore, StoreError};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoredFacts {
    pub entity_key: String,
    pub provider: String,
    pub facts_json: String,
    pub fetched_at_ms: i64,
}

impl SqliteNoteStore {
    pub fn save_entity_facts(&mut self, facts: &[StoredFacts]) -> Result<(), StoreError> {
        let tx = self.0.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO entity_facts (entity_key, provider, facts_json, fetched_at_ms)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(entity_key) DO UPDATE SET provider = excluded.provider,
                     facts_json = excluded.facts_json, fetched_at_ms = excluded.fetched_at_ms",
            )?;
            for f in facts {
                stmt.execute(params![
                    f.entity_key,
                    f.provider,
                    f.facts_json,
                    f.fetched_at_ms
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn load_entity_facts(&self, keys: &[String]) -> Result<Vec<StoredFacts>, StoreError> {
        let mut stmt = self.0.prepare_cached(
            "SELECT entity_key, provider, facts_json, fetched_at_ms FROM entity_facts WHERE entity_key = ?1",
        )?;
        let mut out = Vec::new();
        for key in keys {
            if let Some(row) = stmt
                .query_row([key], |row| {
                    Ok(StoredFacts {
                        entity_key: row.get(0)?,
                        provider: row.get(1)?,
                        facts_json: row.get(2)?,
                        fetched_at_ms: row.get(3)?,
                    })
                })
                .optional()?
            {
                out.push(row);
            }
        }
        Ok(out)
    }

    pub fn save_notification(
        &mut self,
        id: &str,
        json: &str,
        updated_at_ms: i64,
    ) -> Result<(), StoreError> {
        self.0.execute(
            "INSERT INTO notifications (id, json, updated_at_ms) VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET json = excluded.json, updated_at_ms = excluded.updated_at_ms",
            params![id, json, updated_at_ms],
        )?;
        Ok(())
    }

    /// Newest first, capped so a long-lived database doesn't load every historic item.
    pub fn list_notifications(&self, limit: usize) -> Result<Vec<String>, StoreError> {
        let mut stmt = self
            .0
            .prepare("SELECT json FROM notifications ORDER BY updated_at_ms DESC LIMIT ?1")?;
        let rows = stmt.query_map([limit as i64], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}
