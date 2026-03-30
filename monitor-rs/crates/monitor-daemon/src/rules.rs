use anyhow::Result;
use monitor_core::db::Database;
use monitor_core::models::ProcessRule;
use std::sync::{Arc, Mutex};

/// Rule engine for matching window focus events against user-defined
/// and learned rules.
pub struct RuleEngine {
    db: Arc<Mutex<Database>>,
    cache: Vec<ProcessRule>,
}

impl RuleEngine {
    pub fn new(db: Arc<Mutex<Database>>) -> Result<Self> {
        let cache = db
            .lock()
            .map_err(|e| anyhow::anyhow!("lock: {e}"))?
            .list_rules(true)?;
        Ok(Self { db, cache })
    }

    /// Find the best matching rule for the given app_id and optional title.
    /// Priority: explicit (non-learned) rules first, then learned by confidence.
    pub fn match_process(&self, app_id: &str, title: Option<&str>) -> Option<&ProcessRule> {
        let mut best_explicit: Option<&ProcessRule> = None;
        let mut best_learned: Option<&ProcessRule> = None;

        for rule in &self.cache {
            if !rule.enabled || !rule.matches(app_id, title) {
                continue;
            }
            if rule.learned {
                if best_learned
                    .map(|b| rule.confidence > b.confidence)
                    .unwrap_or(true)
                {
                    best_learned = Some(rule);
                }
            } else {
                best_explicit = Some(rule);
                break; // First explicit match wins
            }
        }

        best_explicit.or(best_learned)
    }

    /// Add a new explicit rule.
    pub fn add_rule(&mut self, rule: ProcessRule) -> Result<()> {
        self.db
            .lock()
            .map_err(|e| anyhow::anyhow!("lock: {e}"))?
            .insert_rule(&rule)?;
        self.refresh_cache()?;
        Ok(())
    }

    /// Delete a rule by ID.
    pub fn delete_rule(&mut self, id: &str) -> Result<bool> {
        let deleted = self
            .db
            .lock()
            .map_err(|e| anyhow::anyhow!("lock: {e}"))?
            .delete_rule(id)?;
        if deleted {
            self.refresh_cache()?;
        }
        Ok(deleted)
    }

    /// Get all rules.
    pub fn list_rules(&self, enabled_only: bool) -> Result<Vec<ProcessRule>> {
        self.db
            .lock()
            .map_err(|e| anyhow::anyhow!("lock: {e}"))?
            .list_rules(enabled_only)
    }

    fn refresh_cache(&mut self) -> Result<()> {
        self.cache = self
            .db
            .lock()
            .map_err(|e| anyhow::anyhow!("lock: {e}"))?
            .list_rules(true)?;
        Ok(())
    }
}
