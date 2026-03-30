use anyhow::Result;
use chrono::Utc;
use monitor_core::config::Config;
use monitor_core::db::Database;
use monitor_core::models::{Entry, ProcessRule};
use monitor_proto::proto::monitor_server::Monitor;
use monitor_proto::proto::*;
use std::sync::{Arc, Mutex};
use tonic::{Request, Response, Status};
use uuid::Uuid;

use crate::inference::InferenceEngine;
use crate::rules::RuleEngine;
use crate::wayland::WaylandState;

pub struct MonitorServiceImpl {
    db: Arc<Mutex<Database>>,
    rules: Arc<Mutex<RuleEngine>>,
    inference: Arc<Mutex<InferenceEngine>>,
    wayland_state: Arc<Mutex<WaylandState>>,
    config: Config,
    start_time: chrono::DateTime<Utc>,
}

impl MonitorServiceImpl {
    pub fn new(
        db: Arc<Mutex<Database>>,
        rules: Arc<Mutex<RuleEngine>>,
        inference: Arc<Mutex<InferenceEngine>>,
        wayland_state: Arc<Mutex<WaylandState>>,
        config: Config,
    ) -> Self {
        Self {
            db,
            rules,
            inference,
            wayland_state,
            config,
            start_time: Utc::now(),
        }
    }

    fn db(&self) -> Result<std::sync::MutexGuard<Database>, Status> {
        self.db
            .lock()
            .map_err(|e| Status::internal(format!("db lock: {e}")))
    }
}

fn entry_to_proto(e: &Entry) -> monitor_proto::proto::Entry {
    monitor_proto::proto::Entry {
        id: e.id.to_string(),
        start_time: e.start_time.to_rfc3339(),
        end_time: e.end_time.map(|t| t.to_rfc3339()),
        task_name: e.task_name.clone(),
        project: e.project.clone(),
        category: e.category.clone(),
        tags: e.tags.clone(),
        notes: e.notes.clone(),
        app_id: e.app_id.clone(),
        window_title: e.window_title.clone(),
        idle_seconds: e.idle_seconds,
        manual_entry: e.manual_entry,
        auto_tracked: e.auto_tracked,
        rule_id: e.rule_id.clone(),
        duration_seconds: e.duration_seconds(),
        created_at: e.created_at.to_rfc3339(),
        updated_at: e.updated_at.to_rfc3339(),
    }
}

fn rule_to_proto(r: &ProcessRule) -> Rule {
    Rule {
        id: r.id.clone(),
        pattern: r.pattern.clone(),
        title_pattern: r.title_pattern.clone(),
        task_name: r.task_name.clone(),
        project: r.project.clone(),
        category: r.category.clone(),
        tags: r.tags.clone(),
        enabled: r.enabled,
        learned: r.learned,
        confidence: r.confidence,
        match_count: r.match_count,
        created_at: r.created_at.to_rfc3339(),
    }
}

#[tonic::async_trait]
impl Monitor for MonitorServiceImpl {
    async fn ping(&self, _req: Request<PingRequest>) -> Result<Response<PingResponse>, Status> {
        Ok(Response::new(PingResponse {
            timestamp: Utc::now().to_rfc3339(),
        }))
    }

    async fn start(
        &self,
        req: Request<StartRequest>,
    ) -> Result<Response<EntryResponse>, Status> {
        let r = req.into_inner();
        let db = self.db()?;

        // Stop any current entry first
        if let Ok(Some(mut current)) = db.get_current_entry() {
            current.end_time = Some(Utc::now());
            current.updated_at = Utc::now();
            db.update_entry(&current)
                .map_err(|e| Status::internal(e.to_string()))?;
        }

        let now = Utc::now();
        let entry = Entry {
            id: Uuid::new_v4(),
            start_time: now,
            end_time: None,
            task_name: r.task_name,
            project: r.project,
            category: r.category,
            tags: r.tags,
            notes: None,
            app_id: self
                .wayland_state
                .lock()
                .ok()
                .and_then(|s| s.current_app_id.clone()),
            window_title: self
                .wayland_state
                .lock()
                .ok()
                .and_then(|s| s.current_title.clone()),
            idle_seconds: 0,
            manual_entry: false,
            auto_tracked: false,
            rule_id: None,
            created_at: now,
            updated_at: now,
        };
        db.insert_entry(&entry)
            .map_err(|e| Status::internal(e.to_string()))?;

        Ok(Response::new(EntryResponse {
            entry: Some(entry_to_proto(&entry)),
        }))
    }

