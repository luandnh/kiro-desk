//! Kiro Desk CLI binary (`kiro-desk`), matching `server/src/cli/program.ts`.

mod doctor;
mod service;

use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use clap::{ArgAction, Parser, Subcommand};
use kiro_desk_core::auth::LoginStore;
use kiro_desk_core::config::{Config, generate_token, read_settings, update_settings};
use kiro_desk_core::confined_file::is_within_root;
use kiro_desk_core::db::Database;
use kiro_desk_core::paths::{config_file_path, data_dir_path, home_dir};
use kiro_desk_mcp::agent_file::{AgentInstallAction, install_agent_file};
use kiro_desk_server::session::SessionManager;
use kiro_desk_server::{AppState, build_router};
use serde_json::{Map, Value};
use tokio::net::TcpListener;

#[derive(Debug, Parser)]
#[command(
    name = "kiro-desk",
    about = "Web client for kiro-cli over the Agent Client Protocol",
    version = env!("CARGO_PKG_VERSION"),
    disable_version_flag = true,
)]
struct Cli {
    /// Print version
    #[arg(short = 'v', short_alias = 'V', long = "version", action = ArgAction::Version)]
    version: Option<bool>,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
enum Commands {
    /// Run the server in the foreground
    Start,
    /// Print the access token
    Token,
    /// Set a new token and sign every device out
    ResetToken {
        /// Token to set; generated when omitted
        value: Option<String>,
    },
    /// Check kiro-cli, settings, data directory and web app
    Doctor,
    /// Run the generative-UI MCP server on stdio (kiro spawns this itself)
    Mcp,
    /// Manage the user service (systemd on Linux, launchd on macOS)
    Service {
        #[command(subcommand)]
        action: Option<ServiceAction>,
    },
}

#[derive(Debug, Subcommand, Clone, Copy, PartialEq, Eq)]
enum ServiceAction {
    /// Run Kiro Desk as a user service
    Install,
    /// Remove the service (settings and sessions kept)
    Uninstall,
    /// Show the service status
    Status,
}

fn write_token_block(out: &mut impl Write, token: &str, heading: &str) -> io::Result<()> {
    let width = heading.chars().count().max(token.chars().count()) + 2;
    let line = "─".repeat(width);
    let inner = width - 2;
    writeln!(out, "\n┌{line}┐")?;
    writeln!(out, "│ {heading:<inner$} │")?;
    writeln!(out, "│ {:<inner$} │", "")?;
    writeln!(out, "│ {token:<inner$} │")?;
    writeln!(out, "└{line}┘\n")
}

/// First-run token bootstrap: persists a generated `0600` token when neither the config file
/// nor `env_token` supplies one, and installs the kiro-desk agent file into `$HOME/.kiro/agents/`.
fn bootstrap_in(
    config_file: &Path,
    home: &Path,
    data_dir: &Path,
    env_token: Option<&str>,
    out: &mut impl Write,
    err_out: &mut impl Write,
) -> io::Result<()> {
    let has_env_token = env_token.is_some_and(|t| !t.is_empty());
    let settings = read_settings(config_file);
    let has_file_token = settings
        .get("token")
        .and_then(Value::as_str)
        .is_some_and(|t| !t.is_empty());

    if !has_env_token && !has_file_token {
        let token = generate_token();
        let mut changes = Map::new();
        changes.insert("token".to_string(), Value::String(token.clone()));
        update_settings(config_file, &changes)?;
        write_token_block(
            out,
            &token,
            "Your Kiro Desk access token (paste it at the login screen):",
        )?;
        writeln!(
            out,
            "Saved to {}. Print it again with: kiro-desk token\n",
            config_file.display()
        )?;
    }

    match install_agent_file(home, data_dir) {
        Ok(res) => match res.action {
            AgentInstallAction::Installed => {
                writeln!(out, "kiro-desk agent installed: {}", res.target.display())?;
            }
            AgentInstallAction::Updated => {
                writeln!(out, "kiro-desk agent updated: {}", res.target.display())?;
            }
            AgentInstallAction::KeptYours => {
                writeln!(
                    out,
                    "keeping your edited agent file at {}\n  Prompt and tool updates are being skipped. Delete it to take them.",
                    res.target.display()
                )?;
            }
            AgentInstallAction::Unchanged => {}
        },
        Err(err) => {
            let _ = writeln!(err_out, "kiro-desk: could not install agent file: {err}");
        }
    }
    let _ = out.flush();
    Ok(())
}

fn print_token_from(
    config_file: &Path,
    out: &mut impl Write,
    err_out: &mut impl Write,
) -> io::Result<i32> {
    let settings = read_settings(config_file);
    let token = settings
        .get("token")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty());
    match token {
        Some(tok) => {
            writeln!(out, "{tok}")?;
            Ok(0)
        }
        None => {
            writeln!(
                err_out,
                "kiro-desk: no token in {} - authentication is disabled.\n  One is generated the first time you run `kiro-desk`.",
                config_file.display()
            )?;
            Ok(1)
        }
    }
}

