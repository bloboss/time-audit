use anyhow::{bail, Context, Result};
use chrono::Utc;
use monitor_core::db::Database;
use monitor_core::models::WindowEvent;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tracing::{debug, info, warn};
use wayland_client::protocol::wl_registry;
use wayland_client::Proxy;
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle};
use wayland_protocols_wlr::foreign_toplevel::v1::client::{
    zwlr_foreign_toplevel_handle_v1::{self, ZwlrForeignToplevelHandleV1},
    zwlr_foreign_toplevel_manager_v1::{self, ZwlrForeignToplevelManagerV1},
};

use crate::inference::InferenceEngine;
use crate::rules::RuleEngine;

/// Shared Wayland state visible to the gRPC server.
#[derive(Debug, Default, Clone)]
pub struct WaylandState {
    pub connected: bool,
    pub current_app_id: Option<String>,
    pub current_title: Option<String>,
}

/// Per-toplevel tracked info.
#[derive(Debug, Clone, Default)]
struct ToplevelInfo {
    app_id: String,
    title: String,
    activated: bool,
}

/// Internal state for the Wayland event dispatch.
struct AppState {
    toplevels: HashMap<u32, ToplevelInfo>,
    shared_state: Arc<Mutex<WaylandState>>,
    db: Arc<Mutex<Database>>,
    rules: Arc<Mutex<RuleEngine>>,
    inference: Arc<Mutex<InferenceEngine>>,
    manager_bound: bool,
    last_event_id: Option<i64>,
    last_focus_time: Option<chrono::DateTime<Utc>>,
}

impl AppState {
    fn on_focus_change(&mut self, new_app_id: &str, new_title: &str) {
        let now = Utc::now();

        // Update duration of previous window event
        if let (Some(event_id), Some(focus_time)) = (self.last_event_id, self.last_focus_time) {
            let duration_ms = (now - focus_time).num_milliseconds();
            if let Ok(db) = self.db.lock() {
                let _ = db.update_window_event_duration(event_id, duration_ms);
            }
        }

        // Get current task ID for the window event
        let task_id = self
            .db
            .lock()
            .ok()
            .and_then(|db| db.get_current_entry().ok().flatten())
            .map(|e| e.id);

        // Insert new window event
        let event = WindowEvent {
            id: 0,
            timestamp: now,
            app_id: new_app_id.to_string(),
            window_title: Some(new_title.to_string()),
            duration_ms: None,
            task_id,
        };
        let event_id = self
            .db
            .lock()
            .ok()
            .and_then(|db| db.insert_window_event(&event).ok());

        self.last_event_id = event_id;
        self.last_focus_time = Some(now);

        // Update shared state
        if let Ok(mut state) = self.shared_state.lock() {
            state.current_app_id = Some(new_app_id.to_string());
            state.current_title = Some(new_title.to_string());
        }

        // Run inference
        if let Ok(mut engine) = self.inference.lock() {
            let verdict = engine.on_focus_change(new_app_id, Some(new_title));
            debug!(app_id = new_app_id, title = new_title, ?verdict, "Focus change verdict");
        }

        // Check rules
        if let Ok(rules) = self.rules.lock() {
            if let Some(rule) = rules.match_process(new_app_id, Some(new_title)) {
                debug!(
                    rule_id = rule.id,
                    task = rule.task_name,
                    "Rule matched for {}",
                    new_app_id
                );
            }
        }

        info!(app_id = new_app_id, title = new_title, "Window focus changed");
    }
}

/// Dispatch for wl_registry - bind the foreign toplevel manager.
impl Dispatch<wl_registry::WlRegistry, ()> for AppState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            if interface == "zwlr_foreign_toplevel_manager_v1" {
                info!(version, "Found foreign toplevel manager");
                registry.bind::<ZwlrForeignToplevelManagerV1, _, Self>(name, version.min(3), qh, ());
                state.manager_bound = true;
            }
        }
    }
}

/// Dispatch for the foreign toplevel manager.
impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for AppState {
    fn event(
        _state: &mut Self,
        _manager: &ZwlrForeignToplevelManagerV1,
        event: zwlr_foreign_toplevel_manager_v1::Event,
        _: &(),
        _: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_foreign_toplevel_manager_v1::Event::Finished => {
                warn!("Foreign toplevel manager finished");
            }
            _ => {}
        }
    }
}

/// Dispatch for individual toplevel handles.
impl Dispatch<ZwlrForeignToplevelHandleV1, ()> for AppState {
    fn event(
        state: &mut Self,
        handle: &ZwlrForeignToplevelHandleV1,
        event: zwlr_foreign_toplevel_handle_v1::Event,
        _: &(),
        _: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let id = handle.id().protocol_id();
        let info = state.toplevels.entry(id).or_default();

        match event {
            zwlr_foreign_toplevel_handle_v1::Event::Title { title } => {
                info.title = title;
            }
            zwlr_foreign_toplevel_handle_v1::Event::AppId { app_id } => {
                info.app_id = app_id;
            }
            zwlr_foreign_toplevel_handle_v1::Event::State { state: raw_state } => {
                // State is a Vec<u8> encoding a list of u32 state values.
                // Activated = 2 in the wlr protocol.
                let was_activated = info.activated;
                info.activated = raw_state
                    .chunks_exact(4)
                    .any(|chunk| {
                        u32::from_ne_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])
                            == zwlr_foreign_toplevel_handle_v1::State::Activated as u32
                    });

                if info.activated && !was_activated {
                    let app_id = info.app_id.clone();
                    let title = info.title.clone();
                    state.on_focus_change(&app_id, &title);
                }
            }
            zwlr_foreign_toplevel_handle_v1::Event::Closed => {
                debug!(id, "Toplevel closed");
                state.toplevels.remove(&id);
            }
            zwlr_foreign_toplevel_handle_v1::Event::Done => {
                // Batch event complete - state is now consistent for this toplevel.
            }
            _ => {}
        }
    }
}

/// Run the Wayland monitor loop. This blocks the calling thread.
pub fn run_wayland_monitor(
    shared_state: Arc<Mutex<WaylandState>>,
    db: Arc<Mutex<Database>>,
    rules: Arc<Mutex<RuleEngine>>,
    inference: Arc<Mutex<InferenceEngine>>,
) -> Result<()> {
    let conn = Connection::connect_to_env().context(
        "Failed to connect to Wayland display. Is a Wayland compositor running?",
    )?;

    let display = conn.display();

    let mut event_queue: EventQueue<AppState> = conn.new_event_queue();
    let qh = event_queue.handle();

    let mut app_state = AppState {
        toplevels: HashMap::new(),
        shared_state: shared_state.clone(),
        db,
        rules,
        inference,
        manager_bound: false,
        last_event_id: None,
        last_focus_time: None,
    };

    // Get the registry and do initial roundtrip
    display.get_registry(&qh, ());
    event_queue
        .roundtrip(&mut app_state)
        .context("Initial Wayland roundtrip failed")?;

    if !app_state.manager_bound {
        bail!(
            "Compositor does not support wlr-foreign-toplevel-management-v1. \
             This daemon requires a wlroots-based compositor (Sway, Hyprland, etc.)"
        );
    }

    // Mark as connected
    if let Ok(mut state) = shared_state.lock() {
        state.connected = true;
    }
    info!("Wayland monitor connected and listening for window events");

    // Event loop
    loop {
        event_queue
            .blocking_dispatch(&mut app_state)
            .context("Wayland dispatch error")?;
    }
}
