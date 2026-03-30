use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;
use uuid::Uuid;

use crate::models::{Entry, ProcessRule, TaskBoundary, WindowEvent};

pub struct Database {
    conn: Connection,
}

impl Database {
    /// Open (or create) the database at the given path and run migrations.
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)
            .with_context(|| format!("opening database at {}", path.display()))?;

        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")?;

        let db = Self { conn };
        db.migrate()?;
        Ok(db)
    }

    /// Open an in-memory database (for testing).
    pub fn open_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch("PRAGMA foreign_keys=ON;")?;
        let db = Self { conn };
        db.migrate()?;
        Ok(db)
    }

    fn migrate(&self) -> Result<()> {
        self.conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS entries (
                id TEXT PRIMARY KEY,
                start_time TEXT NOT NULL,
                end_time TEXT,
                task_name TEXT NOT NULL,
                project TEXT,
                category TEXT,
                tags TEXT NOT NULL DEFAULT '',
                notes TEXT,
                app_id TEXT,
                window_title TEXT,
                idle_seconds INTEGER NOT NULL DEFAULT 0,
                manual_entry BOOLEAN NOT NULL DEFAULT 0,
                auto_tracked BOOLEAN NOT NULL DEFAULT 0,
                rule_id TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS projects (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                description TEXT,
                client TEXT,
                hourly_rate REAL,
                budget_hours REAL,
                active BOOLEAN NOT NULL DEFAULT 1,
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS categories (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                color TEXT,
                parent_category TEXT,
                billable BOOLEAN NOT NULL DEFAULT 1
            );

            CREATE TABLE IF NOT EXISTS rules (
                id TEXT PRIMARY KEY,
                pattern TEXT NOT NULL,
                title_pattern TEXT,
                task_name TEXT NOT NULL,
                project TEXT,
                category TEXT,
                tags TEXT NOT NULL DEFAULT '',
                enabled BOOLEAN NOT NULL DEFAULT 1,
                learned BOOLEAN NOT NULL DEFAULT 0,
                confidence REAL NOT NULL DEFAULT 1.0,
                match_count INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS window_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                timestamp TEXT NOT NULL,
                app_id TEXT NOT NULL,
                window_title TEXT,
                duration_ms INTEGER,
                task_id TEXT REFERENCES entries(id)
            );

            CREATE TABLE IF NOT EXISTS window_cooccurrence (
                app_id_a TEXT NOT NULL,
                title_pattern_a TEXT NOT NULL DEFAULT '',
                app_id_b TEXT NOT NULL,
                title_pattern_b TEXT NOT NULL DEFAULT '',
                count INTEGER NOT NULL DEFAULT 1,
                last_seen TEXT NOT NULL,
                PRIMARY KEY (app_id_a, title_pattern_a, app_id_b, title_pattern_b)
            );

            CREATE TABLE IF NOT EXISTS task_boundaries (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                timestamp TEXT NOT NULL,
                from_app_id TEXT,
                to_app_id TEXT,
                was_task_switch BOOLEAN NOT NULL,
                created_at TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_entries_start ON entries(start_time);
            CREATE INDEX IF NOT EXISTS idx_entries_project ON entries(project);
            CREATE INDEX IF NOT EXISTS idx_window_events_ts ON window_events(timestamp);
            CREATE INDEX IF NOT EXISTS idx_window_events_app ON window_events(app_id);
            ",
        )?;
        Ok(())
    }

    // === Entry CRUD ===

    pub fn insert_entry(&self, entry: &Entry) -> Result<()> {
        self.conn.execute(
            "INSERT INTO entries (id, start_time, end_time, task_name, project, category,
             tags, notes, app_id, window_title, idle_seconds, manual_entry, auto_tracked,
             rule_id, created_at, updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
            params![
                entry.id.to_string(),
                entry.start_time.to_rfc3339(),
                entry.end_time.map(|t| t.to_rfc3339()),
                entry.task_name,
                entry.project,
                entry.category,
                entry.tags.join(","),
                entry.notes,
                entry.app_id,
                entry.window_title,
                entry.idle_seconds,
                entry.manual_entry,
                entry.auto_tracked,
                entry.rule_id,
                entry.created_at.to_rfc3339(),
                entry.updated_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn update_entry(&self, entry: &Entry) -> Result<()> {
        self.conn.execute(
            "UPDATE entries SET end_time=?1, task_name=?2, project=?3, category=?4,
             tags=?5, notes=?6, app_id=?7, window_title=?8, idle_seconds=?9,
             auto_tracked=?10, rule_id=?11, updated_at=?12
             WHERE id=?13",
            params![
                entry.end_time.map(|t| t.to_rfc3339()),
                entry.task_name,
                entry.project,
                entry.category,
                entry.tags.join(","),
                entry.notes,
                entry.app_id,
                entry.window_title,
                entry.idle_seconds,
                entry.auto_tracked,
                entry.rule_id,
                Utc::now().to_rfc3339(),
                entry.id.to_string(),
            ],
        )?;
        Ok(())
    }

    pub fn get_entry(&self, id: &Uuid) -> Result<Option<Entry>> {
        self.conn
            .query_row(
                "SELECT * FROM entries WHERE id=?1",
                params![id.to_string()],
                |row| Ok(row_to_entry(row)),
            )
            .optional()?
            .transpose()
    }

    pub fn get_current_entry(&self) -> Result<Option<Entry>> {
        self.conn
            .query_row(
                "SELECT * FROM entries WHERE end_time IS NULL ORDER BY start_time DESC LIMIT 1",
                [],
                |row| Ok(row_to_entry(row)),
            )
            .optional()?
            .transpose()
    }

    pub fn delete_entry(&self, id: &Uuid) -> Result<bool> {
        let rows = self
            .conn
            .execute("DELETE FROM entries WHERE id=?1", params![id.to_string()])?;
        Ok(rows > 0)
    }

    pub fn list_entries(
        &self,
        limit: i32,
        from: Option<&str>,
        to: Option<&str>,
        project: Option<&str>,
        category: Option<&str>,
    ) -> Result<Vec<Entry>> {
        let mut sql = String::from("SELECT * FROM entries WHERE 1=1");
        let mut param_values: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();

        if let Some(f) = from {
            sql.push_str(" AND start_time >= ?");
            param_values.push(Box::new(f.to_string()));
        }
        if let Some(t) = to {
            sql.push_str(" AND start_time <= ?");
            param_values.push(Box::new(t.to_string()));
        }
        if let Some(p) = project {
            sql.push_str(" AND project = ?");
            param_values.push(Box::new(p.to_string()));
        }
        if let Some(c) = category {
            sql.push_str(" AND category = ?");
            param_values.push(Box::new(c.to_string()));
        }

        sql.push_str(" ORDER BY start_time DESC LIMIT ?");
        param_values.push(Box::new(limit));

        let params_ref: Vec<&dyn rusqlite::types::ToSql> = param_values.iter().map(|p| p.as_ref()).collect();

        let mut stmt = self.conn.prepare(&sql)?;
        let entries = stmt
            .query_map(params_ref.as_slice(), |row| Ok(row_to_entry(row)))?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .collect::<Result<Vec<_>, _>>()?;
        Ok(entries)
    }

    // === Rules ===

    pub fn insert_rule(&self, rule: &ProcessRule) -> Result<()> {
        self.conn.execute(
            "INSERT INTO rules (id, pattern, title_pattern, task_name, project, category,
             tags, enabled, learned, confidence, match_count, created_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
            params![
                rule.id,
                rule.pattern,
                rule.title_pattern,
                rule.task_name,
                rule.project,
                rule.category,
                rule.tags.join(","),
                rule.enabled,
                rule.learned,
                rule.confidence,
                rule.match_count,
                rule.created_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn list_rules(&self, enabled_only: bool) -> Result<Vec<ProcessRule>> {
        let sql = if enabled_only {
            "SELECT * FROM rules WHERE enabled=1 ORDER BY learned ASC, confidence DESC"
        } else {
            "SELECT * FROM rules ORDER BY learned ASC, confidence DESC"
        };
        let mut stmt = self.conn.prepare(sql)?;
        let rules = stmt
            .query_map([], |row| Ok(row_to_rule(row)))?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rules)
    }

    pub fn delete_rule(&self, id: &str) -> Result<bool> {
        let rows = self
            .conn
            .execute("DELETE FROM rules WHERE id=?1", params![id])?;
        Ok(rows > 0)
    }

    pub fn increment_rule_match(&self, id: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE rules SET match_count = match_count + 1 WHERE id=?1",
            params![id],
        )?;
        Ok(())
    }

    // === Window events ===

    pub fn insert_window_event(&self, event: &WindowEvent) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO window_events (timestamp, app_id, window_title, duration_ms, task_id)
             VALUES (?1,?2,?3,?4,?5)",
            params![
                event.timestamp.to_rfc3339(),
                event.app_id,
                event.window_title,
                event.duration_ms,
                event.task_id.map(|id| id.to_string()),
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn update_window_event_duration(&self, id: i64, duration_ms: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE window_events SET duration_ms=?1 WHERE id=?2",
            params![duration_ms, id],
        )?;
        Ok(())
    }

    pub fn get_recent_window_events(&self, limit: i32) -> Result<Vec<WindowEvent>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, timestamp, app_id, window_title, duration_ms, task_id
             FROM window_events ORDER BY timestamp DESC LIMIT ?1",
        )?;
        let events = stmt
            .query_map(params![limit], |row| {
                Ok(WindowEvent {
                    id: row.get(0)?,
                    timestamp: parse_dt(&row.get::<_, String>(1)?),
                    app_id: row.get(2)?,
                    window_title: row.get(3)?,
                    duration_ms: row.get(4)?,
                    task_id: row
                        .get::<_, Option<String>>(5)?
                        .and_then(|s| Uuid::parse_str(&s).ok()),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(events)
    }

    pub fn window_events_count(&self) -> Result<i64> {
        let count: i64 =
            self.conn
                .query_row("SELECT COUNT(*) FROM window_events", [], |row| row.get(0))?;
        Ok(count)
    }

    // === Co-occurrence ===

    pub fn upsert_cooccurrence(
        &self,
        app_a: &str,
        title_a: &str,
        app_b: &str,
        title_b: &str,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO window_cooccurrence (app_id_a, title_pattern_a, app_id_b, title_pattern_b, count, last_seen)
             VALUES (?1,?2,?3,?4,1,?5)
             ON CONFLICT(app_id_a, title_pattern_a, app_id_b, title_pattern_b)
             DO UPDATE SET count=count+1, last_seen=?5",
            params![app_a, title_a, app_b, title_b, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn get_cooccurrence(&self, app_a: &str, app_b: &str) -> Result<i64> {
        let count: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(SUM(count), 0) FROM window_cooccurrence
                 WHERE (app_id_a=?1 AND app_id_b=?2) OR (app_id_a=?2 AND app_id_b=?1)",
                params![app_a, app_b],
                |row| row.get(0),
            )?;
        Ok(count)
    }

    pub fn get_total_cooccurrence_for(&self, app_id: &str) -> Result<i64> {
        let count: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(SUM(count), 0) FROM window_cooccurrence
                 WHERE app_id_a=?1 OR app_id_b=?1",
                params![app_id],
                |row| row.get(0),
            )?;
        Ok(count)
    }

    // === Task boundaries ===

    pub fn insert_task_boundary(&self, boundary: &TaskBoundary) -> Result<()> {
        self.conn.execute(
            "INSERT INTO task_boundaries (timestamp, from_app_id, to_app_id, was_task_switch, created_at)
             VALUES (?1,?2,?3,?4,?5)",
            params![
                boundary.timestamp.to_rfc3339(),
                boundary.from_app_id,
                boundary.to_app_id,
                boundary.was_task_switch,
                boundary.created_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn get_last_focus_change(&self) -> Result<Option<(String, String)>> {
        self.conn
            .query_row(
                "SELECT app_id, window_title FROM window_events ORDER BY id DESC LIMIT 1 OFFSET 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    ))
                },
            )
            .optional()
            .map_err(Into::into)
    }

    // === Summary queries ===

    pub fn summary(
        &self,
        from: Option<&str>,
        to: Option<&str>,
        project: Option<&str>,
    ) -> Result<SummaryData> {
        let entries = self.list_entries(10000, from, to, project, None)?;

        let mut total_seconds: i64 = 0;
        let mut idle_seconds: i64 = 0;
        let mut by_task: std::collections::HashMap<String, (i64, i32)> = Default::default();
        let mut by_project: std::collections::HashMap<String, (i64, i32)> = Default::default();

        for entry in &entries {
            let dur = entry.duration_seconds().unwrap_or(0);
            total_seconds += dur;
            idle_seconds += entry.idle_seconds;

            let task_entry = by_task.entry(entry.task_name.clone()).or_default();
            task_entry.0 += dur;
            task_entry.1 += 1;

            if let Some(ref proj) = entry.project {
                let proj_entry = by_project.entry(proj.clone()).or_default();
                proj_entry.0 += dur;
                proj_entry.1 += 1;
            }
        }

        Ok(SummaryData {
            total_seconds,
            active_seconds: total_seconds - idle_seconds,
            idle_seconds,
            entry_count: entries.len() as i32,
            by_task,
            by_project,
        })
    }
}

#[derive(Debug)]
pub struct SummaryData {
    pub total_seconds: i64,
    pub active_seconds: i64,
    pub idle_seconds: i64,
    pub entry_count: i32,
    pub by_task: std::collections::HashMap<String, (i64, i32)>,
    pub by_project: std::collections::HashMap<String, (i64, i32)>,
}

// === Row mappers ===

fn row_to_entry(row: &rusqlite::Row) -> Result<Entry> {
    Ok(Entry {
        id: Uuid::parse_str(&row.get::<_, String>(0)?)?,
        start_time: parse_dt(&row.get::<_, String>(1)?),
        end_time: row.get::<_, Option<String>>(2)?.map(|s| parse_dt(&s)),
        task_name: row.get(3)?,
        project: row.get(4)?,
        category: row.get(5)?,
        tags: parse_tags(&row.get::<_, String>(6)?),
        notes: row.get(7)?,
        app_id: row.get(8)?,
        window_title: row.get(9)?,
        idle_seconds: row.get(10)?,
        manual_entry: row.get(11)?,
        auto_tracked: row.get(12)?,
        rule_id: row.get(13)?,
        created_at: parse_dt(&row.get::<_, String>(14)?),
        updated_at: parse_dt(&row.get::<_, String>(15)?),
    })
}

fn row_to_rule(row: &rusqlite::Row) -> Result<ProcessRule> {
    Ok(ProcessRule {
        id: row.get(0)?,
        pattern: row.get(1)?,
        title_pattern: row.get(2)?,
        task_name: row.get(3)?,
        project: row.get(4)?,
        category: row.get(5)?,
        tags: parse_tags(&row.get::<_, String>(6)?),
        enabled: row.get(7)?,
        learned: row.get(8)?,
        confidence: row.get(9)?,
        match_count: row.get(10)?,
        created_at: parse_dt(&row.get::<_, String>(11)?),
    })
}

fn parse_dt(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s)
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now())
}

fn parse_tags(s: &str) -> Vec<String> {
    s.split(',')
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_create_and_get_entry() {
        let db = Database::open_memory().unwrap();
        let now = Utc::now();
        let entry = Entry {
            id: Uuid::new_v4(),
            start_time: now,
            end_time: None,
            task_name: "test task".into(),
            project: Some("proj".into()),
            category: None,
            tags: vec!["rust".into()],
            notes: None,
            app_id: Some("foot".into()),
            window_title: Some("terminal".into()),
            idle_seconds: 0,
            manual_entry: false,
            auto_tracked: false,
            rule_id: None,
            created_at: now,
            updated_at: now,
        };
        db.insert_entry(&entry).unwrap();

        let fetched = db.get_entry(&entry.id).unwrap().unwrap();
        assert_eq!(fetched.task_name, "test task");
        assert_eq!(fetched.project.as_deref(), Some("proj"));
        assert!(fetched.is_running());
    }

    #[test]
    fn test_current_entry() {
        let db = Database::open_memory().unwrap();
        assert!(db.get_current_entry().unwrap().is_none());

        let now = Utc::now();
        let entry = Entry {
            id: Uuid::new_v4(),
            start_time: now,
            end_time: None,
            task_name: "running".into(),
            project: None,
            category: None,
            tags: vec![],
            notes: None,
            app_id: None,
            window_title: None,
            idle_seconds: 0,
            manual_entry: false,
            auto_tracked: false,
            rule_id: None,
            created_at: now,
            updated_at: now,
        };
        db.insert_entry(&entry).unwrap();

        let current = db.get_current_entry().unwrap().unwrap();
        assert_eq!(current.task_name, "running");
    }

    #[test]
    fn test_rules() {
        let db = Database::open_memory().unwrap();
        let rule = ProcessRule {
            id: "r1".into(),
            pattern: "firefox".into(),
            title_pattern: None,
            task_name: "browsing".into(),
            project: None,
            category: None,
            tags: vec![],
            enabled: true,
            learned: false,
            confidence: 1.0,
            match_count: 0,
            created_at: Utc::now(),
        };
        db.insert_rule(&rule).unwrap();
        let rules = db.list_rules(false).unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].task_name, "browsing");
    }
}
