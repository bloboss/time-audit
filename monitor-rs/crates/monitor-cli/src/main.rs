use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use monitor_core::config::Config;
use monitor_proto::proto::monitor_client::MonitorClient;
use monitor_proto::proto::*;
use tonic::transport::{Channel, Endpoint, Uri};
use tower::service_fn;

#[derive(Parser)]
#[command(name = "monitor", about = "Wayland time-tracking CLI")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Start tracking a task
    Start {
        /// Task name
        task: String,
        /// Project
        #[arg(short, long)]
        project: Option<String>,
        /// Category
        #[arg(short, long)]
        category: Option<String>,
        /// Tags (comma-separated)
        #[arg(short, long, value_delimiter = ',')]
        tags: Vec<String>,
    },
    /// Stop the current task
    Stop {
        /// Notes to add
        #[arg(short, long)]
        notes: Option<String>,
    },
    /// Switch to a new task (stop current + start new)
    Switch {
        /// Task name
        task: String,
        /// Project
        #[arg(short, long)]
        project: Option<String>,
        /// Category
        #[arg(short, long)]
        category: Option<String>,
        /// Tags (comma-separated)
        #[arg(short, long, value_delimiter = ',')]
        tags: Vec<String>,
    },
    /// Show current tracking status
    Status {
        /// Verbose output
        #[arg(short, long)]
        verbose: bool,
    },
    /// Cancel (discard) the current entry
    Cancel,
    /// List recent entries
    Log {
        /// Number of entries
        #[arg(short = 'n', long, default_value = "20")]
        limit: i32,
        /// Show today's entries
        #[arg(long)]
        today: bool,
        /// Show yesterday's entries
        #[arg(long)]
        yesterday: bool,
        /// Start date (RFC 3339)
        #[arg(long)]
        from: Option<String>,
        /// End date (RFC 3339)
        #[arg(long)]
        to: Option<String>,
        /// Filter by project
        #[arg(short, long)]
        project: Option<String>,
        /// Output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Add a manual entry
    Add {
        /// Task name
        task: String,
        /// Start time (RFC 3339)
        #[arg(long)]
        start: String,
        /// End time (RFC 3339)
        #[arg(long)]
        end: String,
        /// Project
        #[arg(short, long)]
        project: Option<String>,
        /// Category
        #[arg(short, long)]
        category: Option<String>,
        /// Tags (comma-separated)
        #[arg(short, long, value_delimiter = ',')]
        tags: Vec<String>,
        /// Notes
        #[arg(long)]
        notes: Option<String>,
    },
    /// Teach the daemon about task switches
    Teach {
        /// The last window change was a task switch
        #[arg(long, conflicts_with = "same_task")]
        task_switch: bool,
        /// The last window change was within the same task
        #[arg(long, conflicts_with = "task_switch")]
        same_task: bool,
    },
    /// Rule management
    Rule {
        #[command(subcommand)]
        action: RuleAction,
    },
    /// Generate a summary report
    Report {
        /// Start date (RFC 3339)
        #[arg(long)]
        from: Option<String>,
        /// End date (RFC 3339)
        #[arg(long)]
        to: Option<String>,
        /// Filter by project
        #[arg(short, long)]
        project: Option<String>,
    },
    /// Daemon management
    Daemon {
        #[command(subcommand)]
        action: DaemonAction,
    },
    /// Ping the daemon
    Ping,
}

#[derive(Subcommand)]
enum RuleAction {
    /// List all rules
    List {
        #[arg(long)]
        enabled_only: bool,
    },
    /// Add a new rule
    Add {
        /// Regex pattern for app_id
        pattern: String,
        /// Task name when matched
        task: String,
        /// Regex pattern for window title
        #[arg(long)]
        title_pattern: Option<String>,
        /// Project
        #[arg(short, long)]
        project: Option<String>,
        /// Category
        #[arg(short, long)]
        category: Option<String>,
        /// Tags (comma-separated)
        #[arg(short, long, value_delimiter = ',')]
        tags: Vec<String>,
    },
    /// Delete a rule
    Delete {
        /// Rule ID
        id: String,
    },
}

