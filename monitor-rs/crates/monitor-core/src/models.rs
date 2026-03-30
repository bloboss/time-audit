use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub id: Uuid,
    pub start_time: DateTime<Utc>,
    pub end_time: Option<DateTime<Utc>>,
    pub task_name: String,
    pub project: Option<String>,
    pub category: Option<String>,
    pub tags: Vec<String>,
    pub notes: Option<String>,
    pub app_id: Option<String>,
    pub window_title: Option<String>,
    pub idle_seconds: i64,
    pub manual_entry: bool,
    pub auto_tracked: bool,
    pub rule_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Entry {
    pub fn duration_seconds(&self) -> Option<i64> {
        self.end_time
            .map(|end| (end - self.start_time).num_seconds())
    }

    pub fn active_duration_seconds(&self) -> Option<i64> {
        self.duration_seconds()
            .map(|d| (d - self.idle_seconds).max(0))
    }

    pub fn is_running(&self) -> bool {
        self.end_time.is_none()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub client: Option<String>,
    pub hourly_rate: Option<f64>,
    pub budget_hours: Option<f64>,
    pub active: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Category {
    pub id: String,
    pub name: String,
    pub color: Option<String>,
    pub parent_category: Option<String>,
    pub billable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessRule {
    pub id: String,
    pub pattern: String,
    pub title_pattern: Option<String>,
    pub task_name: String,
    pub project: Option<String>,
    pub category: Option<String>,
    pub tags: Vec<String>,
    pub enabled: bool,
    pub learned: bool,
    pub confidence: f64,
    pub match_count: i64,
    pub created_at: DateTime<Utc>,
}

impl ProcessRule {
    pub fn matches(&self, app_id: &str, title: Option<&str>) -> bool {
        let app_match = regex::Regex::new(&self.pattern)
            .map(|re| re.is_match(app_id))
            .unwrap_or(false);

        if !app_match {
            return false;
        }

        if let Some(title_pat) = &self.title_pattern {
            if let Some(title) = title {
                regex::Regex::new(title_pat)
                    .map(|re| re.is_match(title))
                    .unwrap_or(false)
            } else {
                false
            }
        } else {
            true
        }
    }
}

/// A raw window focus event recorded by the Wayland monitor.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowEvent {
    pub id: i64,
    pub timestamp: DateTime<Utc>,
    pub app_id: String,
    pub window_title: Option<String>,
    pub duration_ms: Option<i64>,
    pub task_id: Option<Uuid>,
}

/// A record of co-occurrence between two windows within the same task.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowCooccurrence {
    pub app_id_a: String,
    pub title_pattern_a: Option<String>,
    pub app_id_b: String,
    pub title_pattern_b: Option<String>,
    pub count: i64,
    pub last_seen: DateTime<Utc>,
}

/// A user-confirmed task boundary (was this focus change a task switch?).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskBoundary {
    pub id: i64,
    pub timestamp: DateTime<Utc>,
    pub from_app_id: Option<String>,
    pub to_app_id: Option<String>,
    pub was_task_switch: bool,
    pub created_at: DateTime<Utc>,
}