    async fn stop(
        &self,
        req: Request<StopRequest>,
    ) -> Result<Response<EntryResponse>, Status> {
        let r = req.into_inner();
        let db = self.db()?;

        let mut entry = db
            .get_current_entry()
            .map_err(|e| Status::internal(e.to_string()))?
            .ok_or_else(|| Status::not_found("No active entry"))?;

        entry.end_time = Some(Utc::now());
        entry.updated_at = Utc::now();
        if let Some(notes) = r.notes {
            entry.notes = Some(notes);
        }

        db.update_entry(&entry)
            .map_err(|e| Status::internal(e.to_string()))?;

        Ok(Response::new(EntryResponse {
            entry: Some(entry_to_proto(&entry)),
        }))
    }

    async fn switch(
        &self,
        req: Request<SwitchRequest>,
    ) -> Result<Response<SwitchResponse>, Status> {
        let r = req.into_inner();
        let db = self.db()?;
        let now = Utc::now();

        // Stop current
        let stopped = if let Ok(Some(mut current)) = db.get_current_entry() {
            current.end_time = Some(now);
            current.updated_at = now;
            db.update_entry(&current)
                .map_err(|e| Status::internal(e.to_string()))?;
            Some(entry_to_proto(&current))
        } else {
            None
        };

        // Start new
        let entry = Entry {
            id: Uuid::new_v4(),
            start_time: now,
            end_time: None,
            task_name: r.task_name,
            project: r.project,
            category: r.category,
            tags: r.tags,
            notes: None,
            app_id: self
                .wayland_state
                .lock()
                .ok()
                .and_then(|s| s.current_app_id.clone()),
            window_title: self
                .wayland_state
                .lock()
                .ok()
                .and_then(|s| s.current_title.clone()),
            idle_seconds: 0,
            manual_entry: false,
            auto_tracked: false,
            rule_id: None,
            created_at: now,
            updated_at: now,
        };
        db.insert_entry(&entry)
            .map_err(|e| Status::internal(e.to_string()))?;

        Ok(Response::new(SwitchResponse {
            stopped,
            started: Some(entry_to_proto(&entry)),
        }))
    }

    async fn status(
        &self,
        _req: Request<StatusRequest>,
    ) -> Result<Response<StatusResponse>, Status> {
        let db = self.db()?;

        let current = db
            .get_current_entry()
            .map_err(|e| Status::internal(e.to_string()))?;

        let wayland = self.wayland_state.lock().ok();
        let uptime = Utc::now() - self.start_time;
        let events_count = db.window_events_count().unwrap_or(0);
        let rules_count = self
            .rules
            .lock()
            .ok()
            .and_then(|r| r.list_rules(true).ok())
            .map(|r| r.len() as i64)
            .unwrap_or(0);

        Ok(Response::new(StatusResponse {
            tracking: current.is_some(),
            current_entry: current.as_ref().map(entry_to_proto),
            daemon_info: Some(DaemonInfo {
                pid: std::process::id() as i64,
                uptime: format_duration(uptime),
                wayland_connected: wayland.as_ref().map(|w| w.connected).unwrap_or(false),
                current_app_id: wayland.as_ref().and_then(|w| w.current_app_id.clone()),
                current_window_title: wayland.as_ref().and_then(|w| w.current_title.clone()),
                window_events_count: events_count,
                rules_count,
            }),
        }))
    }

