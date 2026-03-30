use anyhow::Result;
use chrono::Utc;
use monitor_core::db::Database;
use monitor_core::models::TaskBoundary;
use std::sync::{Arc, Mutex};
use tracing::debug;

/// Verdict from the inference engine on a focus change.
#[derive(Debug, Clone)]
pub enum FocusVerdict {
    /// High co-occurrence with recent windows: likely same task.
    SameTask,
    /// Low co-occurrence: likely a real task switch.
    LikelyTaskSwitch {
        suggested_task: Option<String>,
        confidence: f64,
    },
    /// Not enough data to make a determination.
    Unknown,
}

/// Tracks recent window context and computes task-switch likelihood.
pub struct InferenceEngine {
    db: Arc<Mutex<Database>>,
    /// Rolling window of recent (app_id, title) pairs.
    recent_windows: Vec<(String, Option<String>)>,
    /// How many recent windows to keep in context.
    context_size: usize,
    /// Co-occurrence score below which we consider it a task switch.
    switch_threshold: f64,
    /// Last focus change info for the `teach` command.
    last_from: Option<String>,
    last_to: Option<String>,
}

impl InferenceEngine {
    pub fn new(
        db: Arc<Mutex<Database>>,
        context_window_seconds: u64,
        switch_threshold: f64,
    ) -> Self {
        // Convert time window to approximate number of entries
        // (assume ~10s average focus duration).
        let context_size = (context_window_seconds / 10).max(5) as usize;
        Self {
            db,
            recent_windows: Vec::with_capacity(context_size),
            context_size,
            switch_threshold,
            last_from: None,
            last_to: None,
        }
    }

    /// Called on every window focus change. Returns a verdict.
    pub fn on_focus_change(&mut self, app_id: &str, title: Option<&str>) -> FocusVerdict {
        let prev_app = self.recent_windows.last().map(|(a, _)| a.clone());

        // Update co-occurrence: the new window co-occurs with all recent windows
        if let Ok(db) = self.db.lock() {
            for (recent_app, _) in &self.recent_windows {
                if recent_app != app_id {
                    let _ = db.upsert_cooccurrence(recent_app, "", app_id, "");
                }
            }
        }

        // Add to recent window list
        self.recent_windows
            .push((app_id.to_string(), title.map(|t| t.to_string())));
        if self.recent_windows.len() > self.context_size {
            self.recent_windows.remove(0);
        }

        // Store for teach command
        self.last_from = prev_app.clone();
        self.last_to = Some(app_id.to_string());

        // Compute verdict
        let Some(prev) = prev_app else {
            return FocusVerdict::Unknown;
        };

        if prev == app_id {
            return FocusVerdict::SameTask;
        }

        let score = self.compute_similarity(&prev, app_id);
        debug!(from = prev, to = app_id, score, threshold = self.switch_threshold, "Similarity score");

        if score < 0.0 {
            // No data at all
            FocusVerdict::Unknown
        } else if score < self.switch_threshold {
            // Low co-occurrence → likely task switch
            let suggested = self.suggest_task_for(app_id);
            FocusVerdict::LikelyTaskSwitch {
                suggested_task: suggested,
                confidence: 1.0 - score,
            }
        } else {
            FocusVerdict::SameTask
        }
    }

    /// Compute a similarity score [0, 1] between two app_ids based on co-occurrence.
    /// Returns -1.0 if there's no data at all.
    fn compute_similarity(&self, from: &str, to: &str) -> f64 {
        let Ok(db) = self.db.lock() else {
            return -1.0;
        };

        let pair_count = db.get_cooccurrence(from, to).unwrap_or(0);
        let total_from = db.get_total_cooccurrence_for(from).unwrap_or(0);

        if total_from == 0 {
            return -1.0;
        }

        pair_count as f64 / total_from as f64
    }

    /// Look up rules to suggest a task name for the given app_id.
    fn suggest_task_for(&self, _app_id: &str) -> Option<String> {
        // This will be wired up to the rule engine.
        // For now, return None.
        None
    }

    /// Record user feedback: "the last focus change was / was not a task switch."
    pub fn record_feedback(&mut self, was_task_switch: bool) -> Result<String> {
        let from = self.last_from.clone();
        let to = self.last_to.clone();

        let boundary = TaskBoundary {
            id: 0,
            timestamp: Utc::now(),
            from_app_id: from.clone(),
            to_app_id: to.clone(),
            was_task_switch,
            created_at: Utc::now(),
        };

        if let Ok(db) = self.db.lock() {
            db.insert_task_boundary(&boundary)?;

            // If the user says it was NOT a task switch, boost co-occurrence
            if !was_task_switch {
                if let (Some(ref f), Some(ref t)) = (&from, &to) {
                    // Add extra co-occurrence weight for user-confirmed same-task
                    for _ in 0..5 {
                        let _ = db.upsert_cooccurrence(f, "", t, "");
                    }
                }
            }
        }

        let msg = if was_task_switch {
            format!(
                "Recorded: {} -> {} was a task switch",
                from.as_deref().unwrap_or("?"),
                to.as_deref().unwrap_or("?")
            )
        } else {
            format!(
                "Recorded: {} -> {} was same task (boosted co-occurrence)",
                from.as_deref().unwrap_or("?"),
                to.as_deref().unwrap_or("?")
            )
        };
        Ok(msg)
    }
}