fn reset_token_in(
    config_file: &Path,
    data_dir: &Path,
    value: Option<String>,
    try_service_restart: bool,
    out: &mut impl Write,
) -> Result<String, String> {
    let token = value
        .filter(|v| !v.is_empty())
        .unwrap_or_else(generate_token);
    let mut changes = Map::new();
    changes.insert("token".to_string(), Value::String(token.clone()));
    update_settings(config_file, &changes).map_err(|e| format!("failed to write config: {e}"))?;
    let _ = writeln!(out, "wrote a new token to {}", config_file.display());

    let db_file = data_dir.join("kiro-desk.db");
    if db_file.exists() {
        let db = Database::open(data_dir).map_err(|e| format!("failed to open database: {e}"))?;
        LoginStore::new(&db)
            .revoke_all()
            .map_err(|e| format!("failed to revoke logins: {e}"))?;
        let _ = writeln!(out, "revoked all device sessions");
    }

    if try_service_restart && service::service_active() {
        if service::service_restart() {
            let _ = writeln!(out, "restarted the service");
        } else {
            let _ = writeln!(out, "restart Kiro Desk for the new token to take effect");
        }
    } else {
        let _ = writeln!(out, "restart Kiro Desk for the new token to take effect");
    }

    let _ = write_token_block(out, &token, "New access token:");
    let _ = out.flush();
    Ok(token)
}

fn format_bound_url(addr: SocketAddr) -> String {
    if addr.is_ipv6() {
        format!("http://[{}]:{}", addr.ip(), addr.port())
    } else {
        format!("http://{}:{}", addr.ip(), addr.port())
    }
}

async fn wait_for_shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}

async fn shutdown_signal(manager: Arc<SessionManager>) {
    wait_for_shutdown_signal().await;
    eprintln!("kiro-desk: shutting down; draining live sessions");
    manager.dispose_all_and_wait().await;
}