    async fn cancel(
        &self,
        _req: Request<CancelRequest>,
    ) -> Result<Response<CancelResponse>, Status> {
        let db = self.db()?;

        let was_tracking = if let Ok(Some(current)) = db.get_current_entry() {
            db.delete_entry(&current.id)
                .map_err(|e| Status::internal(e.to_string()))?;
            true
        } else {
            false
        };

        Ok(Response::new(CancelResponse { was_tracking }))
    }

    async fn log(&self, req: Request<LogRequest>) -> Result<Response<LogResponse>, Status> {
        let r = req.into_inner();
        let db = self.db()?;

        let entries = db
            .list_entries(
                if r.limit > 0 { r.limit } else { 20 },
                r.from_date.as_deref(),
                r.to_date.as_deref(),
                r.project.as_deref(),
                r.category.as_deref(),
            )
            .map_err(|e| Status::internal(e.to_string()))?;

        Ok(Response::new(LogResponse {
            entries: entries.iter().map(entry_to_proto).collect(),
        }))
    }

    async fn add_entry(
        &self,
        req: Request<AddEntryRequest>,
    ) -> Result<Response<EntryResponse>, Status> {
        let r = req.into_inner();
        let db = self.db()?;

        let start = chrono::DateTime::parse_from_rfc3339(&r.start_time)
            .map_err(|e| Status::invalid_argument(format!("bad start_time: {e}")))?
            .with_timezone(&Utc);
        let end = chrono::DateTime::parse_from_rfc3339(&r.end_time)
            .map_err(|e| Status::invalid_argument(format!("bad end_time: {e}")))?
            .with_timezone(&Utc);

        let now = Utc::now();
        let entry = Entry {
            id: Uuid::new_v4(),
            start_time: start,
            end_time: Some(end),
            task_name: r.task_name,
            project: r.project,
            category: r.category,
            tags: r.tags,
            notes: r.notes,
            app_id: None,
            window_title: None,
            idle_seconds: 0,
            manual_entry: true,
            auto_tracked: false,
            rule_id: None,
            created_at: now,
            updated_at: now,
        };
        db.insert_entry(&entry)
            .map_err(|e| Status::internal(e.to_string()))?;

        Ok(Response::new(EntryResponse {
            entry: Some(entry_to_proto(&entry)),
        }))
    }

    async fn delete_entry(
        &self,
        req: Request<DeleteEntryRequest>,
    ) -> Result<Response<DeleteResponse>, Status> {
        let r = req.into_inner();
        let db = self.db()?;

        let id = Uuid::parse_str(&r.id)
            .map_err(|e| Status::invalid_argument(format!("bad uuid: {e}")))?;
        let deleted = db
            .delete_entry(&id)
            .map_err(|e| Status::internal(e.to_string()))?;

        Ok(Response::new(DeleteResponse { deleted }))
    }

    async fn teach(
        &self,
        req: Request<TeachRequest>,
    ) -> Result<Response<TeachResponse>, Status> {
        let r = req.into_inner();

        let mut engine = self
            .inference
            .lock()
            .map_err(|e| Status::internal(format!("lock: {e}")))?;

        let msg = engine
            .record_feedback(r.was_task_switch)
            .map_err(|e| Status::internal(e.to_string()))?;

        Ok(Response::new(TeachResponse {
            recorded: true,
            message: msg,
        }))
    }

    async fn get_suggestion(
        &self,
        _req: Request<SuggestionRequest>,
    ) -> Result<Response<SuggestionResponse>, Status> {
        let wayland = self
            .wayland_state
            .lock()
            .map_err(|e| Status::internal(format!("lock: {e}")))?;

        let current_app = wayland.current_app_id.clone().unwrap_or_default();

        let rules = self
            .rules
            .lock()
            .map_err(|e| Status::internal(format!("lock: {e}")))?;
        let matched = rules.match_process(&current_app, wayland.current_title.as_deref());

        Ok(Response::new(SuggestionResponse {
            suggested_task: matched.map(|r| r.task_name.clone()),
            suggested_project: matched.and_then(|r| r.project.clone()),
            confidence: matched.map(|r| r.confidence).unwrap_or(0.0),
            current_app_id: current_app,
        }))
    }