#[derive(Subcommand)]
enum DaemonAction {
    /// Start the daemon
    Start {
        /// Run in foreground
        #[arg(short, long)]
        foreground: bool,
    },
    /// Stop the daemon
    Stop,
    /// Show daemon status
    Status,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let config = Config::load()?;

    match cli.command {
        Commands::Daemon { action } => handle_daemon(action, &config).await,
        Commands::Ping => {
            let mut client = connect(&config).await?;
            let resp = client.ping(PingRequest {}).await?.into_inner();
            println!("Pong! Daemon time: {}", resp.timestamp);
            Ok(())
        }
        Commands::Start {
            task,
            project,
            category,
            tags,
        } => {
            let mut client = connect(&config).await?;
            let resp = client
                .start(StartRequest {
                    task_name: task,
                    project,
                    category,
                    tags,
                })
                .await?
                .into_inner();
            if let Some(entry) = resp.entry {
                println!("Started tracking: {}", entry.task_name);
                if let Some(ref p) = entry.project {
                    println!("  Project: {p}");
                }
            }
            Ok(())
        }
        Commands::Stop { notes } => {
            let mut client = connect(&config).await?;
            let resp = client.stop(StopRequest { notes }).await?.into_inner();
            if let Some(entry) = resp.entry {
                let dur = entry.duration_seconds.unwrap_or(0);
                println!(
                    "Stopped: {} ({})",
                    entry.task_name,
                    format_seconds(dur)
                );
            }
            Ok(())
        }
        Commands::Switch {
            task,
            project,
            category,
            tags,
        } => {
            let mut client = connect(&config).await?;
            let resp = client
                .switch(SwitchRequest {
                    task_name: task,
                    project,
                    category,
                    tags,
                })
                .await?
                .into_inner();
            if let Some(stopped) = resp.stopped {
                let dur = stopped.duration_seconds.unwrap_or(0);
                println!(
                    "Stopped: {} ({})",
                    stopped.task_name,
                    format_seconds(dur)
                );
            }
            if let Some(started) = resp.started {
                println!("Started: {}", started.task_name);
            }
            Ok(())
        }
        Commands::Status { verbose } => {
            let mut client = connect(&config).await?;
            let resp = client
                .status(StatusRequest { verbose })
                .await?
                .into_inner();

            if resp.tracking {
                if let Some(entry) = resp.current_entry {
                    let elapsed = chrono::Utc::now()
                        - chrono::DateTime::parse_from_rfc3339(&entry.start_time)
                            .unwrap_or_default()
                            .with_timezone(&chrono::Utc);
                    println!("Tracking: {}", entry.task_name);
                    if let Some(ref p) = entry.project {
                        println!("  Project: {p}");
                    }
                    println!("  Elapsed: {}", format_seconds(elapsed.num_seconds()));
                }
            } else {
                println!("Not tracking");
            }

            if verbose {
                if let Some(info) = resp.daemon_info {
                    println!("\nDaemon:");
                    println!("  PID: {}", info.pid);
                    println!("  Uptime: {}", info.uptime);
                    println!("  Wayland: {}", if info.wayland_connected { "connected" } else { "disconnected" });
                    if let Some(app) = info.current_app_id {
                        println!("  Current app: {app}");
                    }
                    if let Some(title) = info.current_window_title {
                        println!("  Current title: {title}");
                    }
                    println!("  Window events: {}", info.window_events_count);
                    println!("  Rules: {}", info.rules_count);
                }
            }
            Ok(())
        }
        Commands::Cancel => {
            let mut client = connect(&config).await?;
            let resp = client.cancel(CancelRequest {}).await?.into_inner();
            if resp.was_tracking {
                println!("Cancelled current entry");
            } else {
                println!("Nothing to cancel");
            }
            Ok(())
        }
        Commands::Log {
            limit,
            today,
            yesterday,
            from,
            to,
            project,
            json,
        } => {
            let mut client = connect(&config).await?;

            let (from_date, to_date) = if today {
                let today = chrono::Local::now().format("%Y-%m-%dT00:00:00Z").to_string();
                (Some(today), None)
            } else if yesterday {
                let y = (chrono::Local::now() - chrono::Duration::days(1))
                    .format("%Y-%m-%dT00:00:00Z")
                    .to_string();
                let t = chrono::Local::now().format("%Y-%m-%dT00:00:00Z").to_string();
                (Some(y), Some(t))
            } else {
                (from, to)
            };

            let resp = client
                .log(LogRequest {
                    limit,
                    from_date,
                    to_date,
                    project,
                    category: None,
                })
                .await?
                .into_inner();

            if json {
                println!("{}", serde_json::to_string_pretty(&resp.entries.iter().map(|e| {
                    serde_json::json!({
                        "id": e.id,
                        "task": e.task_name,
                        "project": e.project,
                        "start": e.start_time,
                        "end": e.end_time,
                        "duration": e.duration_seconds,
                    })
                }).collect::<Vec<_>>())?);
            } else if resp.entries.is_empty() {
                println!("No entries found");
            } else {
                println!(
                    "{:<36}  {:<20}  {:<12}  {:>10}",
                    "ID", "Task", "Project", "Duration"
                );
                println!("{}", "-".repeat(82));
                for entry in &resp.entries {
                    let dur = entry
                        .duration_seconds
                        .map(|d| format_seconds(d))
                        .unwrap_or_else(|| "running".into());
                    println!(
                        "{:<36}  {:<20}  {:<12}  {:>10}",
                        &entry.id[..8],
                        truncate(&entry.task_name, 20),
                        entry.project.as_deref().unwrap_or("-"),
                        dur,
                    );
                }
            }
            Ok(())
        }
        Commands::Add {
            task,
            start,
            end,
            project,
            category,
            tags,
            notes,
        } => {
            let mut client = connect(&config).await?;
            let resp = client
                .add_entry(AddEntryRequest {
                    task_name: task,
                    start_time: start,
                    end_time: end,
                    project,
                    category,
                    tags,
                    notes,
                })
                .await?
                .into_inner();
            if let Some(entry) = resp.entry {
                println!("Added entry: {} ({})", entry.task_name, entry.id);
            }
            Ok(())
        }
        Commands::Teach {
            task_switch,
            same_task,
        } => {
            let was_switch = if task_switch {
                true
            } else if same_task {
                false
            } else {
                anyhow::bail!("Specify --task-switch or --same-task");
            };
            let mut client = connect(&config).await?;
            let resp = client
                .teach(TeachRequest {
                    was_task_switch: was_switch,
                })
                .await?
                .into_inner();
            println!("{}", resp.message);
            Ok(())
        }
        Commands::Rule { action } => handle_rule(action, &config).await,
        Commands::Report { from, to, project } => {
            let mut client = connect(&config).await?;
            let resp = client
                .summary(SummaryRequest {
                    from_date: from,
                    to_date: to,
                    project,
                })
                .await?
                .into_inner();

            println!("=== Summary ===");
            println!("Total time:  {}", format_seconds(resp.total_seconds));
            println!("Active time: {}", format_seconds(resp.active_seconds));
            println!("Idle time:   {}", format_seconds(resp.idle_seconds));
            println!("Entries:     {}", resp.entry_count);

            if !resp.by_task.is_empty() {
                println!("\nBy Task:");
                for t in &resp.by_task {
                    println!(
                        "  {:<30} {:>10}  ({} entries)",
                        truncate(&t.task_name, 30),
                        format_seconds(t.total_seconds),
                        t.entry_count
                    );
                }
            }

            if !resp.by_project.is_empty() {
                println!("\nBy Project:");
                for p in &resp.by_project {
                    println!(
                        "  {:<30} {:>10}  ({} entries)",
                        truncate(&p.project, 30),
                        format_seconds(p.total_seconds),
                        p.entry_count
                    );
                }
            }
            Ok(())
        }
    }
}

