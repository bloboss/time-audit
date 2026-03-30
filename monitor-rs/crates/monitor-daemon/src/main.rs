mod idle;
mod inference;
mod rules;
mod server;
mod wayland;

use anyhow::{Context, Result};
use monitor_core::config::Config;
use monitor_core::db::Database;
use std::sync::{Arc, Mutex};
use tokio::net::UnixListener;
use tokio::signal;
use tracing::{error, info};

#[tokio::main]
async fn main() -> Result<()> {
    let foreground = std::env::args().any(|a| a == "--foreground" || a == "-f");

    // Load config
    let config = Config::load().context("loading config")?;
    config.ensure_dirs()?;

    // Setup logging
    setup_logging(&config.daemon.log_level);

    info!("monitor-daemon starting...");

    // Open database
    let db = Database::open(&config.db_path()).context("opening database")?;
    let db = Arc::new(Mutex::new(db));

    // Initialize components
    let rules_engine = Arc::new(Mutex::new(rules::RuleEngine::new(db.clone())?));
    let inference_engine = Arc::new(Mutex::new(inference::InferenceEngine::new(
        db.clone(),
        config.inference.context_window_seconds,
        config.inference.switch_threshold,
    )));

    // Write PID file
    let pid = std::process::id();
    if let Some(parent) = config.daemon.pid_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&config.daemon.pid_path, pid.to_string())?;
    info!(pid = pid, "PID file written to {}", config.daemon.pid_path.display());

    // Start Wayland monitor in background thread
    let wayland_state = Arc::new(Mutex::new(wayland::WaylandState::default()));
    let wayland_db = db.clone();
    let wayland_rules = rules_engine.clone();
    let wayland_inference = inference_engine.clone();
    let wayland_state_clone = wayland_state.clone();

    let wayland_handle = std::thread::spawn(move || {
        if let Err(e) = wayland::run_wayland_monitor(
            wayland_state_clone,
            wayland_db,
            wayland_rules,
            wayland_inference,
        ) {
            error!("Wayland monitor error: {e:#}");
        }
    });

    // Start gRPC server
    let socket_path = config.daemon.socket_path.clone();
    if socket_path.exists() {
        std::fs::remove_file(&socket_path)?;
    }
    if let Some(parent) = socket_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let uds = UnixListener::bind(&socket_path).context("binding Unix socket")?;
    info!("gRPC server listening on {}", socket_path.display());

    let uds_stream = tokio_stream::wrappers::UnixListenerStream::new(uds);

    let monitor_service = server::MonitorServiceImpl::new(
        db.clone(),
        rules_engine.clone(),
        inference_engine.clone(),
        wayland_state.clone(),
        config.clone(),
    );

    let svc = tonic::transport::Server::builder()
        .add_service(
            monitor_proto::proto::monitor_server::MonitorServer::new(monitor_service),
        );

    // Notify systemd we're ready (if running under systemd)
    #[cfg(target_os = "linux")]
    {
        if let Ok(addr) = std::env::var("NOTIFY_SOCKET") {
            let _ = sd_notify(&addr, "READY=1");
        }
    }

    info!("monitor-daemon ready (foreground={foreground})");

    // Run server until shutdown signal
    let shutdown = async {
        signal::ctrl_c().await.ok();
        info!("Shutdown signal received");
    };

    svc.serve_with_incoming_shutdown(uds_stream, shutdown)
        .await
        .context("gRPC server error")?;

    // Cleanup
    info!("Cleaning up...");
    let _ = std::fs::remove_file(&socket_path);
    let _ = std::fs::remove_file(&config.daemon.pid_path);
    drop(wayland_handle);

    info!("monitor-daemon stopped");
    Ok(())
}

fn setup_logging(level: &str) {
    use tracing_subscriber::EnvFilter;
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(level));

    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(true)
        .init();
}

#[cfg(target_os = "linux")]
fn sd_notify(addr: &str, msg: &str) -> std::io::Result<()> {
    use std::os::unix::net::UnixDatagram;
    let sock = UnixDatagram::unbound()?;
    sock.send_to(msg.as_bytes(), addr)?;
    Ok(())
}
