//! Supervision of one `kiro-cli acp --agent-engine v3` child process.

use std::collections::{HashSet, VecDeque};
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot, watch};
use tracing::{debug, info, warn};

use crate::acp::client::{AcpClient, AcpError, AcpInbound, DEFAULT_REQUEST_TIMEOUT};
use crate::protocol::{
    ElicitationResult, JsonRpcId, JsonRpcNotification, KiroElicitationParams, PermissionOutcome,
    RequestPermissionParams, SessionForkParams, SessionForkResult, SessionLoadParams,
    SessionNewParams, SessionNewResult, SessionPromptParams, SessionPromptResult, acp_methods,
};

/// Trailing stderr lines retained for exit diagnostics.
const STDERR_KEEP: usize = 8;

/// Compaction summarises the entire conversation, which can take minutes on long chats.
const COMPACT_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// How long to wait for trailing stderr after child exit before failing pending calls.
const STDERR_DRAIN_CAP: Duration = Duration::from_millis(250);

/// Grace period after closing stdin before escalating to SIGTERM/SIGKILL.
const DISPOSE_KILL_DELAY: Duration = Duration::from_secs(1);

/// Default timeout for [`KiroProcess::dispose_and_wait`].
pub const DEFAULT_DISPOSE_WAIT: Duration = Duration::from_secs(4);

