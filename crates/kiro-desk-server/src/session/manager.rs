//! `SessionManager`: supervises live ACP processes, projects `ChatSummary` / `ChatDetail`,
//! manages turn lifecycle, steering, permissions, choices, branching, rewinding, checkpoint
//! revert, LRU capacity eviction, and idle cleanup.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, RwLock, Weak};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use kiro_desk_core::analytics::{ProjectLabel, UsageAnalyticsResponse, get_usage_analytics};
use kiro_desk_core::config::Config;
use kiro_desk_core::confined_file::{is_within_root, real_confine_ancestor, real_confine_to_root};
use kiro_desk_core::db::{
    ChatRow, ChatSource, Database, DbError, KiroModelRow, MessageAttachment, PermissionMode,
    ProjectRow, TurnEndingKind, TurnUsageInput, now_iso_utc,
};
use kiro_desk_core::external_sessions::{
    AdoptError, AdoptErrorCode, ExternalSessionListResponse, ExternalTranscriptResponse,
    ListExternalOptions, external_transcript, is_subagent_session, list_external_sessions,
    read_lease,
};
use kiro_desk_core::kiro_v3_files::{
    PersistedSession, STAMP_PAD_MS, SubExecution, TRANSCRIPT_PAGE_SIZE, TranscriptItem,
    delete_persisted_session, hydrate_sub_execution, hydrate_transcript, is_loadable,
    kiro_tool_name, list_sub_executions, paginate_transcript_offset, prompt_count, prompt_stamps,
    read_persisted_session, read_persisted_sessions, session_credits, v3_session_dir,
};
use kiro_desk_core::paths::{
    is_valid_chat_id, is_valid_session_id, lexical_resolve, lexical_resolve_cwd, restrict_mode,
};
use kiro_desk_core::search::{
    SearchTranscriptsOptions, SearchableChat, TranscriptSearchHit, index_chat_transcript,
    remove_chat_from_search, search_transcripts, session_messages_mtime_ms,
};
use kiro_desk_core::titles::{
    SessionTitleParts, resolve_session_title, sanitize_title, strip_attachments_line,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;
use tokio::sync::{Mutex as AsyncMutex, Notify, OnceCell, broadcast};
use tokio::task::JoinHandle;
use tracing::{error, info, warn};
use uuid::Uuid;

use crate::acp::kiro_process::DEFAULT_DISPOSE_WAIT;
use crate::acp::{
    AcpClient, AcpError, KiroProcess, KiroSpawnConfig, ProcessEvent, permission_outcome,
};
use crate::protocol::{
    AccountUsage, AgentMode, ChatDetail, ChatSummary, ChatUsageResponse, CompactionStatus,
    ElicitationResult, JsonRpcId, JsonRpcNotification, KiroCompactionStatusParams, KiroDeskEvent,
    KiroDeskEventPayload, KiroElicitationParams, KiroForkMeta, KiroMetaEnvelope,
    KiroMetadataParams, KiroSessionInputs, LastTurnStatus, ObservabilitySnapshot,
    OfficeSessionView, OfficeSnapshotResponse, PendingChoiceSummary, PendingPermission,
    PermissionOutcome, PromptContentBlock, RequestPermissionParams, SessionConfigOption,
    SessionForkParams, SessionLiveness, SessionLoadParams, SessionNewParams, SessionNewResult,
    SessionPromptParams, SubagentDetailResponse, SubagentStatus, SubagentSummary, TurnStats,
    WaitingFor, acp_methods, context_breakdown_of,
};
use crate::session::activity::{self, ActivityTracker, OfficeAgent, OfficeAgentStatus, OfficeRole};
use crate::session::event_store::{EVENT_BUFFER_SIZE, EventStore};
use crate::session::office_hub::OfficeHub;
use crate::session::turn_state::{TurnRecorder, TurnState};

/// Default grace period for a cancelled turn before killing its process.
pub const DEFAULT_CANCEL_GRACE: Duration = Duration::from_secs(10);

/// Default idle timeout before stopping an unused live process.
pub const DEFAULT_IDLE_PROCESS_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// Default interval between idle process sweeps.
pub const DEFAULT_IDLE_SWEEP_INTERVAL: Duration = Duration::from_secs(60);

const ACCOUNT_CACHE_TTL: Duration = Duration::from_secs(60);
const NOTIFY_CHANNEL_CAPACITY: usize = 256;

const MUTATING_TOOL_WORDS: &[&str] = &[
    "bash", "shell", "execute", "run", "terminal", "cmd", "command", "rm", "delete", "write",
    "edit", "patch",
];

const READ_ONLY_TOOL_WORDS: &[&str] = &[
    "read", "list", "glob", "grep", "search", "get", "view", "inspect", "find",
];

/// Determines whether a tool permission request should be held for the user under `mode`.
/// Matches `shouldPromptPermission` in `server/src/session/SessionManager.ts`.
pub fn should_prompt_permission(
    mode: PermissionMode,
    params: Option<&RequestPermissionParams>,
) -> bool {
    match mode {
        PermissionMode::Auto => false,
        PermissionMode::AskAll => true,
        PermissionMode::AskShell => {
            let title = params
                .and_then(|p| p.tool_call.as_ref())
                .and_then(|tc| tc.title.as_deref())
                .unwrap_or("");
            if has_word_match(title, MUTATING_TOOL_WORDS) {
                return true;
            }
            if !title.is_empty() && has_word_match(title, READ_ONLY_TOOL_WORDS) {
                return false;
            }
            true
        }
    }
}

fn has_word_match(text: &str, words: &[&str]) -> bool {
    text.split(|c: char| !c.is_ascii_alphabetic())
        .filter(|tok| !tok.is_empty())
        .any(|tok| words.iter().any(|w| tok.eq_ignore_ascii_case(w)))
}

#[derive(Debug, Error)]
pub enum SessionError {
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    BadRequest(String),
    #[error("{0}")]
    Forbidden(String),
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    Adopt(#[from] AdoptError),
    #[error("{0}")]
    Acp(#[from] AcpError),
    #[error("{0}")]
    Db(#[from] DbError),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

impl SessionError {
    /// Suggested HTTP status code for REST/WS route handlers.
    pub fn http_status(&self) -> u16 {
        match self {
            Self::NotFound(_) => 404,
            Self::BadRequest(_) => 400,
            Self::Forbidden(_) => 403,
            Self::Conflict(_) => 409,
            Self::Adopt(err) => err.code.http_status(),
            Self::Acp(_) => 502,
            Self::Db(_) | Self::Io(_) => 500,
        }
    }
}

/// Manager-wide notifications for WebSocket push, desktop notifications, and tray badges.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ManagerNotification {
    TurnCompleted {
        #[serde(rename = "chatId")]
        chat_id: String,
        title: String,
        #[serde(rename = "stopReason")]
        stop_reason: String,
    },
    TurnFailed {
        #[serde(rename = "chatId")]
        chat_id: String,
        title: String,
        message: String,
    },
    ChoiceWaiting {
        #[serde(rename = "chatId")]
        chat_id: String,
        title: String,
        #[serde(rename = "toolCallId")]
        tool_call_id: String,
        #[serde(rename = "choiceTitle")]
        choice_title: String,
    },
    PermissionWaiting {
        #[serde(rename = "chatId")]
        chat_id: String,
        title: String,
        permission: PendingPermission,
    },
    SessionStateChanged {
        #[serde(rename = "chatId")]
        chat_id: String,
    },
}

pub type AsyncOptionFn =
    Arc<dyn Fn() -> Pin<Box<dyn Future<Output = Option<String>> + Send>> + Send + Sync>;
pub type AsyncEffortFn = Arc<
    dyn Fn(Option<String>) -> Pin<Box<dyn Future<Output = Option<String>> + Send>> + Send + Sync,
>;

/// Configurable options for [`SessionManager`].
pub struct SessionManagerOptions {
    /// Override spawn binary/args (defaults to `config.kiro_bin acp --agent-engine v3`).
    pub spawn_config: Option<KiroSpawnConfig>,
    pub cancel_grace: Duration,
    pub idle_process_timeout: Duration,
    pub idle_sweep_interval: Duration,
    pub event_buffer_capacity: usize,
    pub default_model: Option<AsyncOptionFn>,
    pub default_agent: Option<AsyncOptionFn>,
    pub default_effort: Option<AsyncEffortFn>,
}

impl Default for SessionManagerOptions {
    fn default() -> Self {
        Self {
            spawn_config: None,
            cancel_grace: DEFAULT_CANCEL_GRACE,
            idle_process_timeout: DEFAULT_IDLE_PROCESS_TIMEOUT,
            idle_sweep_interval: DEFAULT_IDLE_SWEEP_INTERVAL,
            event_buffer_capacity: EVENT_BUFFER_SIZE,
            default_model: None,
            default_agent: None,
            default_effort: None,
        }
    }
}

/// Request options for [`SessionManager::create_chat`].
#[derive(Debug, Default, Clone)]
pub struct CreateChatOptions {
    pub cwd: Option<String>,
    pub project_id: Option<String>,
    pub agent_id: Option<String>,
    pub model_id: Option<String>,
    pub effort_level: Option<String>,
    pub fresh_workspace: bool,
    pub chat_id: Option<String>,
    pub ephemeral: bool,
}

#[derive(Debug, Clone)]
struct ForkOrigin {
    session_id: String,
    message_id: String,
}

#[derive(Debug, Clone)]
struct LastTurnTracker {
    message_id: Option<String>,
    output: bool,
    failed: bool,
}

#[derive(Debug, Clone)]
struct PendingSteer {
    text: String,
    client_id: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct ChoiceMeta {
    title: String,
    options: Vec<String>,
}

struct ActiveChoice {
    tool_call_id: String,
    request_id: JsonRpcId,
    proc: Arc<KiroProcess>,
    title: String,
    options: Vec<String>,
}

struct ActivePermission {
    rpc_id: JsonRpcId,
    proc: Arc<KiroProcess>,
    permission: PendingPermission,
}

struct SessionState {
    session_id: String,
    chat_id: String,
    cwd: PathBuf,
    agent_id: Option<String>,
    model_id: Option<String>,
    effort_level: Option<String>,
    current_mode_id: Option<String>,
    available_modes: Vec<AgentMode>,
    fork_of: Option<ForkOrigin>,
    credits: Option<f64>,
    last_turn: Option<LastTurnTracker>,
    steers: HashMap<String, PendingSteer>,
    choice_calls: HashMap<String, ChoiceMeta>,
    choice: Option<ActiveChoice>,
    pending_permission: Option<ActivePermission>,
    last_turn_status: Option<LastTurnStatus>,
    turn_stats: Option<TurnStats>,
    title: String,
    created_at: String,
    updated_at: String,
    last_activity_ms: i64,
    running: bool,
    cancel_requested: bool,
    cancel_timer: Option<JoinHandle<()>>,
    ever_live: bool,
    proc: Option<Arc<KiroProcess>>,
    reloading: bool,
    replaying: bool,
    turn_state: TurnState,
    recorder: TurnRecorder,
    activity: ActivityTracker,
    /// kiro background jobs still running in this process, by job id.
    running_jobs: HashSet<String>,
}

impl SessionState {
    fn is_idle(&self) -> bool {
        self.proc.is_some()
            && !self.running
            && !self.reloading
            && !self.turn_state.get().compacting
            && self.pending_permission.is_none()
            && self.choice.is_none()
            && self.running_jobs.is_empty()
    }

    fn is_ghost(&self, has_file: bool) -> bool {
        !has_file && self.ever_live && self.proc.is_none()
    }

    /// Keeps the office main agent named after the session's current agent mode.
    /// Returns `true` when the visible name changed.
    fn sync_agent_name(&mut self) -> bool {
        let Some(id) = self.current_mode_id.as_deref().or(self.agent_id.as_deref()) else {
            return false;
        };
        let name = self
            .available_modes
            .iter()
            .find(|mode| mode.id == id)
            .map(|mode| mode.name.clone())
            .unwrap_or_else(|| id.to_string());
        self.activity.set_main_name(&name)
    }
}

/// Live in-memory representation of an opened chat session.
pub struct Session {
    store: Arc<EventStore>,
    state: Mutex<SessionState>,
    lifecycle_lock: AsyncMutex<()>,
    reload_done: Notify,
    /// Weak handle used to sync the shared-office hub after office-affecting events.
    manager: Weak<SessionManagerInner>,
}

impl Session {
    fn new(
        session_id: String,
        chat_id: String,
        store: Arc<EventStore>,
        cwd: PathBuf,
        manager: Weak<SessionManagerInner>,
    ) -> Self {
        let now = now_iso_utc();
        let now_ms = Utc::now().timestamp_millis();
        Self {
            store,
            state: Mutex::new(SessionState {
                session_id,
                chat_id,
                cwd,
                agent_id: None,
                model_id: None,
                effort_level: None,
                current_mode_id: None,
                available_modes: Vec::new(),
                fork_of: None,
                credits: None,
                last_turn: None,
                steers: HashMap::new(),
                choice_calls: HashMap::new(),
                choice: None,
                pending_permission: None,
                last_turn_status: None,
                turn_stats: None,
                title: String::new(),
                created_at: now.clone(),
                updated_at: now,
                last_activity_ms: now_ms,
                running: false,
                cancel_requested: false,
                cancel_timer: None,
                ever_live: false,
                proc: None,
                reloading: false,
                replaying: false,
                turn_state: TurnState::new(),
                recorder: TurnRecorder::new(),
                activity: ActivityTracker::new(),
                running_jobs: HashSet::new(),
            }),
            lifecycle_lock: AsyncMutex::new(()),
            reload_done: Notify::new(),
            manager,
        }
    }

    pub fn store(&self) -> &Arc<EventStore> {
        &self.store
    }

    /// Recomputes the chat's shared-office entry when the visible state may have changed.
    fn notify_office_hub(&self, chat_id: &str) {
        if let Some(inner) = self.manager.upgrade() {
            SessionManager { inner }.sync_office_hub(chat_id);
        }
    }

    /// Appends `payload` to the store and records it in the turn log.
    fn append_payload_locked(
        &self,
        st: &mut SessionState,
        payload: KiroDeskEventPayload,
    ) -> KiroDeskEvent {
        let event = self.store.append(payload);
        let model_id = st.model_id.clone();
        st.recorder.observe(&event, model_id.as_deref());
        event
    }

    /// Applies `payload`'s turn/office effects under the held state lock and appends it.
    fn append_event_locked(
        &self,
        st: &mut SessionState,
        payload: KiroDeskEventPayload,
    ) -> KiroDeskEvent {
        st.updated_at = now_iso_utc();
        st.sync_agent_name();
        st.turn_state.apply(&payload);
        st.activity.apply_event(&payload);
        self.append_payload_locked(st, payload)
    }

    /// Appends a full office snapshot of the tracker's current projection.
    fn append_office_changed_locked(&self, st: &mut SessionState) {
        let agents = st.activity.snapshot();
        self.append_payload_locked(st, KiroDeskEventPayload::OfficeChanged { agents });
    }

    /// Applies `payload` to [`TurnState`], appends to [`EventStore`], and records in
    /// [`TurnRecorder`] atomically under lock order `state -> store`. When the office
    /// projection changes, the snapshot is appended just before the triggering event.
    fn record(&self, payload: KiroDeskEventPayload) -> KiroDeskEvent {
        let (event, chat_id, office_visible) = {
            let mut st = self.state.lock().expect("session state mutex poisoned");
            st.updated_at = now_iso_utc();
            let name_changed = st.sync_agent_name();
            st.turn_state.apply(&payload);
            let office_changed = st.activity.apply_event(&payload) || name_changed;
            let office_visible = office_changed
                || matches!(
                    payload,
                    KiroDeskEventPayload::TurnStarted { .. }
                        | KiroDeskEventPayload::TurnEnded { .. }
                        | KiroDeskEventPayload::TurnError { .. }
                        | KiroDeskEventPayload::PermissionWaiting { .. }
                        | KiroDeskEventPayload::PermissionSettled { .. }
                        | KiroDeskEventPayload::ChoiceWaiting { .. }
                        | KiroDeskEventPayload::ChoiceSettled { .. }
                        | KiroDeskEventPayload::TitleChanged { .. }
                        | KiroDeskEventPayload::OfficeChanged { .. }
                );
            if office_changed && !matches!(payload, KiroDeskEventPayload::OfficeChanged { .. }) {
                self.append_office_changed_locked(&mut st);
            }
            let event = self.append_payload_locked(&mut st, payload);
            (event, st.chat_id.clone(), office_visible)
        };
        if office_visible {
            self.notify_office_hub(&chat_id);
        }
        event
    }
}

struct SessionManagerInner {
    config: Config,
    db: Arc<Database>,
    spawn_config: KiroSpawnConfig,
    cancel_grace: Duration,
    idle_process_timeout: Duration,
    event_buffer_capacity: usize,
    default_model: Option<AsyncOptionFn>,
    default_agent: Option<AsyncOptionFn>,
    default_effort: Option<AsyncEffortFn>,
    sessions: RwLock<HashMap<String, Arc<Session>>>,
    office_hub: OfficeHub,
    notify_tx: broadcast::Sender<ManagerNotification>,
    last_models_key: Mutex<String>,
    account_cache: AsyncMutex<Option<(Instant, Option<AccountUsage>)>>,
    backfilled: OnceCell<()>,
    idle_sweep_handle: Mutex<Option<JoinHandle<()>>>,
}

/// Manages all Kiro Desk chats, ACP processes, SQLite bindings, and streaming event logs.
#[derive(Clone)]
pub struct SessionManager {
    inner: Arc<SessionManagerInner>,
}

impl SessionManager {
    pub fn new(config: Config, db: Arc<Database>) -> Self {
        Self::with_options(config, db, SessionManagerOptions::default())
    }

    pub fn with_options(config: Config, db: Arc<Database>, opts: SessionManagerOptions) -> Self {
        let spawn_config = opts
            .spawn_config
            .unwrap_or_else(|| KiroSpawnConfig::for_kiro_bin(&config.kiro_bin));
        let (notify_tx, _rx) = broadcast::channel(NOTIFY_CHANNEL_CAPACITY);

        let inner = Arc::new(SessionManagerInner {
            config,
            db,
            spawn_config,
            cancel_grace: opts.cancel_grace,
            idle_process_timeout: opts.idle_process_timeout,
            event_buffer_capacity: opts.event_buffer_capacity.max(1),
            default_model: opts.default_model,
            default_agent: opts.default_agent,
            default_effort: opts.default_effort,
            sessions: RwLock::new(HashMap::new()),
            office_hub: OfficeHub::new(),
            notify_tx,
            last_models_key: Mutex::new(String::new()),
            account_cache: AsyncMutex::new(None),
            backfilled: OnceCell::new(),
            idle_sweep_handle: Mutex::new(None),
        });

        let sweep_interval = opts.idle_sweep_interval;
        if !sweep_interval.is_zero()
            && let Ok(handle) = tokio::runtime::Handle::try_current()
        {
            let weak = Arc::downgrade(&inner);
            let task = handle.spawn(async move {
                let mut ticker = tokio::time::interval(sweep_interval);
                ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                ticker.tick().await; // skip immediate first tick
                loop {
                    ticker.tick().await;
                    let Some(mgr_inner) = weak.upgrade() else {
                        break;
                    };
                    let mgr = SessionManager { inner: mgr_inner };
                    mgr.stop_idle_processes(Utc::now().timestamp_millis());
                }
            });
            *inner
                .idle_sweep_handle
                .lock()
                .expect("idle_sweep_handle mutex poisoned") = Some(task);
        }

        Self { inner }
    }

    pub fn config(&self) -> &Config {
        &self.inner.config
    }

    pub fn db(&self) -> &Arc<Database> {
        &self.inner.db
    }

    /// Subscribes to manager-wide notifications (turn completion, permission/choice waits, state).
    pub fn subscribe_notifications(&self) -> broadcast::Receiver<ManagerNotification> {
        self.inner.notify_tx.subscribe()
    }

    /// The shared-office hub fed by live sessions and pushed over `/ws/office`.
    pub fn office_hub(&self) -> &OfficeHub {
        &self.inner.office_hub
    }

    /// Returns the chat's in-memory [`EventStore`] if opened.
    pub fn get_store(&self, chat_id: &str) -> Option<Arc<EventStore>> {
        let session_id = self.inner.db.session_id_for_chat(chat_id).ok().flatten()?;
        let map = self
            .inner
            .sessions
            .read()
            .expect("sessions rwlock poisoned");
        map.get(&session_id).map(|s| Arc::clone(&s.store))
    }

    /// Number of currently running child processes.
    pub fn live_count(&self) -> usize {
        let map = self
            .inner
            .sessions
            .read()
            .expect("sessions rwlock poisoned");
        map.values()
            .filter(|s| s.state.lock().expect("session state").proc.is_some())
            .count()
    }

    /// Stops every idle live process whose last activity exceeds `idle_process_timeout`.
    pub fn stop_idle_processes(&self, now_ms: i64) {
        let timeout_ms = self.inner.idle_process_timeout.as_millis() as i64;
        let sessions: Vec<Arc<Session>> = {
            let map = self
                .inner
                .sessions
                .read()
                .expect("sessions rwlock poisoned");
            map.values().cloned().collect()
        };
        for s in sessions {
            let stopped = {
                let mut st = s.state.lock().expect("session state");
                if st.is_idle() && now_ms - st.last_activity_ms >= timeout_ms {
                    info!(session_id = %st.session_id, "idle process stopped");
                    st.proc.take().map(|p| (p, st.chat_id.clone()))
                } else {
                    None
                }
            };
            if let Some((proc, chat_id)) = stopped {
                proc.dispose();
                self.sync_office_hub(&chat_id);
            }
        }
    }

    // -------------------------------------------------------------------------
    // Chat directories & workspace confinement
    // -------------------------------------------------------------------------

    pub fn chats_root(&self) -> PathBuf {
        self.inner.config.kiro_desk_data_dir.join("chats")
    }

    pub fn chat_dir(&self, chat_id: &str) -> PathBuf {
        self.chats_root().join(chat_id)
    }

    pub fn chat_uploads_dir(&self, chat_id: &str) -> PathBuf {
        self.chat_dir(chat_id).join("uploads")
    }

    pub fn chat_workspace_dir(&self, chat_id: &str) -> PathBuf {
        self.chat_dir(chat_id).join("workspace")
    }

    fn is_managed_workspace(&self, dir: &Path) -> bool {
        let root = self.chats_root();
        dir == root || dir.starts_with(&root)
    }

    fn create_chat_workspace(&self, chat_id: &str) -> Result<PathBuf, SessionError> {
        let dir = self.chat_workspace_dir(chat_id);
        std::fs::create_dir_all(&dir)?;
        let _ = restrict_mode(&dir, 0o700);
        Ok(dir)
    }

    async fn remove_chat_dir(&self, chat_id: &str) {
        if !is_valid_chat_id(Some(chat_id)) {
            return;
        }
        let dir = self.chat_dir(chat_id);
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }

    fn resolve_cwd(&self, input: Option<&str>) -> Result<PathBuf, SessionError> {
        let raw = input.map(str::trim).filter(|s| !s.is_empty());
        let abs = match raw {
            Some(r) => lexical_resolve(&self.inner.config.default_cwd, Path::new(r)),
            None => lexical_resolve_cwd(&self.inner.config.default_cwd),
        };
        if !is_within_root(&self.inner.config.file_root, &abs)
            || !real_confine_ancestor(&self.inner.config.file_root, &abs)
        {
            return Err(SessionError::Forbidden(format!(
                "Working directory is outside the allowed root: {}",
                abs.display()
            )));
        }
        match std::fs::metadata(&abs) {
            Ok(meta) if !meta.is_dir() => {
                return Err(SessionError::BadRequest(format!(
                    "Working directory path is a file, not a directory: {}",
                    abs.display()
                )));
            }
            Ok(_) => {}
            Err(_) => {
                std::fs::create_dir_all(&abs)?;
            }
        }
        Ok(abs)
    }

    fn existing_project_cwd(&self, cwd: &Path) -> Result<PathBuf, SessionError> {
        if !is_within_root(&self.inner.config.file_root, cwd) {
            return Err(SessionError::Forbidden(format!(
                "Working directory is outside the allowed root: {}",
                cwd.display()
            )));
        }
        let is_dir = std::fs::metadata(cwd).is_ok_and(|m| m.is_dir());
        if !is_dir {
            return Err(SessionError::BadRequest(format!(
                "Project folder no longer exists: {}",
                cwd.display()
            )));
        }
        if real_confine_to_root(&self.inner.config.file_root, cwd).is_none() {
            return Err(SessionError::Forbidden(format!(
                "Working directory is outside the allowed root: {}",
                cwd.display()
            )));
        }
        Ok(cwd.to_path_buf())
    }

    // -------------------------------------------------------------------------
    // Projects
    // -------------------------------------------------------------------------

    pub async fn list_projects(&self) -> Result<Vec<ProjectRow>, SessionError> {
        self.ensure_backfilled().await;
        Ok(self.inner.db.list_projects()?)
    }

    pub fn create_project(
        &self,
        cwd: &str,
        name: &str,
        last_used_at: Option<&str>,
    ) -> Result<ProjectRow, SessionError> {
        Ok(self.inner.db.create_project(cwd, name, last_used_at)?)
    }

    pub fn get_project(&self, project_id: &str) -> Result<Option<ProjectRow>, SessionError> {
        Ok(self.inner.db.get_project(project_id)?)
    }

    pub fn rename_project(&self, project_id: &str, name: &str) -> Result<bool, SessionError> {
        Ok(self.inner.db.rename_project(project_id, name)?)
    }

    pub fn delete_project(&self, project_id: &str) -> Result<bool, SessionError> {
        if self.inner.db.get_project(project_id)?.is_none() {
            return Ok(false);
        }
        let affected: Vec<String> = self
            .inner
            .db
            .list_chats()?
            .into_iter()
            .filter(|r| r.project_id.as_deref() == Some(project_id))
            .map(|r| r.chat_id)
            .collect();
        self.inner.db.unlink_project_chats(project_id)?;
        let removed = self.inner.db.remove_project(project_id)?;
        for chat_id in affected {
            self.sync_office_hub(&chat_id);
        }
        Ok(removed)
    }

    async fn ensure_backfilled(&self) {
        let _ = self
            .inner
            .backfilled
            .get_or_init(|| async {
                self.backfill_projects().await;
            })
            .await;
    }

    pub async fn backfill_projects(&self) {
        let Ok(all_rows) = self.inner.db.list_chats() else {
            return;
        };
        let rows: Vec<ChatRow> = all_rows
            .into_iter()
            .filter(|r| r.project_id.is_none())
            .collect();
        let sids: Vec<&str> = rows
            .iter()
            .filter_map(|r| r.session_id.as_deref())
            .collect();
        let files = read_persisted_sessions(&self.inner.config.kiro_sessions_dir, &sids);

        let mut by_cwd: HashMap<PathBuf, (Vec<String>, String)> = HashMap::new();
        for row in rows {
            let file = row.session_id.as_deref().and_then(|id| files.get(id));
            let Some(cwd_str) = row.cwd.as_deref().or_else(|| file.map(|f| f.cwd.as_str())) else {
                continue;
            };
            let abs = lexical_resolve_cwd(Path::new(cwd_str));
            let entry = by_cwd
                .entry(abs)
                .or_insert_with(|| (Vec::new(), String::new()));
            entry.0.push(row.chat_id);
            if let Some(f) = file
                && f.updated_at > entry.1
            {
                entry.1 = f.updated_at.clone();
            }
        }

        for (cwd, (chat_ids, newest)) in by_cwd {
            if self.is_managed_workspace(&cwd)
                || !is_within_root(&self.inner.config.file_root, &cwd)
            {
                continue;
            }
            if !std::fs::metadata(&cwd).is_ok_and(|m| m.is_dir()) {
                continue;
            }
            if real_confine_to_root(&self.inner.config.file_root, &cwd).is_none() {
                continue;
            }
            let name = cwd
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("root");
            let last_used = if newest.is_empty() {
                None
            } else {
                Some(newest.as_str())
            };
            let Ok(project) = self
                .inner
                .db
                .create_project(&cwd.to_string_lossy(), name, last_used)
            else {
                continue;
            };
            for chat_id in chat_ids {
                if let Ok(Some(row)) = self.inner.db.get_chat(&chat_id)
                    && row.project_id.is_none()
                {
                    let _ = self
                        .inner
                        .db
                        .set_chat_project(&chat_id, Some(&project.project_id));
                    self.sync_office_hub(&chat_id);
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // Chat Metadata Operations
    // -------------------------------------------------------------------------

    pub fn rename_chat(&self, chat_id: &str, title: &str) -> Result<(), SessionError> {
        let clean = sanitize_title(title);
        self.inner.db.set_chat_title(chat_id, &clean)?;
        if let Some(s) = self.live_session_for_chat(chat_id) {
            let mut st = s.state.lock().expect("session state");
            if !clean.is_empty() {
                st.title = clean;
            }
        }
        self.emit_state_changed(chat_id);
        Ok(())
    }

    pub fn pin_chat(&self, chat_id: &str, pinned: bool) -> Result<(), SessionError> {
        if !self.inner.db.set_chat_pinned(chat_id, pinned)? {
            return Err(SessionError::NotFound(format!("Unknown chat: {chat_id}")));
        }
        self.emit_state_changed(chat_id);
        Ok(())
    }

    pub fn archive_chat(&self, chat_id: &str, archived: bool) -> Result<(), SessionError> {
        let live = self.live_session_for_chat(chat_id);
        if archived && let Some(s) = &live {
            let st = s.state.lock().expect("session state");
            if st.running {
                return Err(SessionError::Conflict(
                    "Cannot archive a chat while a turn is running".to_string(),
                ));
            }
        }
        if !self.inner.db.set_chat_archived(chat_id, archived)? {
            return Err(SessionError::NotFound(format!("Unknown chat: {chat_id}")));
        }
        if archived && let Some(s) = live {
            let proc = s.state.lock().expect("session state").proc.take();
            if let Some(proc) = proc {
                proc.dispose();
            }
        }
        self.emit_state_changed(chat_id);
        Ok(())
    }

    pub fn set_chat_icon(&self, chat_id: &str, icon: Option<&str>) -> Result<(), SessionError> {
        if !self.inner.db.set_chat_icon(chat_id, icon)? {
            return Err(SessionError::NotFound(format!("Unknown chat: {chat_id}")));
        }
        self.emit_state_changed(chat_id);
        Ok(())
    }

    pub fn set_permission_mode(
        &self,
        chat_id: &str,
        mode: PermissionMode,
    ) -> Result<(), SessionError> {
        if self.inner.db.get_chat(chat_id)?.is_none() {
            return Err(SessionError::NotFound(format!("Unknown chat: {chat_id}")));
        }
        self.inner.db.set_chat_permission_mode(chat_id, mode)?;
        self.emit_state_changed(chat_id);
        Ok(())
    }

    pub async fn set_chat_cwd(&self, chat_id: &str, input: &str) -> Result<PathBuf, SessionError> {
        if self
            .inner
            .db
            .get_chat(chat_id)?
            .and_then(|r| r.project_id)
            .is_some()
        {
            return Err(SessionError::BadRequest(
                "This chat belongs to a project. Change the project folder instead.".to_string(),
            ));
        }
        let resolved = self.resolve_cwd(Some(input))?;
        let s = self.ensure_open(chat_id).await?;
        self.settle_reload(&s).await;

        let old_proc = {
            let mut st = s.state.lock().expect("session state");
            if st.running {
                return Err(SessionError::Conflict(
                    "Cannot change the working directory while a turn is running".to_string(),
                ));
            }
            if st.turn_state.get().compacting {
                return Err(SessionError::Conflict(
                    "Cannot change the working directory while the conversation is being compacted"
                        .to_string(),
                ));
            }
            self.inner
                .db
                .set_chat_cwd(chat_id, &resolved.to_string_lossy())?;
            if st.cwd != resolved {
                st.cwd = resolved.clone();
                info!(chat_id, cwd = %resolved.display(), "chat working directory changed");
                st.proc.take()
            } else {
                None
            }
        };
        if let Some(proc) = old_proc {
            proc.dispose();
        }
        self.emit_state_changed(chat_id);
        Ok(resolved)
    }

    pub async fn get_chat_cwd(&self, chat_id: &str) -> Result<PathBuf, SessionError> {
        let s = self.ensure_open(chat_id).await?;
        let cwd = s.state.lock().expect("session state").cwd.clone();
        Ok(cwd)
    }

    // -------------------------------------------------------------------------
    // Opening, Reloading, Wiring & Spawning ACP Processes
    // -------------------------------------------------------------------------

    /// Opens a chat's session in memory without spawning a process.
    pub async fn ensure_open(&self, chat_id: &str) -> Result<Arc<Session>, SessionError> {
        let session_id = self.session_id_of(chat_id)?;
        {
            let map = self
                .inner
                .sessions
                .read()
                .expect("sessions rwlock poisoned");
            if let Some(existing) = map.get(&session_id) {
                return Ok(Arc::clone(existing));
            }
        }

        let persisted =
            read_persisted_session(&self.inner.config.kiro_sessions_dir, &session_id)
                .ok_or_else(|| SessionError::NotFound(format!("Unknown session: {session_id}")))?;

        let effective_cwd = self
            .inner
            .db
            .get_chat_cwd(chat_id)?
            .unwrap_or_else(|| persisted.cwd.clone());
        let cwd_path = PathBuf::from(&effective_cwd);
        if !is_within_root(&self.inner.config.file_root, &cwd_path) {
            return Err(SessionError::Forbidden(format!(
                "Session working directory is outside the allowed root: {effective_cwd}"
            )));
        }

        let store = Arc::new(EventStore::with_capacity(
            chat_id,
            self.inner.event_buffer_capacity,
        ));
        let s = Arc::new(Session::new(
            session_id.clone(),
            chat_id.to_string(),
            store,
            cwd_path,
            Arc::downgrade(&self.inner),
        ));
        {
            let mut st = s.state.lock().expect("session state");
            st.title = persisted.title;
            st.agent_id = persisted.agent_id.clone();
            st.current_mode_id = persisted.agent_id;
            st.model_id = persisted.model_id;
            st.effort_level = persisted.effort_level;
            st.created_at = persisted.created_at;
            st.updated_at = persisted.updated_at;
            st.ever_live = true;
            st.sync_agent_name();
            st.turn_state
                .seed(persisted.context_usage_percentage.unwrap_or(0.0));
        }

        let mut map = self
            .inner
            .sessions
            .write()
            .expect("sessions rwlock poisoned");
        let entry = map.entry(session_id).or_insert_with(|| Arc::clone(&s));
        Ok(Arc::clone(entry))
    }

    async fn settle_reload(&self, s: &Arc<Session>) {
        loop {
            let notified = s.reload_done.notified();
            let reloading = s.state.lock().expect("session state").reloading;
            if !reloading {
                return;
            }
            notified.await;
        }
    }

    /// Restarts the session's kiro process (guarded by `is_loadable`).
    pub async fn reload_chat(&self, chat_id: &str) -> Result<ChatDetail, SessionError> {
        let s = self.ensure_open(chat_id).await?;
        let session_id = {
            let mut st = s.state.lock().expect("session state");
            if st.running {
                return Err(SessionError::Conflict(
                    "Cannot reload while a turn is running".to_string(),
                ));
            }
            if st.turn_state.get().compacting {
                return Err(SessionError::Conflict(
                    "Cannot reload while the conversation is being compacted".to_string(),
                ));
            }
            if st.reloading {
                return Err(SessionError::Conflict(
                    "A reload is already running for this session".to_string(),
                ));
            }
            st.reloading = true;
            st.session_id.clone()
        };

        let result = async {
            if !is_loadable(&self.inner.config.kiro_sessions_dir, &session_id) {
                return Err(SessionError::Conflict(
                    "kiro has not saved this session yet. Send a message first, then reload."
                        .to_string(),
                ));
            }

            // Wait for any in-flight spawn to settle, then swap out the old process.
            let old = {
                let _guard = s.lifecycle_lock.lock().await;
                let mut st = s.state.lock().expect("session state");
                st.available_modes.clear();
                st.proc.take()
            };
            if let Some(old_proc) = old {
                old_proc.dispose_and_wait(DEFAULT_DISPOSE_WAIT).await;
            }

            let _ = self.ensure_proc(&s).await?;
            {
                let mut st = s.state.lock().expect("session state");
                st.last_activity_ms = Utc::now().timestamp_millis();
                info!(session_id = %st.session_id, cwd = %st.cwd.display(), "session reloaded");
            }
            self.get_detail(chat_id).await
        }
        .await;

        {
            let mut st = s.state.lock().expect("session state");
            st.reloading = false;
        }
        s.reload_done.notify_waiters();
        self.sync_office_hub(chat_id);
        result
    }

    /// Gets or spawns the supervised [`KiroProcess`] for `s`.
    async fn ensure_proc(&self, s: &Arc<Session>) -> Result<Arc<KiroProcess>, SessionError> {
        let chat_id = s.state.lock().expect("session state").chat_id.clone();
        if self
            .inner
            .db
            .get_chat(&chat_id)?
            .is_some_and(|row| row.archived)
        {
            return Err(SessionError::Conflict(
                "Chat is archived. Unarchive it to continue.".to_string(),
            ));
        }
        {
            let st = s.state.lock().expect("session state");
            if let Some(proc) = &st.proc {
                return Ok(Arc::clone(proc));
            }
        }

        let _guard = s.lifecycle_lock.lock().await;
        {
            let st = s.state.lock().expect("session state");
            if let Some(proc) = &st.proc {
                return Ok(Arc::clone(proc));
            }
        }

        self.ensure_capacity();

        let (cwd, ever_live, fork_of, session_id, agent_id, model_id, effort_level) = {
            let st = s.state.lock().expect("session state");
            (
                st.cwd.clone(),
                st.ever_live,
                st.fork_of.clone(),
                st.session_id.clone(),
                st.agent_id.clone(),
                st.model_id.clone(),
                st.effort_level.clone(),
            )
        };

        let proc_slot: Arc<std::sync::OnceLock<Weak<KiroProcess>>> =
            Arc::new(std::sync::OnceLock::new());
        let handler_inner = Arc::downgrade(&self.inner);
        let handler_session = Arc::downgrade(s);
        let handler_proc_slot = Arc::clone(&proc_slot);

        let proc = match KiroProcess::spawn_with_handler(
            &self.inner.spawn_config,
            &cwd,
            move |client, event| {
                let Some(inner) = handler_inner.upgrade() else {
                    return;
                };
                let Some(session) = handler_session.upgrade() else {
                    return;
                };
                let proc_arc = handler_proc_slot.get().and_then(Weak::upgrade);
                let mgr = SessionManager { inner };
                mgr.handle_process_event(&session, proc_arc.as_ref(), client, event);
            },
        ) {
            Ok(proc) => proc,
            Err(err) => {
                let chat_id = s.state.lock().expect("session state").chat_id.clone();
                self.sync_office_hub(&chat_id);
                return Err(err.into());
            }
        };
        let _ = proc_slot.set(Arc::downgrade(&proc));

        let init_res: Result<SessionNewResult, SessionError> = async {
            proc.initialize().await?;
            s.state.lock().expect("session state").running_jobs.clear();
            let cwd_str = cwd.to_string_lossy().to_string();

            if ever_live {
                {
                    let mut st = s.state.lock().expect("session state");
                    st.replaying = true;
                }
                let res = proc
                    .load_session(SessionLoadParams {
                        session_id: session_id.clone(),
                        cwd: cwd_str,
                        mcp_servers: Vec::new(),
                        meta: model_id.as_ref().map(|m| KiroMetaEnvelope {
                            kiro: KiroSessionInputs {
                                mode_id: None,
                                model_id: Some(m.clone()),
                                effort_level: None,
                            },
                        }),
                    })
                    .await;
                {
                    let mut st = s.state.lock().expect("session state");
                    st.replaying = false;
                }
                let mut loaded = res?;
                if loaded.session_id.is_empty() {
                    loaded.session_id = session_id.clone();
                }
                Ok(loaded)
            } else if let Some(fork) = fork_of {
                let forked_id = proc
                    .fork_session(SessionForkParams {
                        session_id: fork.session_id,
                        cwd: cwd_str.clone(),
                        mcp_servers: Vec::new(),
                        meta: KiroMetaEnvelope {
                            kiro: KiroForkMeta {
                                message_id: fork.message_id,
                            },
                        },
                    })
                    .await?;
                {
                    let mut st = s.state.lock().expect("session state");
                    st.replaying = true;
                }
                let load_res = proc
                    .load_session(SessionLoadParams {
                        session_id: forked_id.clone(),
                        cwd: cwd_str,
                        mcp_servers: Vec::new(),
                        meta: None,
                    })
                    .await;
                {
                    let mut st = s.state.lock().expect("session state");
                    st.replaying = false;
                }
                let mut loaded = load_res?;
                loaded.session_id = forked_id;
                let applied = self
                    .apply_fork_settings(
                        &proc,
                        agent_id.as_deref(),
                        model_id.as_deref(),
                        effort_level.as_deref(),
                        loaded,
                    )
                    .await?;
                Ok(applied)
            } else {
                let inputs = KiroSessionInputs {
                    mode_id: agent_id.clone(),
                    model_id: model_id.clone(),
                    effort_level: effort_level.clone(),
                };
                let res = proc
                    .new_session(SessionNewParams {
                        cwd: cwd_str,
                        mcp_servers: Vec::new(),
                        meta: if inputs.is_empty() {
                            None
                        } else {
                            Some(KiroMetaEnvelope { kiro: inputs })
                        },
                    })
                    .await?;
                Ok(res)
            }
        }
        .await;

        let res = match init_res {
            Ok(r) => r,
            Err(err) => {
                proc.dispose();
                let chat_id = s.state.lock().expect("session state").chat_id.clone();
                self.sync_office_hub(&chat_id);
                return Err(err);
            }
        };

        self.remember_kiro_models(res.config_options.as_deref());

        let old_id_to_rekey = {
            let mut st = s.state.lock().expect("session state");
            let rekey =
                if !st.ever_live && !res.session_id.is_empty() && res.session_id != st.session_id {
                    let old = st.session_id.clone();
                    st.session_id = res.session_id.clone();
                    Some((old, res.session_id.clone()))
                } else {
                    None
                };
            st.available_modes = res.modes.available_modes;
            if !res.modes.current_mode_id.is_empty() {
                st.current_mode_id = Some(res.modes.current_mode_id.clone());
                st.agent_id = Some(res.modes.current_mode_id);
            }
            st.sync_agent_name();
            if let Some((m, e)) = session_settings(res.config_options.as_deref()) {
                if m.is_some() {
                    st.model_id = m;
                }
                st.effort_level = e;
            }
            st.ever_live = true;
            st.fork_of = None;
            st.proc = Some(Arc::clone(&proc));
            rekey
        };

        if let Some((old_id, new_id)) = old_id_to_rekey {
            let mut map = self
                .inner
                .sessions
                .write()
                .expect("sessions rwlock poisoned");
            map.remove(&old_id);
            map.insert(new_id, Arc::clone(s));
        }

        let chat_id = s.state.lock().expect("session state").chat_id.clone();
        self.sync_office_hub(&chat_id);
        Ok(proc)
    }

    /// Re-applies agent mode, model, and effort level after `session/fork` -> `session/load`.
    /// kiro starts forked sessions on `auto` with no effort and ignores `chat.modelDefaults`
    /// over ACP, so Kiro Desk sets them explicitly.
    async fn apply_fork_settings(
        &self,
        proc: &KiroProcess,
        desired_agent: Option<&str>,
        desired_model: Option<&str>,
        desired_effort: Option<&str>,
        mut res: SessionNewResult,
    ) -> Result<SessionNewResult, SessionError> {
        let got = session_settings(res.config_options.as_deref());
        let got_model = got.as_ref().and_then(|(m, _)| m.as_deref());
        let got_effort = got.as_ref().and_then(|(_, e)| e.as_deref());
        let mut changed = false;

        if let Some(agent) = desired_agent
            && !agent.is_empty()
            && res.modes.current_mode_id != agent
        {
            proc.set_mode(&res.session_id, agent).await?;
            res.modes.current_mode_id = agent.to_string();
        }
        if let Some(model) = desired_model
            && !model.is_empty()
            && got_model != Some(model)
        {
            proc.set_model(&res.session_id, model).await?;
            changed = true;
        }
        if let Some(effort) = desired_effort
            && !effort.is_empty()
            && (changed || got_effort != Some(effort))
        {
            proc.set_effort(&res.session_id, effort).await?;
            changed = true;
        }
        if changed {
            // The configOptions returned by load are stale after explicit setModel/setEffort.
            res.config_options = None;
        }
        Ok(res)
    }

    /// Evicts the least-recently-used idle live session when at `max_live_sessions`.
    /// Never evicts a session with a running turn, compaction, or pending permission/choice.
    fn ensure_capacity(&self) {
        let sessions: Vec<Arc<Session>> = {
            let map = self
                .inner
                .sessions
                .read()
                .expect("sessions rwlock poisoned");
            map.values().cloned().collect()
        };

        let mut live_count = 0usize;
        let mut victim: Option<(Arc<Session>, i64)> = None;

        for s in sessions {
            let st = s.state.lock().expect("session state");
            if st.proc.is_none() {
                continue;
            }
            live_count += 1;
            if st.is_idle()
                && victim
                    .as_ref()
                    .is_none_or(|(_, oldest)| st.last_activity_ms < *oldest)
            {
                victim = Some((Arc::clone(&s), st.last_activity_ms));
            }
        }

        if live_count < self.inner.config.max_live_sessions {
            return;
        }

        if let Some((s, _)) = victim {
            let stopped = {
                let mut st = s.state.lock().expect("session state");
                if st.is_idle() {
                    info!(session_id = %st.session_id, "idle process evicted for capacity");
                    st.proc.take().map(|p| (p, st.chat_id.clone()))
                } else {
                    None
                }
            };
            if let Some((p, chat_id)) = stopped {
                p.dispose();
                self.sync_office_hub(&chat_id);
            }
        } else {
            warn!("at capacity but all processes are busy");
        }
    }

    /// Handles all inbound ACP notifications, permission/elicitation requests, and exits.
    fn handle_process_event(
        &self,
        s: &Arc<Session>,
        proc_arc: Option<&Arc<KiroProcess>>,
        client: &Arc<AcpClient>,
        event: ProcessEvent,
    ) {
        match event {
            ProcessEvent::Notification(n) => self.handle_notification(s, n),
            ProcessEvent::PermissionRequest { id, params } => {
                self.handle_permission_request(s, proc_arc, client, id, params);
            }
            ProcessEvent::ElicitationRequest { id, params } => {
                self.handle_elicitation_request(s, proc_arc, client, id, params);
            }
            ProcessEvent::Exit { code, signal } => {
                self.handle_process_exit(s, proc_arc, code, signal);
            }
        }
    }

    fn handle_notification(&self, s: &Arc<Session>, n: JsonRpcNotification) {
        if n.method == acp_methods::KIRO_JOB_UPDATE {
            self.handle_job_update(s, n.params.as_ref());
            return;
        }

        let replayed_update = n.params.as_ref().and_then(|p| p.get("update"));
        let is_replay_flag = replayed_update
            .and_then(kiro_meta)
            .and_then(|m| m.get("replay"))
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let is_replaying = s.state.lock().expect("session state").replaying;
        if is_replaying || is_replay_flag {
            if let Some(u) = replayed_update
                && u.get("sessionUpdate").and_then(Value::as_str) == Some("session_info_update")
                && kiro_meta(u)
                    .and_then(|m| m.get("kind"))
                    .and_then(Value::as_str)
                    == Some("session_usage")
            {
                let sid = s.state.lock().expect("session state").session_id.clone();
                if let Some(payload) = session_info_event(&sid, u) {
                    if let KiroDeskEventPayload::Metadata { ref params } = payload
                        && let Some(credits) = params.session_credits
                    {
                        s.state.lock().expect("session state").credits = Some(credits);
                    }
                    s.record(payload);
                }
            }
            return;
        }

        if n.method == acp_methods::KIRO_AGENT_NOT_FOUND {
            let sid = s.state.lock().expect("session state").session_id.clone();
            warn!(session_id = %sid, detail = ?n.params, "kiro could not use the requested agent");
            return;
        }

        if n.method != acp_methods::SESSION_UPDATE {
            return;
        }
        let Some(params) = n.params.as_ref() else {
            return;
        };
        let Some(update) = params.get("update") else {
            return;
        };

        let cur_session_id = s.state.lock().expect("session state").session_id.clone();
        if let Some(msg_sid) = params.get("sessionId").and_then(Value::as_str)
            && !msg_sid.is_empty()
            && msg_sid != cur_session_id
        {
            return;
        }

        let Some(update_kind) = update.get("sessionUpdate").and_then(Value::as_str) else {
            return;
        };

        if update_kind == "session_info_update" {
            let info = kiro_meta(update);
            match info.and_then(|m| m.get("kind")).and_then(Value::as_str) {
                Some("steering_injected") => {
                    let ids: Vec<String> = info
                        .and_then(|m| m.get("messageId"))
                        .and_then(Value::as_str)
                        .map(|id| vec![id.to_string()])
                        .unwrap_or_default();
                    self.steer_settled(s, true, &ids);
                    return;
                }
                Some("steering_cleared") => {
                    let ids: Vec<String> = info
                        .and_then(|m| m.get("messageIds"))
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_default();
                    self.steer_settled(s, false, &ids);
                    return;
                }
                Some("turn_completion") => {
                    if let Some(m) = info {
                        let stats = turn_stats_of(m);
                        s.state.lock().expect("session state").turn_stats = stats;
                    }
                    return;
                }
                _ => {}
            }

            if let Some(payload) = session_info_event(&cur_session_id, update) {
                match &payload {
                    KiroDeskEventPayload::PromptId { message_id } => {
                        let mut st = s.state.lock().expect("session state");
                        if let Some(lt) = &mut st.last_turn {
                            lt.message_id = Some(message_id.clone());
                        }
                    }
                    KiroDeskEventPayload::Metadata { params } => {
                        if let Some(credits) = params.session_credits {
                            s.state.lock().expect("session state").credits = Some(credits);
                        }
                    }
                    KiroDeskEventPayload::TitleChanged { title } => {
                        let mut st = s.state.lock().expect("session state");
                        if st.title == *title {
                            return;
                        }
                        st.title = title.clone();
                    }
                    _ => {}
                }
                s.record(payload);
            }
            return;
        }

        if update_kind == "config_option_update" {
            let options: Option<Vec<SessionConfigOption>> = update
                .get("configOptions")
                .and_then(|v| serde_json::from_value(v.clone()).ok());
            self.remember_kiro_models(options.as_deref());
            let Some((new_model, new_effort)) = session_settings(options.as_deref()) else {
                return;
            };
            let changed_payload = {
                let mut st = s.state.lock().expect("session state");
                let model_id = new_model.or_else(|| st.model_id.clone());
                let effort_level = new_effort.clone();
                if model_id == st.model_id && effort_level == st.effort_level {
                    None
                } else {
                    st.model_id = model_id.clone();
                    st.effort_level = effort_level.clone();
                    Some(KiroDeskEventPayload::SettingsChanged {
                        model_id,
                        effort_level,
                    })
                }
            };
            if let Some(payload) = changed_payload {
                s.record(payload);
            }
            return;
        }

        if !matches!(
            update_kind,
            "agent_message_chunk" | "agent_thought_chunk" | "tool_call" | "tool_call_update"
        ) {
            return;
        }

        // Subagent isolation: updates tagged with `_meta.kiro.agentSubtaskId` (other than the
        // parent's own `kind == "agent-subtask"` tool call) update ONLY the chat's
        // `ActivityTracker` and NEVER enter the parent chat's EventStore as `session_update`.
        let meta = kiro_meta(update);
        let subagent_id = meta
            .and_then(|m| m.get("agentSubtaskId"))
            .and_then(Value::as_str);
        let meta_kind = meta.and_then(|m| m.get("kind")).and_then(Value::as_str);

        if let Some(sub_id) = subagent_id
            && meta_kind != Some("agent-subtask")
        {
            let changed_chat = {
                let mut st = s.state.lock().expect("session state");
                if st.activity.observe_subagent(sub_id, update) {
                    let subagents = st.activity.subagents();
                    let chat_id = st.chat_id.clone();
                    s.append_event_locked(
                        &mut st,
                        KiroDeskEventPayload::SubagentsChanged { subagents },
                    );
                    s.append_office_changed_locked(&mut st);
                    Some(chat_id)
                } else {
                    None
                }
            };
            if let Some(chat_id) = changed_chat {
                self.sync_office_hub(&chat_id);
            }
            return;
        }

        if let Some(sub_id) = subagent_id {
            self.track_subagent_call(s, sub_id, update);
        }

        // Track show_choice calls so we know which `_kiro/mcp/elicitation` requests to hold.
        if update_kind == "tool_call" {
            let title = update.get("title").and_then(Value::as_str);
            if kiro_tool_name(title, meta).is_some_and(|name| name.ends_with("show_choice"))
                && let Some(tc_id) = update.get("toolCallId").and_then(Value::as_str)
            {
                let choice_meta = extract_choice_meta(update.get("rawInput"));
                s.state
                    .lock()
                    .expect("session state")
                    .choice_calls
                    .insert(tc_id.to_string(), choice_meta);
            }
        } else if update_kind == "tool_call_update"
            && let Some(tc_id) = update.get("toolCallId").and_then(Value::as_str)
            && let Some(raw_input) = update.get("rawInput")
        {
            let parsed = extract_choice_meta(Some(raw_input));
            if !parsed.title.is_empty() || !parsed.options.is_empty() {
                let mut st = s.state.lock().expect("session state");
                if st.choice_calls.contains_key(tc_id) {
                    st.choice_calls.insert(tc_id.to_string(), parsed.clone());
                    if let Some(active) = &mut st.choice
                        && active.tool_call_id == tc_id
                    {
                        if !parsed.title.is_empty() {
                            active.title = parsed.title;
                        }
                        if !parsed.options.is_empty() {
                            active.options = parsed.options;
                        }
                    }
                }
            }
        }

        {
            let mut st = s.state.lock().expect("session state");
            if let Some(lt) = &mut st.last_turn {
                lt.output = true;
            }
            st.last_activity_ms = Utc::now().timestamp_millis();
        }
        s.record(KiroDeskEventPayload::SessionUpdate {
            update: update.clone(),
        });
    }

    /// Tracks kiro's background jobs so the idle sweep and LRU eviction never stop a
    /// process that still runs one. kiro sends `_kiro/job/update` with `status: "running"`
    /// when a command moves to the background, and again with its final status.
    fn handle_job_update(&self, s: &Arc<Session>, params: Option<&Value>) {
        let Some(p) = params else {
            return;
        };
        let Some(id) = p.get("id").and_then(Value::as_str) else {
            return;
        };
        let mut st = s.state.lock().expect("session state");
        if let Some(sid) = p.get("sessionId").and_then(Value::as_str)
            && !sid.is_empty()
            && sid != st.session_id
        {
            return;
        }
        if p.get("status").and_then(Value::as_str) == Some("running") {
            st.running_jobs.insert(id.to_string());
        } else {
            st.running_jobs.remove(id);
        }
        st.last_activity_ms = Utc::now().timestamp_millis();
    }

    fn track_subagent_call(&self, s: &Arc<Session>, subagent_id: &str, update: &Value) {
        let Some(tool_call_id) = update.get("toolCallId").and_then(Value::as_str) else {
            return;
        };
        let update_kind = update
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or("");
        let changed_chat = {
            let mut st = s.state.lock().expect("session state");
            let changed = if update_kind == "tool_call" {
                let raw_input = update.get("rawInput");
                let name = raw_input
                    .and_then(|r| r.get("name"))
                    .and_then(Value::as_str)
                    .or_else(|| update.get("title").and_then(Value::as_str))
                    .unwrap_or(subagent_id);
                let purpose = activity::subagent_purpose(raw_input);
                st.activity
                    .subagent_started(subagent_id, tool_call_id, name, purpose.as_deref())
            } else {
                match update.get("status").and_then(Value::as_str) {
                    Some("completed") => st.activity.subagent_finished(tool_call_id, true),
                    Some("failed") => st.activity.subagent_finished(tool_call_id, false),
                    _ => false,
                }
            };
            if changed {
                let subagents = st.activity.subagents();
                let chat_id = st.chat_id.clone();
                s.append_event_locked(
                    &mut st,
                    KiroDeskEventPayload::SubagentsChanged { subagents },
                );
                s.append_office_changed_locked(&mut st);
                Some(chat_id)
            } else {
                None
            }
        };
        if let Some(chat_id) = changed_chat {
            self.sync_office_hub(&chat_id);
        }
    }

    fn handle_permission_request(
        &self,
        s: &Arc<Session>,
        proc_arc: Option<&Arc<KiroProcess>>,
        client: &Arc<AcpClient>,
        rpc_id: JsonRpcId,
        params: Option<RequestPermissionParams>,
    ) {
        let (matches_proc, cancel_requested, session_id, chat_id, already_pending) = {
            let st = s.state.lock().expect("session state");
            let matches = match (st.proc.as_ref(), proc_arc) {
                (Some(cur), Some(p)) => Arc::ptr_eq(cur, p),
                _ => false,
            };
            (
                matches,
                st.cancel_requested,
                st.session_id.clone(),
                st.chat_id.clone(),
                st.pending_permission.is_some(),
            )
        };

        if !matches_proc || cancel_requested {
            client.respond(rpc_id, json!({ "outcome": PermissionOutcome::Cancelled }));
            return;
        }

        let db_chat_id = self
            .inner
            .db
            .chat_id_for_session(&session_id)
            .ok()
            .flatten()
            .unwrap_or(chat_id);
        let mode = self
            .inner
            .db
            .get_chat(&db_chat_id)
            .ok()
            .flatten()
            .map(|r| r.permission_mode)
            .unwrap_or(PermissionMode::Auto);

        if !should_prompt_permission(mode, params.as_ref()) {
            let outcome = permission_outcome(params.as_ref());
            client.respond(rpc_id, json!({ "outcome": outcome }));
            return;
        }

        if already_pending {
            client.respond(rpc_id, json!({ "outcome": PermissionOutcome::Cancelled }));
            return;
        }

        let Some(proc) = proc_arc else {
            client.respond(rpc_id, json!({ "outcome": PermissionOutcome::Cancelled }));
            return;
        };

        let permission = PendingPermission {
            request_id: rpc_id.to_string(),
            tool_call_id: params
                .as_ref()
                .and_then(|p| p.tool_call.as_ref())
                .and_then(|tc| tc.tool_call_id.clone()),
            title: params
                .as_ref()
                .and_then(|p| p.tool_call.as_ref())
                .and_then(|tc| tc.title.clone())
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "Tool permission".to_string()),
            kind: params
                .as_ref()
                .and_then(|p| p.tool_call.as_ref())
                .and_then(|tc| tc.kind.clone()),
            options: params.and_then(|p| p.options).unwrap_or_default(),
        };

        {
            let mut st = s.state.lock().expect("session state");
            st.pending_permission = Some(ActivePermission {
                rpc_id,
                proc: Arc::clone(proc),
                permission: permission.clone(),
            });
        }
        s.record(KiroDeskEventPayload::PermissionWaiting {
            permission: permission.clone(),
        });

        let title = self.notification_title(&db_chat_id);
        let _ = self
            .inner
            .notify_tx
            .send(ManagerNotification::PermissionWaiting {
                chat_id: db_chat_id,
                title,
                permission,
            });
    }

    fn handle_elicitation_request(
        &self,
        s: &Arc<Session>,
        proc_arc: Option<&Arc<KiroProcess>>,
        client: &Arc<AcpClient>,
        id: JsonRpcId,
        params: KiroElicitationParams,
    ) {
        let Some(tool_call_id) = params.tool_call_id.clone() else {
            client.respond(id, json!({ "action": "decline" }));
            return;
        };

        let elicitation_msg = params
            .elicitation
            .as_ref()
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();

        let held = {
            let mut st = s.state.lock().expect("session state");
            let matches_proc = match (st.proc.as_ref(), proc_arc) {
                (Some(cur), Some(p)) => Arc::ptr_eq(cur, p),
                _ => false,
            };
            if !matches_proc
                || !st.running
                || st.cancel_requested
                || st.choice.is_some()
                || params.session_id != st.session_id
                || !st.choice_calls.contains_key(&tool_call_id)
            {
                None
            } else if let Some(proc) = proc_arc {
                let meta = st
                    .choice_calls
                    .get(&tool_call_id)
                    .cloned()
                    .unwrap_or_default();
                let title = if meta.title.is_empty() {
                    elicitation_msg
                } else {
                    meta.title
                };
                st.choice = Some(ActiveChoice {
                    tool_call_id: tool_call_id.clone(),
                    request_id: id.clone(),
                    proc: Arc::clone(proc),
                    title: title.clone(),
                    options: meta.options,
                });
                Some((st.session_id.clone(), st.chat_id.clone(), title))
            } else {
                None
            }
        };

        let Some((session_id, fallback_chat_id, choice_title)) = held else {
            client.respond(id, json!({ "action": "decline" }));
            return;
        };

        s.record(KiroDeskEventPayload::ChoiceWaiting {
            tool_call_id: tool_call_id.clone(),
        });

        let chat_id = self
            .inner
            .db
            .chat_id_for_session(&session_id)
            .ok()
            .flatten()
            .unwrap_or(fallback_chat_id);
        let title = self.notification_title(&chat_id);
        let _ = self
            .inner
            .notify_tx
            .send(ManagerNotification::ChoiceWaiting {
                chat_id,
                title,
                tool_call_id,
                choice_title,
            });
    }

    fn handle_process_exit(
        &self,
        s: &Arc<Session>,
        proc_arc: Option<&Arc<KiroProcess>>,
        code: Option<i32>,
        signal: Option<String>,
    ) {
        let is_current = {
            let st = s.state.lock().expect("session state");
            match (st.proc.as_ref(), proc_arc) {
                (Some(cur), Some(p)) => Arc::ptr_eq(cur, p),
                _ => false,
            }
        };
        if !is_current {
            return;
        }
        self.settle_choice(s, ElicitationResult::Cancel, None);
        self.settle_permission(s, PermissionOutcome::Cancelled);
        s.record(KiroDeskEventPayload::ProcessExited { code, signal });
        let chat_id = {
            let mut st = s.state.lock().expect("session state");
            st.proc = None;
            st.running = false;
            st.running_jobs.clear();
            st.chat_id.clone()
        };
        self.emit_state_changed(&chat_id);
    }

    // -------------------------------------------------------------------------
    // Creating, Branching, Rewinding, Reverting Chats
    // -------------------------------------------------------------------------

    pub async fn create_chat(&self, opts: CreateChatOptions) -> Result<ChatDetail, SessionError> {
        let chat_id = match opts.chat_id.as_deref() {
            Some(id) if is_valid_chat_id(Some(id)) => id.to_string(),
            _ => Uuid::new_v4().to_string(),
        };

        let project = match opts.project_id.as_deref() {
            Some(pid) => {
                let p = self
                    .inner
                    .db
                    .get_project(pid)?
                    .ok_or_else(|| SessionError::NotFound(format!("Unknown project: {pid}")))?;
                Some(p)
            }
            None => None,
        };

        let cwd = if let Some(ref p) = project {
            self.existing_project_cwd(Path::new(&p.cwd))?
        } else if opts.fresh_workspace {
            self.create_chat_workspace(&chat_id)?
        } else {
            self.resolve_cwd(opts.cwd.as_deref())?
        };

        let model_id = match opts.model_id {
            Some(m) => Some(m),
            None => match &self.inner.default_model {
                Some(f) => f().await,
                None => None,
            },
        };
        let agent_id = match opts.agent_id {
            Some(a) => Some(a),
            None => match &self.inner.default_agent {
                Some(f) => f()
                    .await
                    .or_else(|| Some(self.inner.config.default_agent.clone())),
                None => Some(self.inner.config.default_agent.clone()),
            },
        };
        let effort_level = match opts.effort_level {
            Some(e) => Some(e),
            None => match &self.inner.default_effort {
                Some(f) => f(model_id.clone()).await,
                None => None,
            },
        };

        let store = Arc::new(EventStore::with_capacity(
            &chat_id,
            self.inner.event_buffer_capacity,
        ));
        let s = self
            .start_session(
                chat_id.clone(),
                store,
                cwd,
                agent_id,
                model_id,
                effort_level,
                None,
            )
            .await?;

        let real_session_id = s.state.lock().expect("session state").session_id.clone();
        self.inner.db.create_chat(&chat_id)?;
        if opts.ephemeral {
            self.inner.db.set_chat_ephemeral(&chat_id, true)?;
        }
        if let Some(ref p) = project {
            self.inner
                .db
                .set_chat_project(&chat_id, Some(&p.project_id))?;
            self.inner.db.touch_project(&p.project_id, None)?;
        }
        self.inner.db.bind_session(&chat_id, &real_session_id)?;

        let row = self
            .inner
            .db
            .get_chat(&chat_id)?
            .ok_or_else(|| SessionError::NotFound(format!("Unknown chat: {chat_id}")))?;
        self.emit_state_changed(&chat_id);
        Ok(self.build_detail(&row, Some(&s), Vec::new(), None))
    }

    #[allow(clippy::too_many_arguments)]
    async fn start_session(
        &self,
        chat_id: String,
        store: Arc<EventStore>,
        cwd: PathBuf,
        agent_id: Option<String>,
        model_id: Option<String>,
        effort_level: Option<String>,
        fork_of: Option<ForkOrigin>,
    ) -> Result<Arc<Session>, SessionError> {
        let temp_id = format!("pending-{}", Uuid::new_v4());
        let s = Arc::new(Session::new(
            temp_id.clone(),
            chat_id,
            store,
            cwd,
            Arc::downgrade(&self.inner),
        ));
        {
            let mut st = s.state.lock().expect("session state");
            st.agent_id = agent_id.clone();
            st.current_mode_id = agent_id;
            st.model_id = model_id;
            st.effort_level = effort_level;
            st.fork_of = fork_of;
            st.sync_agent_name();
        }
        {
            let mut map = self
                .inner
                .sessions
                .write()
                .expect("sessions rwlock poisoned");
            map.insert(temp_id, Arc::clone(&s));
        }

        if let Err(err) = self.ensure_proc(&s).await {
            let cur_id = s.state.lock().expect("session state").session_id.clone();
            {
                let mut map = self
                    .inner
                    .sessions
                    .write()
                    .expect("sessions rwlock poisoned");
                map.remove(&cur_id);
            }
            let proc = s.state.lock().expect("session state").proc.take();
            if let Some(p) = proc {
                p.dispose();
            }
            return Err(err);
        }
        Ok(s)
    }

    /// Creates a new chat holding this chat's conversation up to and including `message_id`.
    /// Uses `session/fork` -> `session/load` and explicitly re-applies model and effort.
    pub async fn branch_chat(
        &self,
        chat_id: &str,
        message_id: &str,
    ) -> Result<ChatDetail, SessionError> {
        let parent = self.ensure_open(chat_id).await?;
        self.settle_reload(&parent).await;

        let (parent_sid, parent_cwd, parent_agent, parent_model, parent_effort) = {
            let st = parent.state.lock().expect("session state");
            (
                st.session_id.clone(),
                st.cwd.clone(),
                st.agent_id.clone(),
                st.model_id.clone(),
                st.effort_level.clone(),
            )
        };

        let prompts = prompt_stamps(&self.inner.config.kiro_sessions_dir, &parent_sid);
        let at = prompts
            .iter()
            .position(|p| p.id == message_id)
            .ok_or_else(|| SessionError::NotFound(format!("Unknown message: {message_id}")))?;

        let branch_id = Uuid::new_v4().to_string();
        let from_dir = self.chat_dir(chat_id);
        let to_dir = self.chat_dir(&branch_id);
        let own_workspace = parent_cwd == self.chat_workspace_dir(chat_id);

        if from_dir.exists() {
            copy_dir_recursive(&from_dir, &to_dir)?;
        }

        let branch_cwd = if own_workspace {
            self.create_chat_workspace(&branch_id)?
        } else {
            parent_cwd
        };

        let store = Arc::new(EventStore::with_capacity(
            &branch_id,
            self.inner.event_buffer_capacity,
        ));
        let forked = match self
            .start_session(
                branch_id.clone(),
                store,
                branch_cwd,
                parent_agent,
                parent_model,
                parent_effort,
                Some(ForkOrigin {
                    session_id: parent_sid,
                    message_id: message_id.to_string(),
                }),
            )
            .await
        {
            Ok(s) => s,
            Err(err) => {
                self.remove_chat_dir(&branch_id).await;
                return Err(err);
            }
        };

        let forked_sid = forked
            .state
            .lock()
            .expect("session state")
            .session_id
            .clone();
        self.inner.db.create_chat(&branch_id)?;
        self.inner.db.bind_session(&branch_id, &forked_sid)?;
        self.inner
            .db
            .set_chat_branch_origin(&branch_id, Some(chat_id), Some(message_id))?;

        if let Some(parent_row) = self.inner.db.get_chat(chat_id)? {
            if let Some(pid) = parent_row.project_id {
                self.inner.db.set_chat_project(&branch_id, Some(&pid))?;
            }
            if let Some(t) = parent_row.title {
                self.inner.db.set_chat_title(&branch_id, &t)?;
            }
            if let Some(c) = parent_row.cwd
                && !own_workspace
            {
                self.inner.db.set_chat_cwd(&branch_id, &c)?;
            }
        }

        let cut_at = prompts.get(at + 1).and_then(|p| p.at_ms);
        let from_prefix = format!(
            "{}{}",
            from_dir.to_string_lossy(),
            std::path::MAIN_SEPARATOR
        );
        let from_str = from_dir.to_string_lossy().to_string();
        let to_str = to_dir.to_string_lossy().to_string();
        self.inner.db.copy_chat_history(
            chat_id,
            &branch_id,
            (at + 1) as i64,
            cut_at.map(|ms| ms - STAMP_PAD_MS),
            |p| {
                if p.starts_with(&from_prefix) {
                    format!("{to_str}{}", &p[from_str.len()..])
                } else {
                    p.to_string()
                }
            },
        )?;

        self.emit_state_changed(&branch_id);
        self.get_detail(&branch_id).await
    }

    /// Cuts this chat back to before `message_id` using `session/fork` -> `session/load`
    /// (re-applying model and effort), or a fresh session if rewinding to prompt 0.
    pub async fn rewind_chat(
        &self,
        chat_id: &str,
        message_id: &str,
    ) -> Result<ChatDetail, SessionError> {
        let s = self.ensure_open(chat_id).await?;
        self.settle_reload(&s).await;

        let (old_sid, cwd, agent_id, model_id, effort_level) = {
            let st = s.state.lock().expect("session state");
            if st.running {
                return Err(SessionError::Conflict(
                    "Cannot rewind while a turn is running".to_string(),
                ));
            }
            if st.turn_state.get().compacting {
                return Err(SessionError::Conflict(
                    "Cannot rewind while the conversation is being compacted".to_string(),
                ));
            }
            (
                st.session_id.clone(),
                st.cwd.clone(),
                st.agent_id.clone(),
                st.model_id.clone(),
                st.effort_level.clone(),
            )
        };

        let prompts = prompt_stamps(&self.inner.config.kiro_sessions_dir, &old_sid);
        let at = prompts
            .iter()
            .position(|p| p.id == message_id)
            .ok_or_else(|| SessionError::NotFound(format!("Unknown message: {message_id}")))?;

        let fork_of = if at > 0 {
            Some(ForkOrigin {
                session_id: old_sid.clone(),
                message_id: prompts[at - 1].id.clone(),
            })
        } else {
            None
        };

        let next = self
            .start_session(
                chat_id.to_string(),
                Arc::clone(&s.store),
                cwd,
                agent_id,
                model_id,
                effort_level,
                fork_of,
            )
            .await?;

        let next_sid = next.state.lock().expect("session state").session_id.clone();
        let old_proc = s.state.lock().expect("session state").proc.take();
        {
            let mut map = self
                .inner
                .sessions
                .write()
                .expect("sessions rwlock poisoned");
            map.remove(&old_sid);
        }

        let adopted = self
            .inner
            .db
            .get_chat(chat_id)?
            .is_some_and(|r| r.source == Some(ChatSource::External));
        self.inner.db.bind_session(chat_id, &next_sid)?;
        if adopted {
            self.inner.db.set_chat_source(chat_id, None)?;
        }
        let from_ts = prompts[at]
            .at_ms
            .unwrap_or_else(|| Utc::now().timestamp_millis())
            - STAMP_PAD_MS;
        self.inner
            .db
            .drop_chat_history(chat_id, at as i64, from_ts)?;

        next.record(KiroDeskEventPayload::HistoryReplaced);
        info!(chat_id, from = %old_sid, to = %next_sid, "chat rewound");

        if let Some(proc) = old_proc {
            proc.dispose_and_wait(DEFAULT_DISPOSE_WAIT).await;
        }
        if !adopted {
            self.forget_session(&old_sid);
        }
        self.emit_state_changed(chat_id);
        self.get_detail(chat_id).await
    }

    /// Reverts both conversation and workspace files to before `message_id` using kiro's
    /// checkpoint revert capability.
    pub async fn revert_to_checkpoint(
        &self,
        chat_id: &str,
        message_id: &str,
    ) -> Result<ChatDetail, SessionError> {
        let s = self.ensure_open(chat_id).await?;
        self.settle_reload(&s).await;

        let session_id = {
            let st = s.state.lock().expect("session state");
            if st.running {
                return Err(SessionError::Conflict(
                    "Cannot revert while a turn is running".to_string(),
                ));
            }
            if st.turn_state.get().compacting {
                return Err(SessionError::Conflict(
                    "Cannot revert while the conversation is being compacted".to_string(),
                ));
            }
            st.session_id.clone()
        };

        let prompts = prompt_stamps(&self.inner.config.kiro_sessions_dir, &session_id);
        let at = prompts.iter().position(|p| p.id == message_id);

        let proc = self.ensure_proc(&s).await?;
        let ok = proc.revert_to(&session_id, message_id).await?;
        if !ok {
            return Err(SessionError::Conflict(
                "Checkpoints are not available for this turn or kiro declined the revert"
                    .to_string(),
            ));
        }

        if let Some(idx) = at {
            let from_ts = prompts[idx]
                .at_ms
                .unwrap_or_else(|| Utc::now().timestamp_millis())
                - STAMP_PAD_MS;
            self.inner
                .db
                .drop_chat_history(chat_id, idx as i64, from_ts)?;
        }

        {
            let mut st = s.state.lock().expect("session state");
            st.last_activity_ms = Utc::now().timestamp_millis();
        }
        s.record(KiroDeskEventPayload::HistoryReplaced);
        info!(chat_id, session_id = %session_id, message_id, "checkpoint reverted");
        self.get_detail(chat_id).await
    }

    // -------------------------------------------------------------------------
    // Running Prompts, Steering, Cancelling, Permissions, Choices, Modes/Models
    // -------------------------------------------------------------------------

    pub async fn run_prompt(
        &self,
        chat_id: &str,
        content: Vec<PromptContentBlock>,
        attachments: Option<Vec<MessageAttachment>>,
        retry: bool,
    ) -> Result<(), SessionError> {
        let s = self.ensure_open(chat_id).await?;
        self.settle_reload(&s).await;

        {
            let mut st = s.state.lock().expect("session state");
            if st.running {
                return Err(SessionError::Conflict(
                    "A turn is already running for this session".to_string(),
                ));
            }
            st.running = true;
            st.last_activity_ms = Utc::now().timestamp_millis();
        }

        let proc = match self.ensure_proc(&s).await {
            Ok(p) => p,
            Err(err) => {
                s.state.lock().expect("session state").running = false;
                self.sync_office_hub(chat_id);
                return Err(err);
            }
        };

        if retry {
            self.drop_failed_turn(chat_id, &s, &proc).await;
        }

        let session_id = {
            let mut st = s.state.lock().expect("session state");
            st.last_turn = Some(LastTurnTracker {
                message_id: None,
                output: false,
                failed: false,
            });
            st.turn_stats = None;
            st.choice_calls.clear();
            st.session_id.clone()
        };

        let recorded_attachments = match attachments {
            Some(ref list) if !list.is_empty() => {
                let ordinal =
                    prompt_count(&self.inner.config.kiro_sessions_dir, &session_id) as i64;
                self.inner
                    .db
                    .set_message_attachments(chat_id, ordinal, list)?;
                Some(list.clone())
            }
            _ => None,
        };

        s.record(KiroDeskEventPayload::TurnStarted {
            prompt: content.clone(),
            attachments: recorded_attachments,
        });

        let mgr = self.clone();
        let chat_id_owned = chat_id.to_string();
        let session_clone = Arc::clone(&s);
        let proc_clone = Arc::clone(&proc);

        tokio::spawn(async move {
            let prompt_res = proc_clone
                .prompt(SessionPromptParams {
                    session_id: session_id.clone(),
                    prompt: content,
                })
                .await;

            match prompt_res {
                Ok(res) => {
                    let cancelled = res.stop_reason == "cancelled";
                    let (ending, stats, model_id) = {
                        let mut st = session_clone.state.lock().expect("session state");
                        let model = st.model_id.clone();
                        let end = if cancelled {
                            st.recorder.finish(
                                TurnEndingKind::Interrupted,
                                None,
                                Utc::now().timestamp_millis(),
                                model.as_deref(),
                            )
                        } else {
                            st.recorder.discard();
                            None
                        };
                        if let Some(lt) = &mut st.last_turn {
                            lt.failed = cancelled;
                        }
                        st.last_turn_status = Some(if cancelled {
                            LastTurnStatus::Interrupted
                        } else {
                            LastTurnStatus::Ok
                        });
                        let stats = st.turn_stats.take();
                        (end, stats, model)
                    };

                    if let Some(e) = ending {
                        mgr.save_ending(&chat_id_owned, &e);
                    }
                    mgr.drop_steers(&session_clone, &proc_clone).await;
                    mgr.settle_choice(&session_clone, ElicitationResult::Cancel, None);
                    mgr.settle_permission(&session_clone, PermissionOutcome::Cancelled);

                    session_clone.record(KiroDeskEventPayload::TurnEnded {
                        stop_reason: res.stop_reason.clone(),
                        stats: stats.clone(),
                    });

                    // Persist turn usage metrics.
                    let project_id = mgr
                        .inner
                        .db
                        .get_chat(&chat_id_owned)
                        .ok()
                        .flatten()
                        .and_then(|r| r.project_id);
                    let usage_entry = TurnUsageInput {
                        chat_id: chat_id_owned.clone(),
                        project_id,
                        model_id,
                        credits: stats.as_ref().and_then(|st| st.credits).unwrap_or(0.0),
                        elapsed_ms: stats.as_ref().and_then(|st| st.elapsed_ms).unwrap_or(0),
                        created_at: None,
                    };
                    if let Err(err) = mgr.inner.db.record_turn_usage(&usage_entry) {
                        warn!(%err, chat_id = %chat_id_owned, "could not record turn usage");
                    }

                    let title = mgr.notification_title(&chat_id_owned);
                    let _ = mgr
                        .inner
                        .notify_tx
                        .send(ManagerNotification::TurnCompleted {
                            chat_id: chat_id_owned.clone(),
                            title,
                            stop_reason: res.stop_reason,
                        });
                    mgr.reindex_chat(&chat_id_owned, &session_id);
                }
                Err(err) => {
                    let cancel_requested = {
                        let mut st = session_clone.state.lock().expect("session state");
                        if let Some(lt) = &mut st.last_turn {
                            lt.failed = true;
                        }
                        st.turn_stats = None;
                        st.cancel_requested
                    };

                    mgr.drop_steers(&session_clone, &proc_clone).await;
                    mgr.settle_choice(&session_clone, ElicitationResult::Cancel, None);
                    mgr.settle_permission(&session_clone, PermissionOutcome::Cancelled);

                    if cancel_requested {
                        let ending = {
                            let mut st = session_clone.state.lock().expect("session state");
                            st.last_turn_status = Some(LastTurnStatus::Interrupted);
                            let model = st.model_id.clone();
                            st.recorder.finish(
                                TurnEndingKind::Interrupted,
                                None,
                                Utc::now().timestamp_millis(),
                                model.as_deref(),
                            )
                        };
                        if let Some(e) = ending {
                            mgr.save_ending(&chat_id_owned, &e);
                        }
                        session_clone.record(KiroDeskEventPayload::TurnEnded {
                            stop_reason: "cancelled".to_string(),
                            stats: None,
                        });
                    } else {
                        let err_msg = err.to_string();
                        let tail = proc_clone.stderr_tail();
                        let full_message = if !tail.is_empty() && !err_msg.contains(&tail) {
                            format!("{err_msg}\n\nkiro-cli output:\n{tail}")
                        } else {
                            err_msg
                        };
                        error!(%err, session_id = %session_id, "prompt turn failed");

                        let ending = {
                            let mut st = session_clone.state.lock().expect("session state");
                            st.last_turn_status = Some(LastTurnStatus::Failed);
                            let model = st.model_id.clone();
                            st.recorder.finish(
                                TurnEndingKind::Failed,
                                Some(full_message.clone()),
                                Utc::now().timestamp_millis(),
                                model.as_deref(),
                            )
                        };
                        if let Some(e) = ending {
                            mgr.save_ending(&chat_id_owned, &e);
                        }
                        session_clone.record(KiroDeskEventPayload::TurnError {
                            message: full_message.clone(),
                        });
                        let title = mgr.notification_title(&chat_id_owned);
                        let _ = mgr.inner.notify_tx.send(ManagerNotification::TurnFailed {
                            chat_id: chat_id_owned.clone(),
                            title,
                            message: full_message,
                        });
                    }
                }
            }

            // Always finalize turn state and subagents.
            {
                let mut st = session_clone.state.lock().expect("session state");
                st.cancel_requested = false;
                if let Some(timer) = st.cancel_timer.take() {
                    timer.abort();
                }
                st.running = false;
                st.last_activity_ms = Utc::now().timestamp_millis();
                if st.activity.subagents_turn_ended() {
                    let subagents = st.activity.subagents();
                    session_clone.append_event_locked(
                        &mut st,
                        KiroDeskEventPayload::SubagentsChanged { subagents },
                    );
                    session_clone.append_office_changed_locked(&mut st);
                }
            }
            mgr.emit_state_changed(&chat_id_owned);
        });

        Ok(())
    }

    /// Sends a message into the running turn (or answers a waiting `show_choice` call).
    pub async fn steer(
        &self,
        chat_id: &str,
        text: &str,
        client_id: Option<String>,
    ) -> Result<(), SessionError> {
        let message = text.trim().to_string();
        if message.is_empty() {
            return Err(SessionError::BadRequest("The message is empty".to_string()));
        }
        let s = self
            .live_session_for_chat(chat_id)
            .ok_or_else(|| SessionError::Conflict("No turn is running".to_string()))?;

        let (proc, session_id, has_choice) = {
            let st = s.state.lock().expect("session state");
            let Some(proc) = st.proc.as_ref() else {
                return Err(SessionError::Conflict("No turn is running".to_string()));
            };
            if !st.running || st.cancel_requested {
                return Err(SessionError::Conflict("No turn is running".to_string()));
            }
            (Arc::clone(proc), st.session_id.clone(), st.choice.is_some())
        };

        if has_choice {
            let mut content = BTreeMap::new();
            content.insert("answer".to_string(), message);
            self.settle_choice(&s, ElicitationResult::Accept { content }, client_id);
            return Ok(());
        }

        let id = Uuid::new_v4().to_string();
        let entry = PendingSteer {
            text: message.clone(),
            client_id,
        };
        {
            let mut st = s.state.lock().expect("session state");
            st.steers.insert(id.clone(), entry.clone());
        }

        match proc.steer(&session_id, &message, &id).await {
            Ok(kiro_id) => {
                if let Some(kid) = kiro_id
                    && kid != id
                {
                    let mut st = s.state.lock().expect("session state");
                    if let Some(e) = st.steers.remove(&id) {
                        st.steers.insert(kid, e);
                    }
                }
                Ok(())
            }
            Err(err) => {
                s.state.lock().expect("session state").steers.remove(&id);
                Err(SessionError::Acp(err))
            }
        }
    }

    fn steer_settled(&self, s: &Arc<Session>, injected: bool, ids: &[String]) {
        let mut payloads = Vec::new();
        {
            let mut st = s.state.lock().expect("session state");
            for raw in ids {
                if raw.is_empty() {
                    continue;
                }
                let key = if st.steers.contains_key(raw) {
                    raw.clone()
                } else {
                    raw.strip_prefix("steer-").unwrap_or(raw).to_string()
                };
                let Some(entry) = st.steers.remove(&key) else {
                    continue;
                };
                if injected && let Some(lt) = &mut st.last_turn {
                    lt.output = true;
                }
                payloads.push(if injected {
                    KiroDeskEventPayload::SteerInjected {
                        text: entry.text,
                        client_id: entry.client_id,
                    }
                } else {
                    KiroDeskEventPayload::SteerDropped {
                        text: entry.text,
                        client_id: entry.client_id,
                    }
                });
            }
        }
        for payload in payloads {
            s.record(payload);
        }
    }

    async fn drop_steers(&self, s: &Arc<Session>, proc: &KiroProcess) {
        let (session_id, remaining): (String, Vec<String>) = {
            let st = s.state.lock().expect("session state");
            if st.steers.is_empty() {
                return;
            }
            (st.session_id.clone(), st.steers.keys().cloned().collect())
        };
        let _ = proc.clear_steers(&session_id).await;
        self.steer_settled(s, false, &remaining);
    }

    async fn drop_failed_turn(&self, chat_id: &str, s: &Arc<Session>, proc: &KiroProcess) {
        let (session_id, msg_id) = {
            let mut st = s.state.lock().expect("session state");
            let Some(last) = st.last_turn.as_ref() else {
                return;
            };
            if !last.failed || last.output {
                return;
            }
            let Some(mid) = last.message_id.clone() else {
                return;
            };
            let sid = st.session_id.clone();
            st.last_turn = None;
            (sid, mid)
        };

        let stamps = prompt_stamps(&self.inner.config.kiro_sessions_dir, &session_id);
        let Some(ordinal) = stamps.iter().position(|p| p.id == msg_id) else {
            return;
        };
        match proc.revert_to(&session_id, &msg_id).await {
            Ok(true) => {
                let from_ts = stamps[ordinal]
                    .at_ms
                    .unwrap_or_else(|| Utc::now().timestamp_millis())
                    - STAMP_PAD_MS;
                let _ = self
                    .inner
                    .db
                    .drop_chat_history(chat_id, ordinal as i64, from_ts);
                s.record(KiroDeskEventPayload::HistoryReplaced);
                info!(chat_id, message_id = %msg_id, "failed turn removed before its retry");
            }
            Ok(false) => {}
            Err(err) => {
                warn!(%err, chat_id, "could not remove the failed turn before its retry");
            }
        }
    }

    /// Answers a held `show_choice` elicitation (empty answer declines/skips).
    pub fn answer_choice(
        &self,
        chat_id: &str,
        tool_call_id: &str,
        answer: &str,
    ) -> Result<(), SessionError> {
        let s = self.live_session_for_chat(chat_id).ok_or_else(|| {
            SessionError::Conflict("That question is no longer waiting for an answer".to_string())
        })?;
        let matches = {
            let st = s.state.lock().expect("session state");
            st.choice
                .as_ref()
                .is_some_and(|c| c.tool_call_id == tool_call_id)
        };
        if !matches {
            return Err(SessionError::Conflict(
                "That question is no longer waiting for an answer".to_string(),
            ));
        }
        let trimmed = answer.trim();
        let result = if trimmed.is_empty() {
            ElicitationResult::Decline
        } else {
            let mut content = BTreeMap::new();
            content.insert("answer".to_string(), trimmed.to_string());
            ElicitationResult::Accept { content }
        };
        self.settle_choice(&s, result, None);
        self.emit_state_changed(chat_id);
        Ok(())
    }

    fn settle_choice(
        &self,
        s: &Arc<Session>,
        result: ElicitationResult,
        client_id: Option<String>,
    ) {
        let taken = {
            let mut st = s.state.lock().expect("session state");
            let choice = st.choice.take();
            let proc_alive = match (st.proc.as_ref(), choice.as_ref()) {
                (Some(cur), Some(c)) => Arc::ptr_eq(cur, &c.proc),
                _ => false,
            };
            choice.map(|c| (c, proc_alive))
        };
        let Some((choice, proc_alive)) = taken else {
            return;
        };
        if proc_alive {
            choice.proc.answer_elicitation(choice.request_id, result);
        }
        s.record(KiroDeskEventPayload::ChoiceSettled {
            tool_call_id: choice.tool_call_id,
            client_id,
        });
    }

    /// Answers or cancels a held permission request. Returns `true` if a matching request was settled.
    pub fn answer_permission(
        &self,
        chat_id: &str,
        request_id: &str,
        option_id: Option<String>,
        cancelled: bool,
    ) -> bool {
        let Some(s) = self.live_session_for_chat(chat_id) else {
            return false;
        };
        let matches = {
            let st = s.state.lock().expect("session state");
            st.pending_permission
                .as_ref()
                .is_some_and(|p| p.permission.request_id == request_id)
        };
        if !matches {
            return false;
        }
        let outcome = match option_id {
            Some(opt) if !cancelled && !opt.is_empty() => {
                PermissionOutcome::Selected { option_id: opt }
            }
            _ => PermissionOutcome::Cancelled,
        };
        self.settle_permission(&s, outcome);
        self.emit_state_changed(chat_id);
        true
    }

    fn settle_permission(&self, s: &Arc<Session>, outcome: PermissionOutcome) {
        let taken = {
            let mut st = s.state.lock().expect("session state");
            let pending = st.pending_permission.take();
            let proc_alive = match (st.proc.as_ref(), pending.as_ref()) {
                (Some(cur), Some(p)) => Arc::ptr_eq(cur, &p.proc),
                _ => false,
            };
            pending.map(|p| (p, proc_alive))
        };
        let Some((pending, proc_alive)) = taken else {
            return;
        };
        if proc_alive {
            pending.proc.answer_permission(pending.rpc_id, outcome);
        }
        s.record(KiroDeskEventPayload::PermissionSettled {
            request_id: pending.permission.request_id,
        });
    }

    /// Requests cancellation of the active turn, settling any held choice/permission and
    /// arming a grace timer that kills the process if kiro fails to terminate the turn.
    pub fn cancel(&self, chat_id: &str) {
        let Some(s) = self.live_session_for_chat(chat_id) else {
            return;
        };
        let (proc, session_id) = {
            let st = s.state.lock().expect("session state");
            let Some(proc) = st.proc.as_ref() else {
                return;
            };
            (Arc::clone(proc), st.session_id.clone())
        };

        self.settle_choice(&s, ElicitationResult::Cancel, None);
        self.settle_permission(&s, PermissionOutcome::Cancelled);
        proc.cancel(&session_id);

        let should_arm_timer = {
            let mut st = s.state.lock().expect("session state");
            if !st.running {
                return;
            }
            st.cancel_requested = true;
            st.turn_state.set_cancelling();
            st.cancel_timer.is_none()
        };

        if should_arm_timer {
            let grace = self.inner.cancel_grace;
            let session_weak = Arc::downgrade(&s);
            let proc_clone = Arc::clone(&proc);
            let timer = tokio::spawn(async move {
                tokio::time::sleep(grace).await;
                let Some(sess) = session_weak.upgrade() else {
                    return;
                };
                let should_kill = {
                    let mut st = sess.state.lock().expect("session state");
                    st.cancel_timer = None;
                    st.running
                        && st
                            .proc
                            .as_ref()
                            .is_some_and(|cur| Arc::ptr_eq(cur, &proc_clone))
                };
                if should_kill {
                    warn!(
                        session_id = %session_id,
                        grace_ms = grace.as_millis() as u64,
                        "turn did not end after cancel; killing kiro-cli"
                    );
                    proc_clone.dispose();
                }
            });
            let mut st = s.state.lock().expect("session state");
            st.cancel_timer = Some(timer);
        }
    }

    pub async fn set_mode(&self, chat_id: &str, mode_id: &str) -> Result<(), SessionError> {
        let s = self.ensure_open(chat_id).await?;
        self.settle_reload(&s).await;
        let proc = self.ensure_proc(&s).await?;
        let sid = s.state.lock().expect("session state").session_id.clone();
        proc.set_mode(&sid, mode_id).await?;
        {
            let mut st = s.state.lock().expect("session state");
            st.current_mode_id = Some(mode_id.to_string());
            st.agent_id = Some(mode_id.to_string());
            st.last_activity_ms = Utc::now().timestamp_millis();
            if st.sync_agent_name() {
                s.append_office_changed_locked(&mut st);
            }
        }
        self.emit_state_changed(chat_id);
        Ok(())
    }

    pub async fn set_model(&self, chat_id: &str, model_id: &str) -> Result<(), SessionError> {
        let s = self.ensure_open(chat_id).await?;
        self.settle_reload(&s).await;
        let proc = self.ensure_proc(&s).await?;
        let sid = s.state.lock().expect("session state").session_id.clone();
        proc.set_model(&sid, model_id).await?;
        {
            let mut st = s.state.lock().expect("session state");
            st.model_id = Some(model_id.to_string());
            st.last_activity_ms = Utc::now().timestamp_millis();
        }
        self.emit_state_changed(chat_id);
        Ok(())
    }

    pub async fn set_effort(&self, chat_id: &str, effort_level: &str) -> Result<(), SessionError> {
        let s = self.ensure_open(chat_id).await?;
        self.settle_reload(&s).await;
        let proc = self.ensure_proc(&s).await?;
        let sid = s.state.lock().expect("session state").session_id.clone();
        proc.set_effort(&sid, effort_level).await?;
        {
            let mut st = s.state.lock().expect("session state");
            st.effort_level = Some(effort_level.to_string());
            st.last_activity_ms = Utc::now().timestamp_millis();
        }
        self.emit_state_changed(chat_id);
        Ok(())
    }

    pub async fn exec_command(&self, chat_id: &str, command: &str) -> Result<(), SessionError> {
        if command.trim_start_matches('/') != "compact" {
            return Err(SessionError::BadRequest(format!(
                "Unsupported command: {command}"
            )));
        }
        let s = self.ensure_open(chat_id).await?;
        self.settle_reload(&s).await;
        if s.state
            .lock()
            .expect("session state")
            .turn_state
            .get()
            .compacting
        {
            return Err(SessionError::Conflict(
                "The conversation is already being compacted".to_string(),
            ));
        }
        let proc = self.ensure_proc(&s).await?;
        let session_id = {
            let mut st = s.state.lock().expect("session state");
            st.last_activity_ms = Utc::now().timestamp_millis();
            st.session_id.clone()
        };

        let make_status = |kind: &str| KiroDeskEventPayload::Compaction {
            params: KiroCompactionStatusParams {
                session_id: session_id.clone(),
                status: CompactionStatus {
                    status_type: kind.to_string(),
                },
                summary: None,
            },
        };

        s.record(make_status("started"));
        let session_clone = Arc::clone(&s);
        let proc_clone = Arc::clone(&proc);
        let sid_clone = session_id.clone();
        tokio::spawn(async move {
            let res = proc_clone.compact(&sid_clone).await;
            let still_compacting = {
                let st = session_clone.state.lock().expect("session state");
                st.turn_state.get().compacting
                    && st
                        .proc
                        .as_ref()
                        .is_some_and(|cur| Arc::ptr_eq(cur, &proc_clone))
            };
            if still_compacting {
                match res {
                    Ok(()) => {
                        session_clone.record(KiroDeskEventPayload::Compaction {
                            params: KiroCompactionStatusParams {
                                session_id: sid_clone,
                                status: CompactionStatus {
                                    status_type: "completed".to_string(),
                                },
                                summary: None,
                            },
                        });
                    }
                    Err(err) => {
                        warn!(%err, session_id = %sid_clone, "compaction failed");
                        session_clone.record(KiroDeskEventPayload::Compaction {
                            params: KiroCompactionStatusParams {
                                session_id: sid_clone,
                                status: CompactionStatus {
                                    status_type: "failed".to_string(),
                                },
                                summary: None,
                            },
                        });
                    }
                }
            }
        });
        Ok(())
    }

    pub async fn get_usage(&self, chat_id: &str) -> Result<ChatUsageResponse, SessionError> {
        let s = self.ensure_open(chat_id).await?;
        self.settle_reload(&s).await;
        let proc = self.ensure_proc(&s).await?;
        let (session_id, live_credits) = {
            let mut st = s.state.lock().expect("session state");
            st.last_activity_ms = Utc::now().timestamp_millis();
            (st.session_id.clone(), st.credits)
        };

        let raw_bd = proc.context_breakdown(&session_id).await.ok().flatten();
        let account = self.account_usage(&proc).await;
        let filed = session_credits(&self.inner.config.kiro_sessions_dir, &session_id);

        if let Some(bd) = context_breakdown_of(raw_bd.as_ref()) {
            s.record(KiroDeskEventPayload::Metadata {
                params: KiroMetadataParams {
                    session_id,
                    context_usage_percentage: None,
                    context_breakdown: Some(bd),
                    session_credits: None,
                },
            });
        }

        let credits = if live_credits.is_some() || filed.is_some() {
            Some(live_credits.unwrap_or(0.0).max(filed.unwrap_or(0.0)))
        } else {
            None
        };

        Ok(ChatUsageResponse { credits, account })
    }

    async fn account_usage(&self, proc: &KiroProcess) -> Option<AccountUsage> {
        let mut cache = self.inner.account_cache.lock().await;
        if let Some((at, ref val)) = *cache
            && at.elapsed() < ACCOUNT_CACHE_TTL
        {
            return val.clone();
        }
        let raw = proc.account_usage().await.ok();
        let parsed = raw.as_ref().and_then(account_usage_of);
        *cache = Some((Instant::now(), parsed.clone()));
        parsed
    }

    // -------------------------------------------------------------------------
    // Summary & Detail Projections (Single source of truth)
    // -------------------------------------------------------------------------

    fn title_of(
        &self,
        chat: &ChatRow,
        kiro_title: Option<&str>,
        first_prompt: Option<&str>,
        cwd: &Path,
    ) -> String {
        let folder = if self.is_managed_workspace(cwd) {
            None
        } else {
            cwd.file_name().and_then(|n| n.to_str())
        };
        resolve_session_title(SessionTitleParts {
            override_title: chat.title.as_deref(),
            kiro_title,
            first_prompt,
            folder,
        })
    }

    /// The single place where a [`ChatSummary`] is assembled, combining SQLite metadata,
    /// live in-memory session state, and kiro's persisted session files.
    pub fn summary_of(
        &self,
        chat: &ChatRow,
        live: Option<&Arc<Session>>,
        persisted: Option<&PersistedSession>,
        transcript: Option<&[TranscriptItem]>,
    ) -> ChatSummary {
        let live_view = live.map(|s| {
            let st = s.state.lock().expect("session state");
            LiveSummaryView {
                session_id: st.session_id.clone(),
                cwd: st.cwd.clone(),
                title: st.title.clone(),
                created_at: st.created_at.clone(),
                updated_at: st.updated_at.clone(),
                has_proc: st.proc.is_some(),
                agent_id: st.agent_id.clone(),
                model_id: st.model_id.clone(),
                effort_level: st.effort_level.clone(),
                running: st.running,
                last_turn_status: st.last_turn_status,
                snap: st.turn_state.get(),
                pending_permission: st.pending_permission.as_ref().map(|p| p.permission.clone()),
                pending_choice: st.choice.as_ref().map(|c| PendingChoiceSummary {
                    tool_call_id: c.tool_call_id.clone(),
                    title: c.title.clone(),
                    options: c.options.clone(),
                }),
            }
        });

        let cwd_str = live_view
            .as_ref()
            .map(|l| l.cwd.to_string_lossy().to_string())
            .or_else(|| chat.cwd.clone())
            .or_else(|| persisted.map(|p| p.cwd.clone()))
            .unwrap_or_else(|| self.inner.config.default_cwd.to_string_lossy().to_string());

        let waiting_for = live_view.as_ref().and_then(|l| {
            if l.snap.waiting_permission.is_some() {
                Some(WaitingFor::Permission)
            } else if l.snap.waiting_choice.is_some() {
                Some(WaitingFor::Choice)
            } else {
                None
            }
        });

        let last_turn_status =
            if let Some(status) = live_view.as_ref().and_then(|l| l.last_turn_status) {
                Some(status)
            } else if let Ok(Some(last_ending)) = self.inner.db.last_turn_ending(&chat.chat_id) {
                let persisted_ms = persisted
                    .and_then(|p| DateTime::parse_from_rfc3339(&p.updated_at).ok())
                    .map(|dt| dt.timestamp_millis());
                if persisted_ms.is_none_or(|pms| last_ending.ended_at >= pms - STAMP_PAD_MS) {
                    Some(match last_ending.kind {
                        TurnEndingKind::Failed => LastTurnStatus::Failed,
                        TurnEndingKind::Interrupted => LastTurnStatus::Interrupted,
                    })
                } else {
                    persisted.map(|_| LastTurnStatus::Ok)
                }
            } else {
                persisted.map(|_| LastTurnStatus::Ok)
            };

        let kiro_title = live_view
            .as_ref()
            .map(|l| l.title.as_str())
            .filter(|t| !t.is_empty())
            .or_else(|| persisted.map(|p| p.title.as_str()));
        let first_prompt = transcript.and_then(first_prompt_text);

        let now = now_iso_utc();
        let created_at = persisted
            .map(|p| p.created_at.clone())
            .or_else(|| live_view.as_ref().map(|l| l.created_at.clone()))
            .unwrap_or_else(|| now.clone());
        let updated_at = match (&live_view, persisted) {
            (Some(l), Some(p)) => newer_of(&p.updated_at, &l.updated_at),
            (Some(l), None) => l.updated_at.clone(),
            (None, Some(p)) => p.updated_at.clone(),
            (None, None) => now,
        };

        let context_usage_percentage = live_view
            .as_ref()
            .map(|l| l.snap.context_usage_percentage)
            .filter(|&v| v > 0.0)
            .or_else(|| persisted.and_then(|p| p.context_usage_percentage));

        ChatSummary {
            chat_id: chat.chat_id.clone(),
            project_id: chat.project_id.clone(),
            session_id: live_view
                .as_ref()
                .map(|l| l.session_id.clone())
                .or_else(|| chat.session_id.clone()),
            title: self.title_of(chat, kiro_title, first_prompt, Path::new(&cwd_str)),
            cwd: cwd_str,
            git_branch: None,
            created_at,
            updated_at,
            liveness: if live_view.as_ref().is_some_and(|l| l.has_proc) {
                SessionLiveness::Live
            } else {
                SessionLiveness::Dormant
            },
            agent_id: live_view
                .as_ref()
                .and_then(|l| l.agent_id.clone())
                .or_else(|| persisted.and_then(|p| p.agent_id.clone())),
            model_id: live_view
                .as_ref()
                .and_then(|l| l.model_id.clone())
                .or_else(|| persisted.and_then(|p| p.model_id.clone())),
            effort_level: match &live_view {
                Some(l) => l.effort_level.clone(),
                None => persisted.and_then(|p| p.effort_level.clone()),
            },
            running: live_view.as_ref().is_some_and(|l| l.running),
            pinned: chat.pinned,
            archived: chat.archived,
            icon: chat.icon.clone(),
            source: chat.source,
            context_usage_percentage,
            permission_mode: Some(chat.permission_mode),
            waiting_for,
            last_turn_status,
            parent_chat_id: chat.parent_chat_id.clone(),
            branched_from_message_id: chat.branched_from_message_id.clone(),
            ephemeral: if chat.ephemeral { Some(true) } else { None },
            pending_permission: live_view
                .as_ref()
                .and_then(|l| l.pending_permission.clone()),
            pending_choice: live_view.as_ref().and_then(|l| l.pending_choice.clone()),
        }
    }

    pub async fn list_chats(&self) -> Result<Vec<ChatSummary>, SessionError> {
        self.ensure_backfilled().await;
        let rows = self.inner.db.list_chats()?;
        let session_ids: Vec<&str> = rows
            .iter()
            .filter_map(|r| r.session_id.as_deref())
            .collect();
        let files = read_persisted_sessions(&self.inner.config.kiro_sessions_dir, &session_ids);

        let mut ghosts = Vec::new();
        let mut out = Vec::new();

        {
            let map = self
                .inner
                .sessions
                .read()
                .expect("sessions rwlock poisoned");
            for row in &rows {
                let live = row.session_id.as_deref().and_then(|id| map.get(id));
                let persisted = row.session_id.as_deref().and_then(|id| files.get(id));
                if let Some(s) = live
                    && s.state
                        .lock()
                        .expect("session state")
                        .is_ghost(persisted.is_some())
                {
                    let sid = s.state.lock().expect("session state").session_id.clone();
                    ghosts.push(sid);
                    continue;
                }
                if persisted.is_none() && live.is_none() {
                    continue;
                }
                out.push(self.summary_of(row, live, persisted, None));
            }
        }

        for sid in ghosts {
            self.evict(&sid);
        }

        out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        Ok(out)
    }

    pub async fn get_chat(&self, chat_id: &str) -> Result<ChatDetail, SessionError> {
        self.get_detail(chat_id).await
    }

    pub async fn get_detail(&self, chat_id: &str) -> Result<ChatDetail, SessionError> {
        let chat = self
            .inner
            .db
            .get_chat(chat_id)?
            .ok_or_else(|| SessionError::NotFound(format!("Unknown chat: {chat_id}")))?;
        let session_id = chat.session_id.as_deref();

        let transcript = match session_id {
            Some(sid) => self.hydrate(chat_id, sid)?,
            None => Vec::new(),
        };
        let persisted = session_id
            .and_then(|sid| read_persisted_session(&self.inner.config.kiro_sessions_dir, sid));
        let live = session_id.and_then(|sid| {
            self.inner
                .sessions
                .read()
                .expect("sessions rwlock poisoned")
                .get(sid)
                .cloned()
        });

        if live.is_none() && persisted.is_none() {
            return Err(SessionError::NotFound(format!("Unknown chat: {chat_id}")));
        }

        Ok(self.build_detail(&chat, live.as_ref(), transcript, persisted.as_ref()))
    }

    pub fn get_transcript_page(
        &self,
        chat_id: &str,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<TranscriptItem>, SessionError> {
        let session_id = self.session_id_of(chat_id)?;
        let transcript = self.hydrate(chat_id, &session_id)?;
        Ok(paginate_transcript_offset(&transcript, offset, limit))
    }

    fn build_detail(
        &self,
        chat: &ChatRow,
        live: Option<&Arc<Session>>,
        hydrated: Vec<TranscriptItem>,
        persisted: Option<&PersistedSession>,
    ) -> ChatDetail {
        let summary = self.summary_of(chat, live, persisted, Some(&hydrated));
        let (transcript, head) = resume_point(live, hydrated);
        let total = transcript.len();
        let page = if total > TRANSCRIPT_PAGE_SIZE {
            transcript[total - TRANSCRIPT_PAGE_SIZE..].to_vec()
        } else {
            transcript
        };

        let (modes, current_mode_id, observability) = match live {
            Some(s) => {
                let st = s.state.lock().expect("session state");
                (
                    st.available_modes.clone(),
                    st.current_mode_id
                        .clone()
                        .or_else(|| persisted.and_then(|p| p.agent_id.clone())),
                    st.turn_state.get(),
                )
            }
            None => (
                Vec::new(),
                persisted.and_then(|p| p.agent_id.clone()),
                ObservabilitySnapshot {
                    context_usage_percentage: persisted
                        .and_then(|p| p.context_usage_percentage)
                        .unwrap_or(0.0),
                    ..ObservabilitySnapshot::default()
                },
            ),
        };

        ChatDetail {
            summary,
            modes,
            current_mode_id,
            transcript: page,
            transcript_total: total,
            observability,
            head,
        }
    }

    // -------------------------------------------------------------------------
    // Subagents
    // -------------------------------------------------------------------------

    pub fn get_subagents(&self, chat_id: &str) -> Result<Vec<SubagentSummary>, SessionError> {
        let session_id = self.session_id_of(chat_id)?;
        let live = self
            .inner
            .sessions
            .read()
            .expect("sessions rwlock poisoned")
            .get(&session_id)
            .map(|s| s.state.lock().expect("session state").activity.subagents())
            .unwrap_or_default();

        let mut by_id: HashMap<String, SubagentSummary> = HashMap::new();
        let mut finished: HashSet<String> = HashSet::new();

        if let Some(recorded) =
            list_sub_executions(&self.inner.config.kiro_sessions_dir, &session_id)
        {
            for sub in recorded {
                if !sub.stopped {
                    finished.insert(sub.session_id.clone());
                }
                by_id.insert(sub.session_id.clone(), sub_execution_summary(sub));
            }
        }
        for a in live {
            if !finished.contains(&a.session_id) {
                by_id.insert(a.session_id.clone(), a);
            }
        }
        let mut out: Vec<SubagentSummary> = by_id.into_values().collect();
        out.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        Ok(out)
    }

    pub fn get_subagent_detail(
        &self,
        chat_id: &str,
        subagent_id: &str,
    ) -> Result<SubagentDetailResponse, SessionError> {
        let parent_sid = self.session_id_of(chat_id)?;
        let live = self
            .inner
            .sessions
            .read()
            .expect("sessions rwlock poisoned")
            .get(&parent_sid)
            .and_then(|s| {
                s.state
                    .lock()
                    .expect("session state")
                    .activity
                    .subagent(subagent_id)
            });
        let recorded = list_sub_executions(&self.inner.config.kiro_sessions_dir, &parent_sid)
            .and_then(|list| list.into_iter().find(|x| x.session_id == subagent_id));

        if live.is_none() && recorded.is_none() {
            return Err(SessionError::NotFound(format!(
                "Unknown subagent: {subagent_id}"
            )));
        }

        let transcript = hydrate_sub_execution(
            &self.inner.config.kiro_sessions_dir,
            &parent_sid,
            subagent_id,
        )
        .unwrap_or_default();

        let subagent = match (recorded, live) {
            (Some(rec), Some(lv)) => {
                if !rec.stopped {
                    sub_execution_summary(rec)
                } else {
                    lv
                }
            }
            (Some(rec), None) => sub_execution_summary(rec),
            (None, Some(lv)) => lv,
            (None, None) => unreachable!(),
        };

        Ok(SubagentDetailResponse {
            subagent,
            transcript,
        })
    }

    /// The office view of a chat: the live tracker snapshot while its process is alive,
    /// else a static dormant snapshot built from the chat summary and recorded subagents.
    pub fn get_office(&self, chat_id: &str) -> Result<OfficeSnapshotResponse, SessionError> {
        let session_id = self.session_id_of(chat_id)?;
        let live_session = {
            let map = self
                .inner
                .sessions
                .read()
                .expect("sessions rwlock poisoned");
            map.get(&session_id).cloned()
        };

        if let Some(s) = live_session.as_ref() {
            let st = s.state.lock().expect("session state");
            if st.proc.is_some() {
                return Ok(OfficeSnapshotResponse {
                    live: true,
                    agents: st.activity.snapshot(),
                });
            }
        }

        let row = self
            .inner
            .db
            .get_chat(chat_id)?
            .ok_or_else(|| SessionError::NotFound(format!("Unknown chat: {chat_id}")))?;
        let persisted = read_persisted_session(&self.inner.config.kiro_sessions_dir, &session_id);
        if live_session.is_none() && persisted.is_none() {
            return Err(SessionError::NotFound(format!("Unknown chat: {chat_id}")));
        }
        let summary = self.summary_of(&row, live_session.as_ref(), persisted.as_ref(), None);

        let mut agents = vec![dormant_main_agent(&summary)];
        let mut subagents: Vec<OfficeAgent> = self
            .get_subagents(chat_id)?
            .into_iter()
            .map(dormant_subagent_agent)
            .collect();
        subagents.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        agents.extend(subagents);
        Ok(OfficeSnapshotResponse {
            live: false,
            agents,
        })
    }

    // -------------------------------------------------------------------------
    // External Sessions, Search, Usage Analytics
    // -------------------------------------------------------------------------

    pub fn list_external_sessions(
        &self,
        mut opts: ListExternalOptions,
    ) -> Result<ExternalSessionListResponse, SessionError> {
        let bound_ids: HashSet<String> = self
            .inner
            .db
            .list_chats()?
            .into_iter()
            .filter_map(|c| c.session_id)
            .collect();
        opts.bound_ids = bound_ids;
        Ok(list_external_sessions(
            &self.inner.config.kiro_sessions_dir,
            &self.inner.config.file_root,
            &opts,
        ))
    }

    pub async fn adopt_external_session(
        &self,
        session_id: &str,
    ) -> Result<ChatDetail, SessionError> {
        if !is_valid_session_id(session_id) {
            return Err(AdoptError {
                code: AdoptErrorCode::Invalid,
                message: "Invalid session id".to_string(),
                chat_id: None,
                lease: None,
            }
            .into());
        }
        let Some(dir) = v3_session_dir(&self.inner.config.kiro_sessions_dir, session_id) else {
            return Err(AdoptError {
                code: AdoptErrorCode::Unknown,
                message: format!("Unknown session: {session_id}"),
                chat_id: None,
                lease: None,
            }
            .into());
        };
        if let Some(bound_to) = self.inner.db.chat_id_for_session(session_id)? {
            return Err(AdoptError {
                code: AdoptErrorCode::Bound,
                message: "This session is already a chat".to_string(),
                chat_id: Some(bound_to),
                lease: None,
            }
            .into());
        }
        if is_subagent_session(&dir) {
            return Err(AdoptError {
                code: AdoptErrorCode::Subagent,
                message: "A subagent session has no conversation of its own to continue"
                    .to_string(),
                chat_id: None,
                lease: None,
            }
            .into());
        }
        let Some(persisted) =
            read_persisted_session(&self.inner.config.kiro_sessions_dir, session_id)
        else {
            return Err(AdoptError {
                code: AdoptErrorCode::Unknown,
                message: format!("Unknown session: {session_id}"),
                chat_id: None,
                lease: None,
            }
            .into());
        };

        let cwd = persisted.cwd;
        let cwd_path = PathBuf::from(&cwd);
        if cwd.is_empty() || !is_within_root(&self.inner.config.file_root, &cwd_path) {
            return Err(AdoptError {
                code: AdoptErrorCode::OutsideRoot,
                message: format!(
                    "The session's folder is outside the allowed root: {}",
                    if cwd.is_empty() { "(none)" } else { &cwd }
                ),
                chat_id: None,
                lease: None,
            }
            .into());
        }
        if !std::fs::metadata(&cwd_path).is_ok_and(|m| m.is_dir()) {
            return Err(AdoptError {
                code: AdoptErrorCode::FolderMissing,
                message: format!("The session's folder no longer exists: {cwd}"),
                chat_id: None,
                lease: None,
            }
            .into());
        }
        if real_confine_to_root(&self.inner.config.file_root, &cwd_path).is_none() {
            return Err(AdoptError {
                code: AdoptErrorCode::OutsideRoot,
                message: format!("The session's folder is outside the allowed root: {cwd}"),
                chat_id: None,
                lease: None,
            }
            .into());
        }

        if let Some(lease) = read_lease(&self.inner.config.kiro_sessions_dir, session_id)
            && lease.alive
            && !lease.client_name.eq_ignore_ascii_case("kiro-desk")
        {
            let who = if lease.client_name.is_empty() {
                "another program"
            } else {
                &lease.client_name
            };
            return Err(AdoptError {
                code: AdoptErrorCode::Held,
                message: format!(
                    "This session is open in {who} (pid {}). Close it there first, then continue here.",
                    lease.pid
                ),
                chat_id: None,
                lease: Some(kiro_desk_core::external_sessions::ActiveLease {
                    client_name: lease.client_name,
                    pid: lease.pid,
                }),
            }
            .into());
        }

        let chat_id = Uuid::new_v4().to_string();
        self.inner.db.create_chat(&chat_id)?;
        if let Err(err) = self.inner.db.bind_session(&chat_id, session_id) {
            let _ = self.inner.db.remove_chat(&chat_id);
            return Err(SessionError::Db(err));
        }
        self.inner
            .db
            .set_chat_source(&chat_id, Some(ChatSource::External))?;
        self.inner.db.set_chat_cwd(&chat_id, &cwd)?;
        if let Some(project) = self.inner.db.get_project_by_cwd(&cwd)? {
            self.inner
                .db
                .set_chat_project(&chat_id, Some(&project.project_id))?;
            self.inner.db.touch_project(&project.project_id, None)?;
        }

        info!(chat_id = %chat_id, session_id, cwd = %cwd, "external session adopted");
        self.get_detail(&chat_id).await
    }

    pub fn get_external_transcript(
        &self,
        session_id: &str,
        offset: usize,
        limit: usize,
    ) -> Result<ExternalTranscriptResponse, SessionError> {
        external_transcript(
            &self.inner.config.kiro_sessions_dir,
            session_id,
            offset,
            limit,
        )
        .map_err(|msg| SessionError::NotFound(msg.to_string()))
    }

    pub async fn search_transcripts(
        &self,
        query: &str,
        project_id: Option<String>,
        limit: Option<usize>,
    ) -> Result<Vec<TranscriptSearchHit>, SessionError> {
        let chats = self.list_chats().await?;
        let searchable: Vec<SearchableChat> = chats
            .into_iter()
            .map(|c| {
                let mtime = c.session_id.as_deref().and_then(|sid| {
                    session_messages_mtime_ms(&self.inner.config.kiro_sessions_dir, sid)
                });
                SearchableChat {
                    chat_id: c.chat_id,
                    title: c.title,
                    project_id: c.project_id,
                    updated_at: c.updated_at,
                    transcript_mtime_ms: mtime,
                }
            })
            .collect();

        let hits = search_transcripts(
            &self.inner.db,
            query,
            &SearchTranscriptsOptions {
                chats: searchable,
                project_id,
                limit,
            },
            |cid| {
                self.inner
                    .db
                    .session_id_for_chat(cid)
                    .ok()
                    .flatten()
                    .and_then(|sid| self.hydrate(cid, &sid).ok())
            },
        )?;
        Ok(hits)
    }

    pub fn get_usage_analytics(
        &self,
        days: Option<i64>,
    ) -> Result<UsageAnalyticsResponse, SessionError> {
        let projects: Vec<ProjectLabel> = self
            .inner
            .db
            .list_projects()?
            .iter()
            .map(ProjectLabel::from)
            .collect();
        Ok(get_usage_analytics(&self.inner.db, days, &projects)?)
    }

    // -------------------------------------------------------------------------
    // Deletion, Eviction, Shutdown
    // -------------------------------------------------------------------------

    pub fn evict(&self, session_id: &str) {
        let removed = {
            let mut map = self
                .inner
                .sessions
                .write()
                .expect("sessions rwlock poisoned");
            map.remove(session_id)
        };
        if let Some(s) = removed {
            let (proc, chat_id) = {
                let mut st = s.state.lock().expect("session state");
                if let Some(timer) = st.cancel_timer.take() {
                    timer.abort();
                }
                (st.proc.take(), st.chat_id.clone())
            };
            if let Some(p) = proc {
                p.dispose();
            }
            self.sync_office_hub(&chat_id);
        }
    }

    /// Deletes a chat, waiting for any live kiro process to exit before removing files.
    /// Adopted external sessions stay in kiro's store (only Kiro Desk's binding is removed).
    pub async fn delete_chat(&self, chat_id: &str) -> Result<(), SessionError> {
        let row = self.inner.db.get_chat(chat_id)?;
        let session_id = row.as_ref().and_then(|r| r.session_id.clone());
        let adopted = row.is_some_and(|r| r.source == Some(ChatSource::External));

        if let Some(ref sid) = session_id {
            let live = self
                .inner
                .sessions
                .read()
                .expect("sessions rwlock poisoned")
                .get(sid)
                .cloned();
            if let Some(s) = live {
                let proc = {
                    let mut st = s.state.lock().expect("session state");
                    st.running = false;
                    if let Some(timer) = st.cancel_timer.take() {
                        timer.abort();
                    }
                    st.proc.take()
                };
                if let Some(p) = proc {
                    p.dispose_and_wait(DEFAULT_DISPOSE_WAIT).await;
                }
            }
        }

        self.inner.db.remove_chat(chat_id)?;
        let _ = remove_chat_from_search(&self.inner.db, chat_id);
        self.remove_chat_dir(chat_id).await;

        if let Some(sid) = session_id {
            self.evict(&sid);
            if !adopted {
                self.forget_session(&sid);
            }
        }
        self.emit_state_changed(chat_id);
        Ok(())
    }

    /// Disposes all live processes immediately and stops the background idle sweep.
    pub fn dispose_all(&self) {
        if let Some(handle) = self
            .inner
            .idle_sweep_handle
            .lock()
            .expect("idle_sweep_handle mutex poisoned")
            .take()
        {
            handle.abort();
        }
        let ids: Vec<String> = {
            let map = self
                .inner
                .sessions
                .read()
                .expect("sessions rwlock poisoned");
            map.keys().cloned().collect()
        };
        for id in ids {
            self.evict(&id);
        }
    }

    /// Gracefully disposes all live processes and awaits their termination.
    pub async fn dispose_all_and_wait(&self) {
        if let Some(handle) = self
            .inner
            .idle_sweep_handle
            .lock()
            .expect("idle_sweep_handle mutex poisoned")
            .take()
        {
            handle.abort();
        }
        let sessions: Vec<Arc<Session>> = {
            let mut map = self
                .inner
                .sessions
                .write()
                .expect("sessions rwlock poisoned");
            map.drain().map(|(_, s)| s).collect()
        };
        for s in sessions {
            let (proc, chat_id) = {
                let mut st = s.state.lock().expect("session state");
                if let Some(timer) = st.cancel_timer.take() {
                    timer.abort();
                }
                (st.proc.take(), st.chat_id.clone())
            };
            if let Some(p) = proc {
                p.dispose_and_wait(DEFAULT_DISPOSE_WAIT).await;
            }
            self.sync_office_hub(&chat_id);
        }
    }

    // -------------------------------------------------------------------------
    // Internal Helpers
    // -------------------------------------------------------------------------

    fn session_id_of(&self, chat_id: &str) -> Result<String, SessionError> {
        self.inner
            .db
            .session_id_for_chat(chat_id)?
            .ok_or_else(|| SessionError::NotFound(format!("Unknown chat: {chat_id}")))
    }

    fn live_session_for_chat(&self, chat_id: &str) -> Option<Arc<Session>> {
        let sid = self.inner.db.session_id_for_chat(chat_id).ok().flatten()?;
        self.inner
            .sessions
            .read()
            .expect("sessions rwlock poisoned")
            .get(&sid)
            .cloned()
    }

    fn hydrate(
        &self,
        chat_id: &str,
        session_id: &str,
    ) -> Result<Vec<TranscriptItem>, SessionError> {
        let attachments = self.inner.db.attachments_by_chat(chat_id)?;
        let endings = self.inner.db.turn_endings_by_chat(chat_id)?;
        Ok(hydrate_transcript(
            &self.inner.config.kiro_sessions_dir,
            session_id,
            Some(&attachments),
            &endings,
        ))
    }

    fn save_ending(&self, chat_id: &str, ending: &kiro_desk_core::db::TurnEndingInput) {
        if let Err(err) = self.inner.db.add_turn_ending(chat_id, ending) {
            error!(%err, chat_id, "could not store a failed turn");
        }
    }

    fn remember_kiro_models(&self, options: Option<&[SessionConfigOption]>) {
        let Some(choices) = options
            .and_then(|opts| opts.iter().find(|o| o.id == "model"))
            .and_then(|o| o.options.as_deref())
        else {
            return;
        };
        if choices.is_empty() {
            return;
        }
        let mut rows = Vec::new();
        for c in choices {
            if c.value.is_empty() {
                continue;
            }
            let kiro = c.meta.as_ref().and_then(|m| m.get("kiro"));
            let levels: Vec<String> = kiro
                .and_then(|k| k.get("effortLevels"))
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let recommended = kiro
                .and_then(|k| k.get("defaultEffortLevel"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let effort_key = kiro
                .and_then(|k| k.get("effortSchemaPath"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            rows.push(KiroModelRow {
                model_id: c.value.clone(),
                name: c
                    .name
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                levels,
                recommended,
                effort_key,
            });
        }
        let Ok(key) = serde_json::to_string(&rows) else {
            return;
        };
        {
            let guard = self
                .inner
                .last_models_key
                .lock()
                .expect("last_models_key mutex poisoned");
            if *guard == key {
                return;
            }
        }
        if let Err(err) = self.inner.db.replace_kiro_models(&rows) {
            warn!(%err, "could not persist kiro_models");
            return;
        }
        *self
            .inner
            .last_models_key
            .lock()
            .expect("last_models_key mutex poisoned") = key;
    }

    fn forget_session(&self, session_id: &str) {
        let sessions_dir = self.inner.config.kiro_sessions_dir.clone();
        let sid = session_id.to_string();
        if let Err(err) = delete_persisted_session(&sessions_dir, &sid) {
            warn!(%err, session_id = %sid, "could not delete a kiro session");
        }
        // kiro-cli may flush right after exit; sweep once more shortly after.
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                tokio::time::sleep(Duration::from_millis(2500)).await;
                let _ = delete_persisted_session(&sessions_dir, &sid);
            });
        }
    }

    fn reindex_chat(&self, chat_id: &str, session_id: &str) {
        if let Ok(items) = self.hydrate(chat_id, session_id) {
            let _ = index_chat_transcript(&self.inner.db, chat_id, &items);
        }
    }

    fn notification_title(&self, chat_id: &str) -> String {
        let Ok(Some(chat)) = self.inner.db.get_chat(chat_id) else {
            return "Kiro Desk".to_string();
        };
        let live = chat.session_id.as_deref().and_then(|sid| {
            self.inner
                .sessions
                .read()
                .expect("sessions rwlock poisoned")
                .get(sid)
                .cloned()
        });
        let (kiro_title, cwd) = match live {
            Some(s) => {
                let st = s.state.lock().expect("session state");
                (
                    if st.title.is_empty() {
                        None
                    } else {
                        Some(st.title.clone())
                    },
                    st.cwd.clone(),
                )
            }
            None => (
                None,
                chat.cwd
                    .as_deref()
                    .map(PathBuf::from)
                    .unwrap_or_else(|| self.inner.config.default_cwd.clone()),
            ),
        };
        self.title_of(&chat, kiro_title.as_deref(), None, &cwd)
    }

    fn emit_state_changed(&self, chat_id: &str) {
        self.sync_office_hub(chat_id);
        let _ = self
            .inner
            .notify_tx
            .send(ManagerNotification::SessionStateChanged {
                chat_id: chat_id.to_string(),
            });
    }

    /// Recomputes a chat's shared-office entry from its live session and updates the hub.
    /// The hub never calls back into the manager, and no manager lock is held across it.
    fn sync_office_hub(&self, chat_id: &str) {
        match self.office_session_view(chat_id) {
            Some(view) => self.inner.office_hub.upsert(chat_id, view),
            None => self.inner.office_hub.remove(chat_id),
        }
    }

    /// Builds the shared-office view for a non-ephemeral chat whose session is live
    /// (`liveness == Live`), running, or waiting for the user; returns `None` otherwise.
    fn office_session_view(&self, chat_id: &str) -> Option<OfficeSessionView> {
        let chat = self.inner.db.get_chat(chat_id).ok().flatten()?;
        if chat.ephemeral || chat.archived {
            return None;
        }
        let live = chat.session_id.as_deref().and_then(|sid| {
            self.inner
                .sessions
                .read()
                .expect("sessions rwlock poisoned")
                .get(sid)
                .cloned()
        });
        let persisted = chat
            .session_id
            .as_deref()
            .and_then(|sid| read_persisted_session(&self.inner.config.kiro_sessions_dir, sid));
        let summary = self.summary_of(&chat, live.as_ref(), persisted.as_ref(), None);
        let member = summary.liveness == SessionLiveness::Live
            || summary.running
            || summary.waiting_for.is_some();
        if !member {
            return None;
        }
        let session = live?;
        let agents = session
            .state
            .lock()
            .expect("session state")
            .activity
            .snapshot();
        Some(OfficeSessionView {
            chat_id: chat_id.to_string(),
            title: (!summary.title.is_empty()).then_some(summary.title),
            project_id: summary.project_id,
            running: summary.running,
            waiting_for: summary.waiting_for,
            agents,
        })
    }
}

struct LiveSummaryView {
    session_id: String,
    cwd: PathBuf,
    title: String,
    created_at: String,
    updated_at: String,
    has_proc: bool,
    agent_id: Option<String>,
    model_id: Option<String>,
    effort_level: Option<String>,
    running: bool,
    last_turn_status: Option<LastTurnStatus>,
    snap: ObservabilitySnapshot,
    pending_permission: Option<PendingPermission>,
    pending_choice: Option<PendingChoiceSummary>,
}

fn kiro_meta(update: &Value) -> Option<&serde_json::Map<String, Value>> {
    update
        .get("_meta")
        .and_then(Value::as_object)
        .and_then(|m| m.get("kiro"))
        .and_then(Value::as_object)
}

fn session_info_event(session_id: &str, update: &Value) -> Option<KiroDeskEventPayload> {
    let info = kiro_meta(update)?;
    match info.get("kind").and_then(Value::as_str)? {
        "context_usage" => {
            let pct = info.get("usagePercentage").and_then(Value::as_f64)?;
            let breakdown = context_breakdown_of(info.get("breakdown"));
            Some(KiroDeskEventPayload::Metadata {
                params: KiroMetadataParams {
                    session_id: session_id.to_string(),
                    context_usage_percentage: Some(pct),
                    context_breakdown: breakdown,
                    session_credits: None,
                },
            })
        }
        "focus_update" => {
            let raw = info.get("title").and_then(Value::as_str).unwrap_or("");
            let clean = sanitize_title(raw);
            if clean.is_empty() {
                None
            } else {
                Some(KiroDeskEventPayload::TitleChanged { title: clean })
            }
        }
        "session_usage" => {
            let credits = info.get("credits").and_then(Value::as_array)?;
            if credits.is_empty() {
                return None;
            }
            let total: f64 = credits
                .iter()
                .filter_map(|c| c.get("usage").and_then(Value::as_f64))
                .filter(|u| u.is_finite())
                .sum();
            Some(KiroDeskEventPayload::Metadata {
                params: KiroMetadataParams {
                    session_id: session_id.to_string(),
                    context_usage_percentage: None,
                    context_breakdown: None,
                    session_credits: Some(total),
                },
            })
        }
        "user_message_id_assigned" => {
            let id = info
                .get("userMessageId")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())?;
            Some(KiroDeskEventPayload::PromptId {
                message_id: id.to_string(),
            })
        }
        "summarization_started" => Some(KiroDeskEventPayload::Compaction {
            params: KiroCompactionStatusParams {
                session_id: session_id.to_string(),
                status: CompactionStatus {
                    status_type: "started".to_string(),
                },
                summary: None,
            },
        }),
        "summarization_completed" => Some(KiroDeskEventPayload::Compaction {
            params: KiroCompactionStatusParams {
                session_id: session_id.to_string(),
                status: CompactionStatus {
                    status_type: "completed".to_string(),
                },
                summary: info
                    .get("conversationSummary")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            },
        }),
        "summarization_failed" => Some(KiroDeskEventPayload::Compaction {
            params: KiroCompactionStatusParams {
                session_id: session_id.to_string(),
                status: CompactionStatus {
                    status_type: "failed".to_string(),
                },
                summary: None,
            },
        }),
        _ => None,
    }
}

fn session_settings(
    options: Option<&[SessionConfigOption]>,
) -> Option<(Option<String>, Option<String>)> {
    let opts = options?;
    let model = opts
        .iter()
        .find(|o| o.id == "model")
        .and_then(|o| o.current_value.clone());
    let effort = opts
        .iter()
        .find(|o| o.id == "effortLevel")
        .and_then(|o| o.current_value.clone());
    Some((model, effort))
}

fn turn_stats_of(info: &serde_json::Map<String, Value>) -> Option<TurnStats> {
    let credits: f64 = info
        .get("promptTurnSummaries")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|t| t.get("usage").and_then(Value::as_f64))
                .filter(|u| u.is_finite())
                .sum()
        })
        .unwrap_or(0.0);
    let elapsed_ms = info
        .get("elapsedTime")
        .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
        .filter(|&ms| ms > 0);
    let credits_opt = if credits > 0.0 { Some(credits) } else { None };
    if credits_opt.is_none() && elapsed_ms.is_none() {
        return None;
    }
    Some(TurnStats {
        elapsed_ms,
        credits: credits_opt,
    })
}

fn account_usage_of(raw: &Value) -> Option<AccountUsage> {
    let data = raw.get("data")?.as_object()?;
    let plan_name = data.get("planName")?.as_str()?.to_string();
    let breakdowns = data.get("usageBreakdowns")?.as_array()?;
    let credit_obj = breakdowns
        .iter()
        .find(|b| b.get("resourceType").and_then(Value::as_str) == Some("CREDIT"))?;
    let used = credit_obj.get("used")?.as_f64()?;
    let has_limit = credit_obj
        .get("hasLimit")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let limit = if has_limit {
        credit_obj
            .get("limit")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite())
    } else {
        None
    };
    let resets_on = data
        .get("billingCycleReset")
        .and_then(Value::as_str)
        .map(str::to_string);
    let overage_charges = credit_obj
        .get("overageCharges")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v != 0.0);
    let currency = credit_obj
        .get("currency")
        .and_then(Value::as_str)
        .map(str::to_string);
    Some(AccountUsage {
        plan_name,
        used,
        limit,
        resets_on,
        overage_charges,
        currency,
    })
}

fn extract_choice_meta(raw_input: Option<&Value>) -> ChoiceMeta {
    let Some(questions) = raw_input
        .and_then(|v| v.get("questions"))
        .and_then(Value::as_array)
    else {
        return ChoiceMeta::default();
    };
    let Some(first) = questions.first() else {
        return ChoiceMeta::default();
    };
    let title = first
        .get("question")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let mut options = Vec::new();
    if let Some(arr) = first.get("options").and_then(Value::as_array) {
        for item in arr {
            if let Some(s) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                options.push(s.to_string());
            } else if let Some(label) = item
                .get("label")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                options.push(label.to_string());
            }
        }
    }
    ChoiceMeta { title, options }
}

fn sub_execution_summary(sub: SubExecution) -> SubagentSummary {
    SubagentSummary {
        session_id: sub.session_id,
        stage_name: sub.name,
        tool_call_id: Some(sub.tool_call_id),
        status: SubagentStatus::from_str_lossy(&sub.status),
        activity: if sub.stopped {
            Some("Stopped".to_string())
        } else {
            None
        },
        created_at: sub.created_at,
        updated_at: sub.updated_at,
    }
}

fn dormant_main_agent(summary: &ChatSummary) -> OfficeAgent {
    let status = if summary.running {
        OfficeAgentStatus::Running
    } else if summary.waiting_for.is_some() {
        OfficeAgentStatus::Waiting
    } else {
        match summary.last_turn_status {
            Some(LastTurnStatus::Failed) => OfficeAgentStatus::Failed,
            Some(LastTurnStatus::Interrupted) => OfficeAgentStatus::Stopped,
            Some(LastTurnStatus::Ok) => OfficeAgentStatus::Completed,
            None => OfficeAgentStatus::Idle,
        }
    };
    let name = summary
        .agent_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Agent")
        .to_string();
    OfficeAgent {
        id: "main".to_string(),
        role: OfficeRole::Main,
        name,
        stage_name: None,
        tool_call_id: None,
        status,
        activity: None,
        purpose: None,
        created_at: summary.created_at.clone(),
        updated_at: summary.updated_at.clone(),
    }
}

fn dormant_subagent_agent(sub: SubagentSummary) -> OfficeAgent {
    let status = match sub.status {
        SubagentStatus::Pending => OfficeAgentStatus::Pending,
        SubagentStatus::Working => OfficeAgentStatus::Working,
        SubagentStatus::Completed => OfficeAgentStatus::Completed,
        SubagentStatus::Failed => OfficeAgentStatus::Failed,
    };
    let trimmed = sub.stage_name.trim();
    let name = if trimmed.is_empty() {
        sub.session_id.clone()
    } else {
        trimmed.to_string()
    };
    OfficeAgent {
        id: sub.session_id,
        role: OfficeRole::Subagent,
        name: name.clone(),
        stage_name: Some(name),
        tool_call_id: sub.tool_call_id,
        status,
        activity: None,
        purpose: None,
        created_at: sub.created_at,
        updated_at: sub.updated_at,
    }
}

fn newer_of(a: &str, b: &str) -> String {
    if a > b { a.to_string() } else { b.to_string() }
}

fn first_prompt_text(transcript: &[TranscriptItem]) -> Option<&str> {
    transcript.iter().find_map(|it| match it {
        TranscriptItem::Message { message }
            if message.role == "user" && message.steer != Some(true) =>
        {
            Some(message.text.as_str())
        }
        _ => None,
    })
}

fn resume_point(
    live: Option<&Arc<Session>>,
    transcript: Vec<TranscriptItem>,
) -> (Vec<TranscriptItem>, u64) {
    let Some(s) = live else {
        return (transcript, 0);
    };
    let head = s.store.head();
    let running = s.state.lock().expect("session state").running;
    if !running {
        return (transcript, head);
    }
    let batch = s.store.get_since(0);
    let started = batch
        .events
        .iter()
        .rev()
        .find(|e| matches!(e.payload, KiroDeskEventPayload::TurnStarted { .. }));
    let Some(started_event) = started else {
        return (transcript, head);
    };
    let KiroDeskEventPayload::TurnStarted { ref prompt, .. } = started_event.payload else {
        return (transcript, head);
    };
    let joined: String = prompt
        .iter()
        .filter_map(|b| match b {
            PromptContentBlock::Text { text } => Some(text.as_str()),
            PromptContentBlock::Image { .. } => None,
        })
        .collect();
    let prompt_text = strip_attachments_line(&joined);
    let prompt_trimmed = prompt_text.trim();

    let mut cut = transcript.len();
    for (idx, it) in transcript.iter().enumerate().rev() {
        if let TranscriptItem::Message { message } = it
            && message.role == "user"
            && message.steer != Some(true)
        {
            if !prompt_trimmed.is_empty() && message.text.trim() == prompt_trimmed {
                cut = idx;
            }
            break;
        }
    }
    (
        transcript[..cut].to_vec(),
        started_event.seq.saturating_sub(1),
    )
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let dest_path = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &dest_path)?;
        } else {
            std::fs::copy(entry.path(), dest_path)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::RequestPermissionToolCall;

    #[test]
    fn permission_mode_filtering_matches_ts() {
        let make = |title: &str| RequestPermissionParams {
            session_id: "s1".to_string(),
            tool_call: Some(RequestPermissionToolCall {
                tool_call_id: Some("tc1".to_string()),
                title: Some(title.to_string()),
                kind: None,
            }),
            options: None,
        };

        assert!(!should_prompt_permission(
            PermissionMode::Auto,
            Some(&make("execute_bash"))
        ));
        assert!(should_prompt_permission(
            PermissionMode::AskAll,
            Some(&make("read_file"))
        ));

        // ask_shell prompts on shell/mutating tools, allows read-only tools, prompts on unknown
        assert!(should_prompt_permission(
            PermissionMode::AskShell,
            Some(&make("Run bash command"))
        ));
        assert!(should_prompt_permission(
            PermissionMode::AskShell,
            Some(&make("fs_write"))
        ));
        assert!(!should_prompt_permission(
            PermissionMode::AskShell,
            Some(&make("read_file"))
        ));
        assert!(!should_prompt_permission(
            PermissionMode::AskShell,
            Some(&make("grep_search"))
        ));
        assert!(should_prompt_permission(
            PermissionMode::AskShell,
            Some(&make("custom_mcp_tool"))
        ));
        assert!(should_prompt_permission(PermissionMode::AskShell, None));
    }
}