async fn handle_daemon(action: DaemonAction, config: &Config) -> Result<()> {
    match action {
        DaemonAction::Start { foreground } => {
            if foreground {
                println!("Starting daemon in foreground...");
                println!("Run: monitor-daemon --foreground");
            } else {
                println!("Starting daemon...");
                println!("Run: systemctl --user start monitor-rs");
                println!("Or:  monitor-daemon &");
            }
            Ok(())
        }
        DaemonAction::Stop => {
            let mut client = connect(config).await?;
            client.shutdown(ShutdownRequest {}).await?;
            println!("Daemon shutting down");
            Ok(())
        }
        DaemonAction::Status => {
            match connect(config).await {
                Ok(mut client) => {
                    let resp = client
                        .status(StatusRequest { verbose: true })
                        .await?
                        .into_inner();
                    if let Some(info) = resp.daemon_info {
                        println!("Daemon: running (PID {})", info.pid);
                        println!("Uptime: {}", info.uptime);
                        println!(
                            "Wayland: {}",
                            if info.wayland_connected {
                                "connected"
                            } else {
                                "disconnected"
                            }
                        );
                        println!("Window events: {}", info.window_events_count);
                    }
                }
                Err(_) => {
                    println!("Daemon: not running");
                }
            }
            Ok(())
        }
    }
}