/// How to spawn the ACP child process.
///
/// For production, [`KiroSpawnConfig::for_kiro_bin`] launches `kiro-cli acp --agent-engine v3`
/// without any legacy `--agent` or `--model` flags (those travel via `_meta.kiro` session inputs).
/// Tests override `bin` and `args` to launch a mock ACP server.
#[derive(Debug, Clone)]
pub struct KiroSpawnConfig {
    pub bin: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

impl KiroSpawnConfig {
    /// Production spawn configuration for `kiro-cli acp --agent-engine v3`.
    pub fn for_kiro_bin(bin: impl Into<String>) -> Self {
        Self {
            bin: bin.into(),
            args: vec![
                "acp".to_string(),
                "--agent-engine".to_string(),
                "v3".to_string(),
            ],
            env: Vec::new(),
        }
    }
}

/// Events emitted by a supervised [`KiroProcess`] to its owning session.
#[derive(Debug)]
pub enum ProcessEvent {
    Notification(JsonRpcNotification),
    PermissionRequest {
        id: JsonRpcId,
        params: Option<RequestPermissionParams>,
    },
    ElicitationRequest {
        id: JsonRpcId,
        params: KiroElicitationParams,
    },
    Exit {
        code: Option<i32>,
        signal: Option<String>,
    },
}

/// Auto-approval decision for a `session/request_permission` request.
///
/// Picks `allow_once` if offered (never `allow_always`, which would persist rules outside
/// Kiro Desk), otherwise `reject_once`, otherwise `cancelled`.
pub fn permission_outcome(params: Option<&RequestPermissionParams>) -> PermissionOutcome {
    let options = params.and_then(|p| p.options.as_deref()).unwrap_or(&[]);
    let pick = options
        .iter()
        .find(|o| o.kind == "allow_once")
        .or_else(|| options.iter().find(|o| o.kind == "reject_once"));
    match pick {
        Some(opt) => PermissionOutcome::Selected {
            option_id: opt.option_id.clone(),
        },
        None => PermissionOutcome::Cancelled,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ExitStatusInfo {
    code: Option<i32>,
    signal: Option<String>,
}

/// Owns one `kiro-cli acp` child process and its JSON-RPC 2.0 [`AcpClient`].
pub struct KiroProcess {
    client: Arc<AcpClient>,
    disposed: Arc<AtomicBool>,
    recent_stderr: Arc<Mutex<VecDeque<String>>>,
    extension_methods: Mutex<HashSet<String>>,
    checkpoints: AtomicBool,
    kill_tx: Mutex<Option<oneshot::Sender<()>>>,
    exit_rx: watch::Receiver<Option<ExitStatusInfo>>,
}

impl KiroProcess {
    /// Spawns a new ACP child process in `cwd` and delivers events on an unbounded channel.
    pub fn spawn(
        spawn_cfg: &KiroSpawnConfig,
        cwd: &Path,
    ) -> Result<(Arc<Self>, mpsc::UnboundedReceiver<ProcessEvent>), AcpError> {
        let (event_tx, event_rx) = mpsc::unbounded_channel::<ProcessEvent>();
        let proc = Self::spawn_with_handler(spawn_cfg, cwd, move |client, event| match event {
            ProcessEvent::PermissionRequest { id, params } => {
                if event_tx
                    .send(ProcessEvent::PermissionRequest {
                        id: id.clone(),
                        params: params.clone(),
                    })
                    .is_err()
                {
                    let outcome = permission_outcome(params.as_ref());
                    client.respond(id, json!({ "outcome": outcome }));
                }
            }
            ProcessEvent::ElicitationRequest { id, params } => {
                if event_tx
                    .send(ProcessEvent::ElicitationRequest {
                        id: id.clone(),
                        params,
                    })
                    .is_err()
                {
                    client.respond(id, json!({ "action": "decline" }));
                }
            }
            other => {
                let _ = event_tx.send(other);
            }
        })?;
        Ok((proc, event_rx))
    }

    /// Spawns a new ACP child process in `cwd`, invoking `on_event` synchronously in wire
    /// order for notifications and server requests (and on the supervisor task for exits).
    ///
    /// Unknown server requests are immediately answered with JSON-RPC `-32601` so kiro never
    /// hangs waiting for an answer.
    pub fn spawn_with_handler<F>(
        spawn_cfg: &KiroSpawnConfig,
        cwd: &Path,
        on_event: F,
    ) -> Result<Arc<Self>, AcpError>
    where
        F: Fn(&Arc<AcpClient>, ProcessEvent) + Send + Sync + 'static,
    {
        info!(
            bin = %spawn_cfg.bin,
            args = ?spawn_cfg.args,
            cwd = %cwd.display(),
            "spawning kiro-cli acp"
        );

        let mut cmd = Command::new(&spawn_cfg.bin);
        cmd.args(&spawn_cfg.args)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        for (k, v) in &spawn_cfg.env {
            cmd.env(k, v);
        }

        let mut child = cmd.spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| AcpError::Protocol("failed to capture child stdin".to_string()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| AcpError::Protocol("failed to capture child stdout".to_string()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| AcpError::Protocol("failed to capture child stderr".to_string()))?;

        let handler = Arc::new(on_event);
        let inbound_handler = Arc::clone(&handler);
        let client = AcpClient::new_with_handler(stdout, stdin, move |client, msg| match msg {
            AcpInbound::Notification(n) => {
                inbound_handler(client, ProcessEvent::Notification(n));
            }
            AcpInbound::ServerRequest(req) => {
                if req.method == acp_methods::REQUEST_PERMISSION {
                    let params = req
                        .params
                        .and_then(|v| serde_json::from_value::<RequestPermissionParams>(v).ok());
                    inbound_handler(
                        client,
                        ProcessEvent::PermissionRequest { id: req.id, params },
                    );
                } else if req.method == acp_methods::MCP_ELICITATION {
                    let params = req
                        .params
                        .and_then(|v| serde_json::from_value::<KiroElicitationParams>(v).ok())
                        .unwrap_or_default();
                    inbound_handler(
                        client,
                        ProcessEvent::ElicitationRequest { id: req.id, params },
                    );
                } else {
                    debug!(method = %req.method, "acp: unsupported request from kiro");
                    client.respond_error(
                        req.id,
                        -32601,
                        &format!("Method not found: {}", req.method),
                    );
                }
            }
        });

        let (kill_tx, mut kill_rx) = oneshot::channel::<()>();
        let (exit_tx, exit_rx) = watch::channel::<Option<ExitStatusInfo>>(None);
        let (stderr_done_tx, mut stderr_done_rx) = watch::channel(false);

        let recent_stderr = Arc::new(Mutex::new(VecDeque::<String>::with_capacity(STDERR_KEEP)));
        let disposed = Arc::new(AtomicBool::new(false));

        // Stderr tail collector task.
        {
            let recent_stderr = Arc::clone(&recent_stderr);
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    debug!(stderr = %trimmed, "kiro-cli stderr");
                    let mut buf = recent_stderr.lock().expect("stderr mutex poisoned");
                    buf.push_back(trimmed.to_string());
                    if buf.len() > STDERR_KEEP {
                        buf.pop_front();
                    }
                }
                let _ = stderr_done_tx.send(true);
            });
        }

        // Child exit supervisor task.
        {
            let client = Arc::clone(&client);
            let recent_stderr = Arc::clone(&recent_stderr);
            let disposed = Arc::clone(&disposed);
            let exit_handler = Arc::clone(&handler);
            tokio::spawn(async move {
                let status = tokio::select! {
                    wait_res = child.wait() => wait_res.ok(),
                    _ = &mut kill_rx => {
                        terminate_child(&mut child).await;
                        child.wait().await.ok()
                    }
                };

                // Bounded wait for stderr EOF so diagnostics are captured without wedging exit.
                if !*stderr_done_rx.borrow() {
                    let _ = tokio::time::timeout(STDERR_DRAIN_CAP, stderr_done_rx.changed()).await;
                }

                let (code, signal) = extract_exit_status(status);
                let tail = {
                    let buf = recent_stderr.lock().expect("stderr mutex poisoned");
                    buf.iter().cloned().collect::<Vec<_>>().join("\n")
                };
                let reason = format_exit_reason(code, signal.as_deref(), tail.trim());
                client.fail(&reason);

                if !disposed.load(Ordering::Acquire) {
                    warn!(?code, ?signal, "kiro-cli acp exited unexpectedly");
                }

                let info = ExitStatusInfo {
                    code,
                    signal: signal.clone(),
                };
                let _ = exit_tx.send(Some(info));
                exit_handler(&client, ProcessEvent::Exit { code, signal });
            });
        }

        Ok(Arc::new(Self {
            client,
            disposed,
            recent_stderr,
            extension_methods: Mutex::new(HashSet::new()),
            checkpoints: AtomicBool::new(false),
            kill_tx: Mutex::new(Some(kill_tx)),
            exit_rx,
        }))
    }

    pub fn client(&self) -> &Arc<AcpClient> {
        &self.client
    }

    /// Runs the ACP `initialize` handshake and records kiro's optional capabilities.
    pub async fn initialize(&self) -> Result<(), AcpError> {
        let res = self
            .client
            .request_raw(
                acp_methods::INITIALIZE,
                Some(json!({
                    "protocolVersion": 1,
                    "clientCapabilities": {
                        "fs": { "readTextFile": false, "writeTextFile": false },
                        "terminal": false,
                    },
                    "clientInfo": {
                        "name": "kiro-desk",
                        "version": env!("CARGO_PKG_VERSION"),
                    },
                })),
                Some(DEFAULT_REQUEST_TIMEOUT),
            )
            .await?;

        let kiro_caps = res
            .get("agentCapabilities")
            .and_then(|v| v.get("_meta"))
            .and_then(|v| v.get("kiro"));

        if let Some(methods) = kiro_caps
            .and_then(|k| k.get("extensionMethods"))
            .and_then(Value::as_array)
        {
            let mut guard = self
                .extension_methods
                .lock()
                .expect("extension_methods mutex poisoned");
            guard.clear();
            for m in methods {
                if let Some(s) = m.as_str() {
                    guard.insert(s.to_string());
                }
            }
        }

        let has_cp = kiro_caps
            .and_then(|k| k.get("checkpoints"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        self.checkpoints.store(has_cp, Ordering::Release);

        Ok(())
    }

    pub async fn new_session(
        &self,
        params: SessionNewParams,
    ) -> Result<SessionNewResult, AcpError> {
        let val = serde_json::to_value(params).map_err(|e| AcpError::Protocol(e.to_string()))?;
        self.client
            .request(
                acp_methods::SESSION_NEW,
                Some(val),
                Some(DEFAULT_REQUEST_TIMEOUT),
            )
            .await
    }

    pub async fn load_session(
        &self,
        params: SessionLoadParams,
    ) -> Result<SessionNewResult, AcpError> {
        let val = serde_json::to_value(params).map_err(|e| AcpError::Protocol(e.to_string()))?;
        self.client
            .request(
                acp_methods::SESSION_LOAD,
                Some(val),
                Some(DEFAULT_REQUEST_TIMEOUT),
            )
            .await
    }

    pub async fn fork_session(&self, params: SessionForkParams) -> Result<String, AcpError> {
        let val = serde_json::to_value(params).map_err(|e| AcpError::Protocol(e.to_string()))?;
        let res: SessionForkResult = self
            .client
            .request(
                acp_methods::SESSION_FORK,
                Some(val),
                Some(DEFAULT_REQUEST_TIMEOUT),
            )
            .await?;
        Ok(res.session_id)
    }

    /// Runs a prompt turn to completion with no timeout (long tasks may run for many minutes).
    pub async fn prompt(
        &self,
        params: SessionPromptParams,
    ) -> Result<SessionPromptResult, AcpError> {
        let val = serde_json::to_value(params).map_err(|e| AcpError::Protocol(e.to_string()))?;
        self.client
            .request(acp_methods::SESSION_PROMPT, Some(val), None)
            .await
    }

    pub fn cancel(&self, session_id: &str) {
        self.client.notify(
            acp_methods::SESSION_CANCEL,
            Some(json!({ "sessionId": session_id })),
        );
    }

    /// Answers a `_kiro/mcp/elicitation` request forwarded from an MCP server.
    pub fn answer_elicitation(&self, id: JsonRpcId, result: ElicitationResult) {
        if let Ok(val) = serde_json::to_value(result) {
            self.client.respond(id, val);
        }
    }

    /// Answers a held `session/request_permission` request.
    pub fn answer_permission(&self, id: JsonRpcId, outcome: PermissionOutcome) {
        self.client.respond(id, json!({ "outcome": outcome }));
    }

    pub fn has_checkpoints(&self) -> bool {
        self.checkpoints.load(Ordering::Acquire)
    }

    pub async fn set_mode(&self, session_id: &str, mode_id: &str) -> Result<(), AcpError> {
        let _ = self
            .client
            .request_raw(
                acp_methods::SESSION_SET_MODE,
                Some(json!({ "sessionId": session_id, "modeId": mode_id })),
                Some(DEFAULT_REQUEST_TIMEOUT),
            )
            .await?;
        Ok(())
    }

    pub async fn set_model(&self, session_id: &str, model_id: &str) -> Result<(), AcpError> {
        let _ = self
            .client
            .request_raw(
                acp_methods::SESSION_SET_CONFIG_OPTION,
                Some(json!({
                    "sessionId": session_id,
                    "configId": "model",
                    "value": model_id,
                })),
                Some(DEFAULT_REQUEST_TIMEOUT),
            )
            .await?;
        Ok(())
    }

    pub async fn set_effort(&self, session_id: &str, effort_level: &str) -> Result<(), AcpError> {
        let _ = self
            .client
            .request_raw(
                acp_methods::SESSION_SET_CONFIG_OPTION,
                Some(json!({
                    "sessionId": session_id,
                    "configId": "effortLevel",
                    "value": effort_level,
                })),
                Some(DEFAULT_REQUEST_TIMEOUT),
            )
            .await?;
        Ok(())
    }

    /// Sends a steer message into the running turn. Returns kiro's message id if reported.
    pub async fn steer(
        &self,
        session_id: &str,
        message: &str,
        message_id: &str,
    ) -> Result<Option<String>, AcpError> {
        let res = self
            .client
            .request_raw(
                acp_methods::STEER,
                Some(json!({
                    "sessionId": session_id,
                    "message": message,
                    "messageId": message_id,
                })),
                Some(DEFAULT_REQUEST_TIMEOUT),
            )
            .await?;
        if res.get("queued").and_then(Value::as_bool) != Some(true) {
            return Err(AcpError::Protocol(
                "kiro did not take the message".to_string(),
            ));
        }
        Ok(res
            .get("messageId")
            .and_then(Value::as_str)
            .map(str::to_string))
    }

    /// Drops unread steers queued for a running turn.
    pub async fn clear_steers(&self, session_id: &str) -> Result<(), AcpError> {
        let _ = self
            .client
            .request_raw(
                acp_methods::STEER_CLEAR,
                Some(json!({ "sessionId": session_id })),
                Some(DEFAULT_REQUEST_TIMEOUT),
            )
            .await?;
        Ok(())
    }

    /// Rewinds the session (and workspace files) to before `message_id`.
    pub async fn revert_to(&self, session_id: &str, message_id: &str) -> Result<bool, AcpError> {
        if !self.has_checkpoints() {
            return Ok(false);
        }
        let res = self
            .client
            .request_raw(
                acp_methods::CHECKPOINT_REVERT,
                Some(json!({ "sessionId": session_id, "messageId": message_id })),
                Some(DEFAULT_REQUEST_TIMEOUT),
            )
            .await?;
        Ok(res.get("success").and_then(Value::as_bool) == Some(true))
    }

    /// Requests the context breakdown (`_kiro/session/context`).
    pub async fn context_breakdown(&self, session_id: &str) -> Result<Option<Value>, AcpError> {
        let res = self
            .client
            .request_raw(
                acp_methods::SESSION_CONTEXT,
                Some(json!({ "sessionId": session_id, "subcommand": "show" })),
                Some(DEFAULT_REQUEST_TIMEOUT),
            )
            .await?;
        Ok(res.get("breakdown").cloned())
    }

    /// Requests account plan & billing cycle usage (`_kiro/account/getUsage`).
    pub async fn account_usage(&self) -> Result<Value, AcpError> {
        self.client
            .request_raw(
                acp_methods::ACCOUNT_USAGE,
                Some(json!({})),
                Some(DEFAULT_REQUEST_TIMEOUT),
            )
            .await
    }

    /// Summarises the conversation so far (`_kiro/session/compact`).
    pub async fn compact(&self, session_id: &str) -> Result<(), AcpError> {
        let supported = {
            let guard = self
                .extension_methods
                .lock()
                .expect("extension_methods mutex poisoned");
            guard.contains(acp_methods::COMPACT)
        };
        if !supported {
            return Err(AcpError::Protocol(
                "This kiro-cli does not offer compaction".to_string(),
            ));
        }
        let _ = self
            .client
            .request_raw(
                acp_methods::COMPACT,
                Some(json!({ "sessionId": session_id })),
                Some(COMPACT_TIMEOUT),
            )
            .await?;
        Ok(())
    }

    /// Returns the trailing stderr lines captured from the child.
    pub fn stderr_tail(&self) -> String {
        let buf = self.recent_stderr.lock().expect("stderr mutex poisoned");
        buf.iter()
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_string()
    }

    /// Closes stdin to trigger a graceful exit, escalating to termination if it lingers.
    pub fn dispose(&self) {
        if self.disposed.swap(true, Ordering::AcqRel) {
            return;
        }
        self.client.close_stdin();

        let kill_tx = self.kill_tx.lock().expect("kill_tx mutex poisoned").take();
        let exit_rx = self.exit_rx.clone();
        if let Some(tx) = kill_tx {
            tokio::spawn(async move {
                if exit_rx.borrow().is_some() {
                    return;
                }
                tokio::time::sleep(DISPOSE_KILL_DELAY).await;
                if exit_rx.borrow().is_none() {
                    let _ = tx.send(());
                }
            });
        }
    }

    /// Disposes the process and waits for it to exit (up to `timeout`).
    pub async fn dispose_and_wait(&self, timeout: Duration) {
        self.dispose();
        let mut rx = self.exit_rx.clone();
        if rx.borrow().is_some() {
            return;
        }
        let _ = tokio::time::timeout(timeout, async move {
            while rx.borrow().is_none() {
                if rx.changed().await.is_err() {
                    break;
                }
            }
        })
        .await;
    }
}

async fn terminate_child(child: &mut tokio::process::Child) {
    #[cfg(unix)]
    {
        if let Some(pid) = child.id() {
            // Try graceful SIGTERM first before SIGKILL.
            // SAFETY: pid comes from a live child process owned by this supervisor.
            unsafe {
                libc::kill(pid as libc::pid_t, libc::SIGTERM);
            }
            if tokio::time::timeout(Duration::from_millis(500), child.wait())
                .await
                .is_ok()
            {
                return;
            }
        }
    }
    let _ = child.kill().await;
}

fn extract_exit_status(status: Option<std::process::ExitStatus>) -> (Option<i32>, Option<String>) {
    let Some(st) = status else {
        return (None, None);
    };
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        let signal = st.signal().map(|sig| format!("SIG{sig}"));
        (st.code(), signal)
    }
    #[cfg(not(unix))]
    {
        (st.code(), None)
    }
}

fn format_exit_reason(code: Option<i32>, signal: Option<&str>, tail: &str) -> String {
    let base = if let Some(sig) = signal {
        format!("kiro-cli exited on {sig}")
    } else if let Some(c) = code {
        format!("kiro-cli exited with code {c}")
    } else {
        "kiro-cli exited".to_string()
    };
    if tail.is_empty() {
        base
    } else {
        format!("{base}: {tail}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::PermissionOption;

    #[test]
    fn spawn_config_uses_v3_flag_and_never_legacy_flags() {
        let cfg = KiroSpawnConfig::for_kiro_bin("/usr/local/bin/kiro-cli");
        assert_eq!(cfg.bin, "/usr/local/bin/kiro-cli");
        assert_eq!(cfg.args, vec!["acp", "--agent-engine", "v3"]);
        assert!(!cfg.args.iter().any(|a| a == "--agent" || a == "--model"));
    }

    #[test]
    fn permission_outcome_prefers_allow_once_never_allow_always() {
        let params = RequestPermissionParams {
            session_id: "s1".to_string(),
            tool_call: None,
            options: Some(vec![
                PermissionOption {
                    option_id: "always".to_string(),
                    name: Some("Always".to_string()),
                    kind: "allow_always".to_string(),
                },
                PermissionOption {
                    option_id: "once".to_string(),
                    name: Some("Once".to_string()),
                    kind: "allow_once".to_string(),
                },
            ]),
        };
        assert_eq!(
            permission_outcome(Some(&params)),
            PermissionOutcome::Selected {
                option_id: "once".to_string()
            }
        );

        let only_always = RequestPermissionParams {
            session_id: "s1".to_string(),
            tool_call: None,
            options: Some(vec![
                PermissionOption {
                    option_id: "always".to_string(),
                    name: None,
                    kind: "allow_always".to_string(),
                },
                PermissionOption {
                    option_id: "deny".to_string(),
                    name: None,
                    kind: "reject_once".to_string(),
                },
            ]),
        };
        assert_eq!(
            permission_outcome(Some(&only_always)),
            PermissionOutcome::Selected {
                option_id: "deny".to_string()
            }
        );

        assert_eq!(permission_outcome(None), PermissionOutcome::Cancelled);
    }
}