async fn run_start() -> i32 {
    let config_file = config_file_path();
    let home = home_dir();
    let data_dir = data_dir_path();
    let env_token = std::env::var("KIRO_DESK_TOKEN").ok();

    if let Err(err) = bootstrap_in(
        &config_file,
        &home,
        &data_dir,
        env_token.as_deref(),
        &mut io::stdout(),
        &mut io::stderr(),
    ) {
        eprintln!("kiro-desk: bootstrap failed: {err}");
        return 1;
    }

    let config = Config::load();
    if !is_within_root(&config.file_root, &config.default_cwd) {
        eprintln!(
            "kiro-desk: warning: defaultCwd ({}) is outside fileRoot ({}); new sessions and the directory picker will be rejected.",
            config.default_cwd.display(),
            config.file_root.display()
        );
    }
    if !config.auth_enabled() {
        eprintln!(
            "kiro-desk: warning: the token is empty - auth is DISABLED. Set it before exposing on a network."
        );
    }

    let db = match Database::open(&config.kiro_desk_data_dir) {
        Ok(db) => Arc::new(db),
        Err(err) => {
            eprintln!("kiro-desk: failed to open database: {err}");
            return 1;
        }
    };

    let state = Arc::new(AppState::new(config.clone(), db));
    let manager = Arc::clone(&state.manager);
    let app = build_router(state);

    let listener = match TcpListener::bind((config.host.as_str(), config.port)).await {
        Ok(l) => l,
        Err(err) => {
            eprintln!(
                "kiro-desk: failed to bind {}:{}: {err}",
                config.host, config.port
            );
            return 1;
        }
    };

    let local_addr = match listener.local_addr() {
        Ok(a) => a,
        Err(err) => {
            eprintln!("kiro-desk: failed to read local address: {err}");
            return 1;
        }
    };

    let url = format_bound_url(local_addr);
    println!("Kiro Desk listening on {url}");
    let _ = io::stdout().flush();

    let result = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal(manager))
    .await;

    if let Err(err) = result {
        eprintln!("kiro-desk: server error: {err}");
        return 1;
    }
    0
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let code = match cli.command.unwrap_or(Commands::Start) {
        Commands::Mcp => {
            // Strictly zero non-protocol output on stdout.
            match kiro_desk_mcp::server::run_stdio() {
                Ok(()) => 0,
                Err(err) => {
                    eprintln!("kiro-desk mcp: {err}");
                    1
                }
            }
        }
        Commands::Token => {
            let file = config_file_path();
            print_token_from(&file, &mut io::stdout(), &mut io::stderr()).unwrap_or(1)
        }
        Commands::ResetToken { value } => {
            let file = config_file_path();
            let data_dir = data_dir_path();
            match reset_token_in(&file, &data_dir, value, true, &mut io::stdout()) {
                Ok(_) => 0,
                Err(err) => {
                    eprintln!("kiro-desk: {err}");
                    1
                }
            }
        }
        Commands::Doctor => doctor::run_doctor(),
        Commands::Service { action } => match action.unwrap_or(ServiceAction::Status) {
            ServiceAction::Install => service::service_install(),
            ServiceAction::Uninstall => service::service_uninstall(),
            ServiceAction::Status => service::service_status(),
        },
        Commands::Start => {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(err) => {
                    eprintln!("kiro-desk: failed to start runtime: {err}");
                    return ExitCode::from(1);
                }
            };
            rt.block_on(run_start())
        }
    };

    ExitCode::from(code as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::tempdir;

    #[test]
    fn cli_argument_parsing_matches_node_contract() {
        // Default (no subcommand) maps to None -> Start
        let parsed = Cli::try_parse_from(["kiro-desk"]).unwrap();
        assert_eq!(parsed.command, None);

        assert_eq!(
            Cli::try_parse_from(["kiro-desk", "start"]).unwrap().command,
            Some(Commands::Start)
        );
        assert_eq!(
            Cli::try_parse_from(["kiro-desk", "token"]).unwrap().command,
            Some(Commands::Token)
        );
        assert_eq!(
            Cli::try_parse_from(["kiro-desk", "reset-token"])
                .unwrap()
                .command,
            Some(Commands::ResetToken { value: None })
        );
        assert_eq!(
            Cli::try_parse_from(["kiro-desk", "reset-token", "custom-tok"])
                .unwrap()
                .command,
            Some(Commands::ResetToken {
                value: Some("custom-tok".to_string())
            })
        );
        assert_eq!(
            Cli::try_parse_from(["kiro-desk", "doctor"])
                .unwrap()
                .command,
            Some(Commands::Doctor)
        );
        assert_eq!(
            Cli::try_parse_from(["kiro-desk", "mcp"]).unwrap().command,
            Some(Commands::Mcp)
        );
        assert_eq!(
            Cli::try_parse_from(["kiro-desk", "service"])
                .unwrap()
                .command,
            Some(Commands::Service { action: None })
        );
        assert_eq!(
            Cli::try_parse_from(["kiro-desk", "service", "install"])
                .unwrap()
                .command,
            Some(Commands::Service {
                action: Some(ServiceAction::Install)
            })
        );
        assert_eq!(
            Cli::try_parse_from(["kiro-desk", "service", "uninstall"])
                .unwrap()
                .command,
            Some(Commands::Service {
                action: Some(ServiceAction::Uninstall)
            })
        );
        assert_eq!(
            Cli::try_parse_from(["kiro-desk", "service", "status"])
                .unwrap()
                .command,
            Some(Commands::Service {
                action: Some(ServiceAction::Status)
            })
        );

        // Reject unknown flags, extra positional args, and unknown subcommands.
        assert!(Cli::try_parse_from(["kiro-desk", "reset-token", "--dry-run"]).is_err());
        assert!(Cli::try_parse_from(["kiro-desk", "token", "--json"]).is_err());
        assert!(Cli::try_parse_from(["kiro-desk", "reset-token", "a", "b"]).is_err());
        assert!(Cli::try_parse_from(["kiro-desk", "mcp", "extra"]).is_err());
        assert!(Cli::try_parse_from(["kiro-desk", "frobnicate"]).is_err());
        assert!(Cli::try_parse_from(["kiro-desk", "service", "bogus"]).is_err());
    }

    #[test]
    fn bootstrap_creates_0600_token_and_installs_agent_file() {
        let dir = tempdir().unwrap();
        let config_file = dir.path().join("xdg").join("kiro-desk").join("config.json");
        let home = dir.path().join("home");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&home).unwrap();

        let mut out = Vec::new();
        let mut err_out = Vec::new();
        bootstrap_in(&config_file, &home, &data_dir, None, &mut out, &mut err_out).unwrap();

        let settings = read_settings(&config_file);
        let tok = settings["token"].as_str().unwrap();
        assert_eq!(tok.len(), 48);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&config_file)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        let agent = home.join(".kiro").join("agents").join("kiro-desk.json");
        assert!(agent.exists());

        // Second run must keep the same token and not print a new token block.
        let mut out2 = Vec::new();
        let mut err2 = Vec::new();
        bootstrap_in(&config_file, &home, &data_dir, None, &mut out2, &mut err2).unwrap();
        assert_eq!(read_settings(&config_file)["token"].as_str().unwrap(), tok);
        assert!(String::from_utf8(out2).unwrap().is_empty());
    }

    #[test]
    fn token_and_reset_token_update_config_and_revoke_db_logins() {
        let dir = tempdir().unwrap();
        let config_file = dir.path().join("config.json");
        let data_dir = dir.path().join("data");

        // Missing token -> exit 1
        let mut out = Vec::new();
        let mut err = Vec::new();
        assert_eq!(
            print_token_from(&config_file, &mut out, &mut err).unwrap(),
            1
        );
        assert!(String::from_utf8(err).unwrap().contains("no token"));

        // Seed config with extra key and seed DB with an active login
        let mut init = Map::new();
        init.insert("port".into(), json!(4319));
        update_settings(&config_file, &init).unwrap();

        let db = Database::open(&data_dir).unwrap();
        let store = LoginStore::new(&db);
        let (session_tok, _) = store.create(Some("TestAgent/1.0")).unwrap();
        assert!(store.verify(Some(&session_tok)).unwrap().is_some());
        drop(db);

        // Reset to explicit value -> persists 0600, preserves port, revokes DB logins
        let mut reset_out = Vec::new();
        let new_tok = reset_token_in(
            &config_file,
            &data_dir,
            Some("explicit-secret-token".to_string()),
            false,
            &mut reset_out,
        )
        .unwrap();
        assert_eq!(new_tok, "explicit-secret-token");
        let reset_text = String::from_utf8(reset_out).unwrap();
        assert!(reset_text.contains("revoked all device sessions"));

        let settings = read_settings(&config_file);
        assert_eq!(settings["port"], json!(4319));
        assert_eq!(settings["token"], json!("explicit-secret-token"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&config_file)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        // Verify token subcommand now prints it
        let mut tok_out = Vec::new();
        let mut tok_err = Vec::new();
        assert_eq!(
            print_token_from(&config_file, &mut tok_out, &mut tok_err).unwrap(),
            0
        );
        assert_eq!(
            String::from_utf8(tok_out).unwrap(),
            "explicit-secret-token\n"
        );

        // Verify login session was revoked in SQLite
        let db2 = Database::open(&data_dir).unwrap();
        assert!(
            LoginStore::new(&db2)
                .verify(Some(&session_tok))
                .unwrap()
                .is_none()
        );

        // Reset with None generates a fresh 48-char hex token
        let mut gen_out = Vec::new();
        let generated = reset_token_in(&config_file, &data_dir, None, false, &mut gen_out).unwrap();
        assert_eq!(generated.len(), 48);
        assert_ne!(generated, "explicit-secret-token");
    }

    #[test]
    fn format_bound_url_handles_ipv4_and_ipv6() {
        let v4: SocketAddr = "127.0.0.1:4319".parse().unwrap();
        assert_eq!(format_bound_url(v4), "http://127.0.0.1:4319");
        let v6: SocketAddr = "[::1]:4319".parse().unwrap();
        assert_eq!(format_bound_url(v6), "http://[::1]:4319");
    }
}