    async fn list_rules(
        &self,
        req: Request<ListRulesRequest>,
    ) -> Result<Response<ListRulesResponse>, Status> {
        let r = req.into_inner();
        let rules = self
            .rules
            .lock()
            .map_err(|e| Status::internal(format!("lock: {e}")))?;
        let list = rules
            .list_rules(r.enabled_only)
            .map_err(|e| Status::internal(e.to_string()))?;

        Ok(Response::new(ListRulesResponse {
            rules: list.iter().map(rule_to_proto).collect(),
        }))
    }

    async fn add_rule(
        &self,
        req: Request<AddRuleRequest>,
    ) -> Result<Response<RuleResponse>, Status> {
        let r = req.into_inner();
        let rule = ProcessRule {
            id: Uuid::new_v4().to_string(),
            pattern: r.pattern,
            title_pattern: r.title_pattern,
            task_name: r.task_name,
            project: r.project,
            category: r.category,
            tags: r.tags,
            enabled: true,
            learned: false,
            confidence: 1.0,
            match_count: 0,
            created_at: Utc::now(),
        };

        self.rules
            .lock()
            .map_err(|e| Status::internal(format!("lock: {e}")))?
            .add_rule(rule.clone())
            .map_err(|e| Status::internal(e.to_string()))?;

        Ok(Response::new(RuleResponse {
            rule: Some(rule_to_proto(&rule)),
        }))
    }

    async fn delete_rule(
        &self,
        req: Request<DeleteRuleRequest>,
    ) -> Result<Response<DeleteResponse>, Status> {
        let r = req.into_inner();
        let deleted = self
            .rules
            .lock()
            .map_err(|e| Status::internal(format!("lock: {e}")))?
            .delete_rule(&r.id)
            .map_err(|e| Status::internal(e.to_string()))?;

        Ok(Response::new(DeleteResponse { deleted }))
    }

    async fn summary(
        &self,
        req: Request<SummaryRequest>,
    ) -> Result<Response<SummaryResponse>, Status> {
        let r = req.into_inner();
        let db = self.db()?;

        let data = db
            .summary(
                r.from_date.as_deref(),
                r.to_date.as_deref(),
                r.project.as_deref(),
            )
            .map_err(|e| Status::internal(e.to_string()))?;

        Ok(Response::new(SummaryResponse {
            total_seconds: data.total_seconds,
            active_seconds: data.active_seconds,
            idle_seconds: data.idle_seconds,
            entry_count: data.entry_count,
            by_task: data
                .by_task
                .into_iter()
                .map(|(name, (secs, count))| TaskSummary {
                    task_name: name,
                    total_seconds: secs,
                    entry_count: count,
                })
                .collect(),
            by_project: data
                .by_project
                .into_iter()
                .map(|(name, (secs, count))| ProjectSummary {
                    project: name,
                    total_seconds: secs,
                    entry_count: count,
                })
                .collect(),
        }))
    }

    async fn shutdown(
        &self,
        _req: Request<ShutdownRequest>,
    ) -> Result<Response<ShutdownResponse>, Status> {
        // Signal shutdown - in production this would send a signal to the main loop
        tracing::info!("Shutdown requested via gRPC");
        Ok(Response::new(ShutdownResponse {
            shutting_down: true,
        }))
    }

    async fn reload(
        &self,
        _req: Request<ReloadRequest>,
    ) -> Result<Response<ReloadResponse>, Status> {
        // Reload config - placeholder
        Ok(Response::new(ReloadResponse {
            reloaded: true,
            error: None,
        }))
    }
}

fn format_duration(d: chrono::Duration) -> String {
    let total_secs = d.num_seconds();
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let secs = total_secs % 60;
    format!("{hours}h {mins}m {secs}s")
}
