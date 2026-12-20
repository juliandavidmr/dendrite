//! Persistence for the context engine: fetched facts, bell notifications and the user's
//! decisions (confirmed claims, muted suggestions, provider overrides).

use std::collections::{HashMap, HashSet};

use notes_context::{IssueFacts, Notification, PrFacts, ProviderManifest, ReleaseFacts};
use notes_domain::NoteId;
use notes_i18n::t;
use notes_storage::{NoteStore, StoredFacts};

use super::{Desktop, Result};

const MUTED_KEY: &str = "context.muted_notifications";
const CLAIMS_KEY: &str = "context.claim_decisions";
const PAUSED_KEY: &str = "context.paused_notes";
/// User JSON overrides for provider manifests (see `notes_context::merge_overrides`).
pub const PROVIDERS_KEY: &str = "context.providers";

impl Desktop {
    pub fn load_pr_facts(&self, keys: &[String]) -> Result<Vec<(PrFacts, i64)>> {
        Ok(self
            .store
            .load_entity_facts(keys)?
            .into_iter()
            .filter_map(|row| {
                serde_json::from_str(&row.facts_json)
                    .ok()
                    .map(|facts| (facts, row.fetched_at_ms))
            })
            .collect())
    }

    pub fn save_pr_facts(&mut self, facts: &[PrFacts], fetched_at_ms: i64) -> Result<()> {
        let rows = facts
            .iter()
            .map(|f| {
                Ok(StoredFacts {
                    entity_key: f.key(),
                    provider: f.source.clone(),
                    facts_json: serde_json::to_string(f)?,
                    fetched_at_ms,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        self.store.save_entity_facts(&rows)?;
        Ok(())
    }

    /// Release facts share the `entity_facts` table with PRs; keys never collide
    /// (`gh-release:` vs `gh-pr:`).
    pub fn load_release_facts(&self, keys: &[String]) -> Result<Vec<(ReleaseFacts, i64)>> {
        Ok(self
            .store
            .load_entity_facts(keys)?
            .into_iter()
            .filter_map(|row| {
                serde_json::from_str(&row.facts_json)
                    .ok()
                    .map(|facts| (facts, row.fetched_at_ms))
            })
            .collect())
    }

    pub fn save_release_facts(&mut self, facts: &[ReleaseFacts], fetched_at_ms: i64) -> Result<()> {
        let rows = facts
            .iter()
            .map(|f| {
                Ok(StoredFacts {
                    entity_key: f.key(),
                    provider: f.source.clone(),
                    facts_json: serde_json::to_string(f)?,
                    fetched_at_ms,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        self.store.save_entity_facts(&rows)?;
        Ok(())
    }

    /// Issue facts share the `entity_facts` table too, under `gh-issue:` keys.
    pub fn load_issue_facts(&self, keys: &[String]) -> Result<Vec<(IssueFacts, i64)>> {
        Ok(self
            .store
            .load_entity_facts(keys)?
            .into_iter()
            .filter_map(|row| {
                serde_json::from_str(&row.facts_json)
                    .ok()
                    .map(|facts| (facts, row.fetched_at_ms))
            })
            .collect())
    }

    pub fn save_issue_facts(&mut self, facts: &[IssueFacts], fetched_at_ms: i64) -> Result<()> {
        let rows = facts
            .iter()
            .map(|f| {
                Ok(StoredFacts {
                    entity_key: f.key(),
                    provider: f.source.clone(),
                    facts_json: serde_json::to_string(f)?,
                    fetched_at_ms,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        self.store.save_entity_facts(&rows)?;
        Ok(())
    }

    pub fn load_notifications(&self) -> Result<(Vec<Notification>, HashSet<String>)> {
        let items = self
            .store
            .list_notifications(200)?
            .into_iter()
            .filter_map(|json| serde_json::from_str(&json).ok())
            .collect();
        Ok((items, self.json_setting(MUTED_KEY)?.unwrap_or_default()))
    }

    pub fn save_notification(&mut self, notification: &Notification) -> Result<()> {
        self.store.save_notification(
            &notification.id,
            &serde_json::to_string(notification)?,
            notification.updated_at_ms,
        )?;
        Ok(())
    }

    pub fn save_muted_notifications(&mut self, muted: &HashSet<String>) -> Result<()> {
        self.save_json_setting(MUTED_KEY, muted)
    }

    /// note id → claim id → confirmed (true) or rejected (false).
    pub fn load_claim_decisions(&self) -> Result<HashMap<NoteId, HashMap<String, bool>>> {
        let raw: HashMap<String, HashMap<String, bool>> =
            self.json_setting(CLAIMS_KEY)?.unwrap_or_default();
        Ok(raw
            .into_iter()
            .filter_map(|(id, decisions)| {
                uuid::Uuid::parse_str(&id)
                    .ok()
                    .map(|uuid| (NoteId(uuid), decisions))
            })
            .collect())
    }

    pub fn save_claim_decisions(
        &mut self,
        decisions: &HashMap<NoteId, HashMap<String, bool>>,
    ) -> Result<()> {
        let raw: HashMap<String, &HashMap<String, bool>> = decisions
            .iter()
            .map(|(id, d)| (id.0.to_string(), d))
            .collect();
        self.save_json_setting(CLAIMS_KEY, &raw)
    }

    pub fn load_paused_notes(&self) -> Result<HashSet<NoteId>> {
        let raw: HashSet<String> = self.json_setting(PAUSED_KEY)?.unwrap_or_default();
        Ok(raw
            .iter()
            .filter_map(|id| uuid::Uuid::parse_str(id).ok().map(NoteId))
            .collect())
    }

    pub fn save_paused_notes(&mut self, paused: &HashSet<NoteId>) -> Result<()> {
        let raw: HashSet<String> = paused.iter().map(|id| id.0.to_string()).collect();
        self.save_json_setting(PAUSED_KEY, &raw)
    }

    /// Built-in providers with the user's overrides applied. A malformed override is
    /// reported and ignored rather than disabling the engine.
    pub fn provider_manifests(&self) -> (Vec<ProviderManifest>, Option<String>) {
        let builtin = notes_context::builtin_providers();
        match self.store.get_setting(PROVIDERS_KEY) {
            Ok(Some(json)) => match notes_context::merge_overrides(builtin.clone(), &json) {
                Ok(merged) => (merged, None),
                Err(error) => (
                    builtin,
                    Some(t!("state.provider_overrides_ignored", error = error)),
                ),
            },
            _ => (builtin, None),
        }
    }

    /// (note id, title, markdown) for every live note: used to count how many notes would
    /// benefit from a missing tool.
    pub fn all_note_texts(&self) -> Result<Vec<(NoteId, String, String)>> {
        Ok(self
            .store
            .list_notes()?
            .into_iter()
            .filter(|n| !n.sync.deleted)
            .map(|n| (n.id, n.title, n.markdown))
            .collect())
    }

    fn json_setting<T: serde::de::DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        Ok(self
            .store
            .get_setting(key)?
            .and_then(|json| serde_json::from_str(&json).ok()))
    }

    fn save_json_setting<T: serde::Serialize>(&mut self, key: &str, value: &T) -> Result<()> {
        self.store
            .save_setting(key, &serde_json::to_string(value)?)?;
        Ok(())
    }
}
