use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub general: GeneralConfig,
    #[serde(default)]
    pub wayland: WaylandConfig,
    #[serde(default)]
    pub idle: IdleConfig,
    #[serde(default)]
    pub inference: InferenceConfig,
    #[serde(default)]
    pub daemon: DaemonConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeneralConfig {
    #[serde(default = "default_data_dir")]
    pub data_dir: PathBuf,
    #[serde(default = "default_timezone")]
    pub timezone: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaylandConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IdleConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_idle_threshold")]
    pub threshold_seconds: u64,
    #[serde(default = "default_idle_action")]
    pub action: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InferenceConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_context_window")]
    pub context_window_seconds: u64,
    #[serde(default = "default_switch_threshold")]
    pub switch_threshold: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonConfig {
    #[serde(default = "default_socket_path")]
    pub socket_path: PathBuf,
    #[serde(default = "default_pid_path")]
    pub pid_path: PathBuf,
    #[serde(default = "default_log_level")]
    pub log_level: String,
}

fn default_data_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("~/.local/share"))
        .join("monitor-rs")
}

fn default_timezone() -> String {
    "local".into()
}

fn default_true() -> bool {
    true
}

fn default_idle_threshold() -> u64 {
    300
}

fn default_idle_action() -> String {
    "auto_stop".into()
}

fn default_context_window() -> u64 {
    300
}

fn default_switch_threshold() -> f64 {
    0.3
}

fn default_socket_path() -> PathBuf {
    runtime_dir().join("monitor-rs.sock")
}

fn default_pid_path() -> PathBuf {
    runtime_dir().join("monitor-rs.pid")
}

fn default_log_level() -> String {
    "info".into()
}

fn runtime_dir() -> PathBuf {
    dirs::runtime_dir().unwrap_or_else(|| {
        PathBuf::from(format!(
            "/run/user/{}",
            unsafe { libc::getuid() }
        ))
    })
}

impl Default for Config {
    fn default() -> Self {
        Self {
            general: GeneralConfig::default(),
            wayland: WaylandConfig::default(),
            idle: IdleConfig::default(),
            inference: InferenceConfig::default(),
            daemon: DaemonConfig::default(),
        }
    }
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            data_dir: default_data_dir(),
            timezone: default_timezone(),
        }
    }
}

impl Default for WaylandConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

impl Default for IdleConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            threshold_seconds: default_idle_threshold(),
            action: default_idle_action(),
        }
    }
}

impl Default for InferenceConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            context_window_seconds: default_context_window(),
            switch_threshold: default_switch_threshold(),
        }
    }
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            socket_path: default_socket_path(),
            pid_path: default_pid_path(),
            log_level: default_log_level(),
        }
    }
}

impl Config {
    /// Load config from the default location (~/.config/monitor-rs/config.toml).
    pub fn load() -> Result<Self> {
        let path = config_path();
        if path.exists() {
            Self::load_from(&path)
        } else {
            Ok(Self::default())
        }
    }

    /// Load config from a specific file path.
    pub fn load_from(path: &Path) -> Result<Self> {
        let content =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let config: Config =
            toml::from_str(&content).with_context(|| format!("parsing {}", path.display()))?;
        Ok(config)
    }

    /// Ensure data directory exists.
    pub fn ensure_dirs(&self) -> Result<()> {
        std::fs::create_dir_all(&self.general.data_dir)
            .with_context(|| format!("creating data dir {}", self.general.data_dir.display()))?;
        Ok(())
    }

    /// Path to the SQLite database.
    pub fn db_path(&self) -> PathBuf {
        self.general.data_dir.join("monitor.db")
    }
}

/// Default config file path.
pub fn config_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("~/.config"))
        .join("monitor-rs")
        .join("config.toml")
}