async fn handle_rule(action: RuleAction, config: &Config) -> Result<()> {
    let mut client = connect(config).await?;
    match action {
        RuleAction::List { enabled_only } => {
            let resp = client
                .list_rules(ListRulesRequest { enabled_only })
                .await?
                .into_inner();
            if resp.rules.is_empty() {
                println!("No rules defined");
            } else {
                println!(
                    "{:<36}  {:<20}  {:<20}  {:>6}  {:>5}",
                    "ID", "Pattern", "Task", "Conf", "Hits"
                );
                println!("{}", "-".repeat(93));
                for rule in &resp.rules {
                    println!(
                        "{:<36}  {:<20}  {:<20}  {:>5.0}%  {:>5}",
                        &rule.id[..8.min(rule.id.len())],
                        truncate(&rule.pattern, 20),
                        truncate(&rule.task_name, 20),
                        rule.confidence * 100.0,
                        rule.match_count,
                    );
                }
            }
            Ok(())
        }
        RuleAction::Add {
            pattern,
            task,
            title_pattern,
            project,
            category,
            tags,
        } => {
            let resp = client
                .add_rule(AddRuleRequest {
                    pattern,
                    task_name: task,
                    title_pattern,
                    project,
                    category,
                    tags,
                })
                .await?
                .into_inner();
            if let Some(rule) = resp.rule {
                println!("Added rule: {} -> {} ({})", rule.pattern, rule.task_name, rule.id);
            }
            Ok(())
        }
        RuleAction::Delete { id } => {
            let resp = client
                .delete_rule(DeleteRuleRequest { id: id.clone() })
                .await?
                .into_inner();
            if resp.deleted {
                println!("Deleted rule {id}");
            } else {
                println!("Rule {id} not found");
            }
            Ok(())
        }
    }
}

async fn connect(config: &Config) -> Result<MonitorClient<Channel>> {
    let socket_path = config.daemon.socket_path.clone();

    let channel = Endpoint::try_from("http://[::]:50051")
        .context("endpoint")?
        .connect_with_connector(service_fn(move |_: Uri| {
            let path = socket_path.clone();
            async move {
                let stream = tokio::net::UnixStream::connect(path).await?;
                Ok::<_, std::io::Error>(hyper_util::rt::TokioIo::new(stream))
            }
        }))
        .await
        .context("Failed to connect to daemon. Is it running?")?;

    Ok(MonitorClient::new(channel))
}

fn format_seconds(s: i64) -> String {
    let hours = s / 3600;
    let mins = (s % 3600) / 60;
    let secs = s % 60;
    if hours > 0 {
        format!("{hours}h {mins}m")
    } else if mins > 0 {
        format!("{mins}m {secs}s")
    } else {
        format!("{secs}s")
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_string()
    } else {
        format!("{}...", &s[..max - 3])
    }
}
