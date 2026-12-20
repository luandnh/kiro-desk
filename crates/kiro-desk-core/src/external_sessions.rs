use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::confined_file::is_within_root;
use crate::kiro_v3_files::{
    TranscriptItem, hydrate_transcript, read_v3_session, v3_session_dir, v3_session_dirs,
};
use crate::paths::is_valid_session_id;

/// The message returned when requesting an external transcript for an unknown session id.
pub const UNKNOWN_SESSION: &str = "Unknown session";

const KIRO_DESK_KEYS: &[&str] = &["modeId", "modelId", "effortLevel"];
const SCAN_TTL: Duration = Duration::from_secs(5);
const DEFAULT_LIMIT: usize = 50;
const MAX_LIMIT: usize = 200;

/// Which program made a session kiro stores. A heuristic: kiro does not record it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExternalOrigin {
    Ide,
    Terminal,
    Desk,
    Other,
}

impl ExternalOrigin {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ide => "ide",
            Self::Terminal => "terminal",
            Self::Desk => "desk",
            Self::Other => "other",
        }
    }
}

impl FromStr for ExternalOrigin {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "ide" => Ok(Self::Ide),
            "terminal" => Ok(Self::Terminal),
            "desk" => Ok(Self::Desk),
            "other" => Ok(Self::Other),
            _ => Err(()),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalOriginCounts {
    pub ide: usize,
    pub terminal: usize,
    pub desk: usize,
    pub other: usize,
}

impl ExternalOriginCounts {
    pub fn increment(&mut self, origin: ExternalOrigin) {
        match origin {
            ExternalOrigin::Ide => self.ide += 1,
            ExternalOrigin::Terminal => self.terminal += 1,
            ExternalOrigin::Desk => self.desk += 1,
            ExternalOrigin::Other => self.other += 1,
        }
    }
}

/// A lease's owner, as the lease file records it. The file's secret `token` is never read out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseInfo {
    pub client_name: String,
    pub pid: u32,
    pub alive: bool,
}

/// Serialized active lease attached to an [`ExternalSessionSummary`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveLease {
    pub client_name: String,
    pub pid: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalSessionSummary {
    pub session_id: String,
    pub title: String,
    pub cwd: String,
    pub created_at: String,
    pub updated_at: String,
    pub origin: ExternalOrigin,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    pub has_messages: bool,
    pub outside_root: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lease: Option<ActiveLease>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalSessionListResponse {
    pub sessions: Vec<ExternalSessionSummary>,
    pub total: usize,
    pub counts: ExternalOriginCounts,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalTranscriptResponse {
    pub items: Vec<TranscriptItem>,
    pub total: usize,
    pub live: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdoptErrorCode {
    Invalid,
    Unknown,
    Subagent,
    Bound,
    OutsideRoot,
    FolderMissing,
    Held,
}

impl AdoptErrorCode {
    pub fn http_status(self) -> u16 {
        match self {
            Self::Invalid | Self::Subagent => 400,
            Self::Unknown => 404,
            Self::OutsideRoot => 403,
            Self::Bound | Self::FolderMissing | Self::Held => 409,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdoptError {
    pub code: AdoptErrorCode,
    pub message: String,
    pub chat_id: Option<String>,
    pub lease: Option<ActiveLease>,
}

impl std::fmt::Display for AdoptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for AdoptError {}

/// Classifies which program created a session. Matches `classifyOrigin` in
/// `server/src/session/externalSessions.ts`.
pub fn classify_origin(
    meta: Option<&Value>,
    agent_mode: Option<&str>,
    lease_client_name: Option<&str>,
) -> ExternalOrigin {
    if let Some(client_raw) = lease_client_name {
        let client = client_raw.to_lowercase();
        if client.contains("ide") {
            return ExternalOrigin::Ide;
        }
        if client.contains("cli") {
            return ExternalOrigin::Terminal;
        }
        if client.contains("kiro-desk") {
            return ExternalOrigin::Desk;
        }
    }
    if agent_mode.is_some_and(|m| m.starts_with("kirocrew")) {
        return ExternalOrigin::Other;
    }
    let Some(kiro) = meta
        .and_then(Value::as_object)
        .and_then(|m| m.get("kiro"))
        .and_then(Value::as_object)
    else {
        return ExternalOrigin::Other;
    };
    if kiro.contains_key("modeId")
        && kiro.contains_key("modelId")
        && kiro.keys().all(|k| KIRO_DESK_KEYS.contains(&k.as_str()))
    {
        return ExternalOrigin::Desk;
    }
    if kiro.contains_key("shellType") && kiro.contains_key("policyPreset") {
        return ExternalOrigin::Ide;
    }
    if (kiro.contains_key("shellType") || kiro.contains_key("executionTarget"))
        && kiro.contains_key("settings")
    {
        return ExternalOrigin::Terminal;
    }
    ExternalOrigin::Other
}

fn lease_dir(sessions_dir: &Path) -> Option<PathBuf> {
    sessions_dir.parent().map(|p| p.join("session-leases"))
}

/// Checks whether a process with `pid` is currently alive (signal 0).
#[cfg(unix)]
pub fn pid_alive(pid: u32) -> bool {
    if pid == 0 || pid > i32::MAX as u32 {
        return false;
    }
    // SAFETY: `kill(pid, 0)` only checks process existence/permission without sending a signal.
    let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
    if rc == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(not(unix))]
pub fn pid_alive(_pid: u32) -> bool {
    false
}

/// Reads who holds a session open, or `None` without a valid readable lease file.
/// Reads only `clientName` and `pid`; the lease's secret `token` is never exposed.
pub fn read_lease(sessions_dir: &Path, session_id: &str) -> Option<LeaseInfo> {
    if !is_valid_session_id(session_id) {
        return None;
    }
    let file = lease_dir(sessions_dir)?.join(format!("{session_id}.lease"));
    let raw = std::fs::read_to_string(file).ok()?;
    let parsed: Value = serde_json::from_str(&raw).ok()?;
    let obj = parsed.as_object()?;
    let pid_i64 = obj.get("pid").and_then(Value::as_i64)?;
    if pid_i64 <= 0 || pid_i64 > i32::MAX as i64 {
        return None;
    }
    let pid = pid_i64 as u32;
    let client_name: String = obj
        .get("clientName")
        .and_then(Value::as_str)
        .unwrap_or("")
        .chars()
        .take(64)
        .collect();
    Some(LeaseInfo {
        client_name,
        pid,
        alive: pid_alive(pid),
    })
}

fn is_truthy(val: Option<&Value>) -> bool {
    match val {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

/// Whether `session.json` marks a session as a subagent child. Unreadable counts as false.
pub fn is_subagent_session(dir: &Path) -> bool {
    let Ok(raw) = std::fs::read_to_string(dir.join("session.json")) else {
        return false;
    };
    let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
        return false;
    };
    parsed
        .as_object()
        .is_some_and(|obj| is_truthy(obj.get("parentSessionId")))
}

fn leased_ids(sessions_dir: &Path) -> HashSet<String> {
    let Some(dir) = lease_dir(sessions_dir) else {
        return HashSet::new();
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return HashSet::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().into_string().ok())
        .filter_map(|name| name.strip_suffix(".lease").map(str::to_string))
        .collect()
}

/// A session as the scan found it, before leases and caller filters.
#[derive(Debug, Clone)]
pub struct ScannedSession {
    pub session_id: String,
    pub title: String,
    pub cwd: String,
    pub created_at: String,
    pub updated_at: String,
    pub agent_id: Option<String>,
    pub model_id: Option<String>,
    pub has_messages: bool,
    pub is_subagent_child: bool,
    pub origin: ExternalOrigin,
    pub agent_mode: Option<String>,
    pub meta: Option<Value>,
}

fn scan_one(session_id: &str, dir: &Path) -> Option<ScannedSession> {
    let raw_str = std::fs::read_to_string(dir.join("session.json")).ok()?;
    let raw: Value = serde_json::from_str(&raw_str).ok()?;
    let obj = raw.as_object()?;
    let persisted = read_v3_session(dir)?;
    let size = std::fs::metadata(dir.join("messages.jsonl"))
        .map(|m| m.len())
        .unwrap_or(0);
    let agent_mode = obj
        .get("agentMode")
        .and_then(Value::as_str)
        .map(str::to_string);
    let meta = obj.get("_meta").cloned();
    let origin = classify_origin(meta.as_ref(), agent_mode.as_deref(), None);

    Some(ScannedSession {
        session_id: session_id.to_string(),
        title: persisted.title,
        cwd: persisted.cwd,
        created_at: persisted.created_at,
        updated_at: persisted.updated_at,
        agent_id: persisted.agent_id,
        model_id: persisted.model_id,
        has_messages: size > 0,
        is_subagent_child: is_truthy(obj.get("parentSessionId")),
        origin,
        agent_mode,
        meta,
    })
}

/// Scans every V3 session in `sessions_dir`.
pub fn scan_external(sessions_dir: &Path) -> Vec<ScannedSession> {
    v3_session_dirs(sessions_dir)
        .into_iter()
        .filter_map(|(id, dir)| scan_one(&id, &dir))
        .collect()
}

struct ScanCacheEntry {
    dir: PathBuf,
    at: Instant,
    sessions: Vec<ScannedSession>,
}

static SCAN_CACHE: Mutex<Option<ScanCacheEntry>> = Mutex::new(None);

/// Clears the 5-second external session scan cache (primarily for tests).
pub fn clear_external_cache() {
    let mut guard = SCAN_CACHE.lock().expect("scan cache mutex poisoned");
    *guard = None;
}

fn cached_scan(sessions_dir: &Path) -> Vec<ScannedSession> {
    {
        let guard = SCAN_CACHE.lock().expect("scan cache mutex poisoned");
        if let Some(entry) = guard.as_ref()
            && entry.dir == sessions_dir
            && entry.at.elapsed() < SCAN_TTL
        {
            return entry.sessions.clone();
        }
    }
    let sessions = scan_external(sessions_dir);
    let mut guard = SCAN_CACHE.lock().expect("scan cache mutex poisoned");
    *guard = Some(ScanCacheEntry {
        dir: sessions_dir.to_path_buf(),
        at: Instant::now(),
        sessions: sessions.clone(),
    });
    sessions
}

#[derive(Debug, Default, Clone)]
pub struct ListExternalOptions {
    pub bound_ids: HashSet<String>,
    pub q: Option<String>,
    pub origins: Option<Vec<ExternalOrigin>>,
    pub cwd: Option<String>,
    pub include_empty: bool,
    pub include_subagents: bool,
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}

/// Lists external sessions in kiro's store not bound to any Kiro Desk chat, with origin
/// counts (ignoring the origin filter), active lease detection, `outsideRoot` check, and paging.
pub fn list_external_sessions(
    sessions_dir: &Path,
    file_root: &Path,
    opts: &ListExternalOptions,
) -> ExternalSessionListResponse {
    let q = opts
        .q
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);

    let mut rows: Vec<ScannedSession> = cached_scan(sessions_dir)
        .into_iter()
        .filter(|s| {
            !opts.bound_ids.contains(&s.session_id)
                && (opts.include_subagents || !s.is_subagent_child)
                && (opts.include_empty || s.has_messages)
                && opts.cwd.as_deref().is_none_or(|c| s.cwd == c)
                && q.as_deref().is_none_or(|needle| {
                    s.title.to_lowercase().contains(needle) || s.cwd.to_lowercase().contains(needle)
                })
        })
        .collect();

    let leased = leased_ids(sessions_dir);
    let mut leases: HashMap<String, Option<LeaseInfo>> = HashMap::new();
    let mut lease_of = |id: &str| -> Option<LeaseInfo> {
        if !leased.contains(id) {
            return None;
        }
        leases
            .entry(id.to_string())
            .or_insert_with(|| read_lease(sessions_dir, id))
            .clone()
    };

    let mut effective_origins: Vec<ExternalOrigin> = Vec::with_capacity(rows.len());
    let mut counts = ExternalOriginCounts::default();
    for s in &rows {
        let lease = lease_of(&s.session_id);
        let origin = match lease.as_ref() {
            Some(l) => classify_origin(
                s.meta.as_ref(),
                s.agent_mode.as_deref(),
                Some(&l.client_name),
            ),
            None => s.origin,
        };
        counts.increment(origin);
        effective_origins.push(origin);
    }

    if let Some(wanted_list) = opts.origins.as_ref() {
        let wanted: HashSet<ExternalOrigin> = wanted_list.iter().copied().collect();
        let mut filtered_rows = Vec::new();
        let mut filtered_origins = Vec::new();
        for (row, origin) in rows.into_iter().zip(effective_origins) {
            if wanted.contains(&origin) {
                filtered_rows.push(row);
                filtered_origins.push(origin);
            }
        }
        rows = filtered_rows;
        effective_origins = filtered_origins;
    }

    let mut paired: Vec<(ScannedSession, ExternalOrigin)> =
        rows.into_iter().zip(effective_origins).collect();
    paired.sort_by(|(a, _), (b, _)| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.session_id.cmp(&b.session_id))
    });

    let total = paired.len();
    let offset = opts.offset.unwrap_or(0);
    let limit = opts.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);

    let sessions: Vec<ExternalSessionSummary> = paired
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|(s, origin)| {
            let lease = lease_of(&s.session_id);
            let outside_root = s.cwd.is_empty() || !is_within_root(file_root, Path::new(&s.cwd));
            ExternalSessionSummary {
                session_id: s.session_id,
                title: s.title,
                cwd: s.cwd,
                created_at: s.created_at,
                updated_at: s.updated_at,
                origin,
                agent_id: s.agent_id,
                model_id: s.model_id,
                has_messages: s.has_messages,
                outside_root,
                lease: lease.filter(|l| l.alive).map(|l| ActiveLease {
                    client_name: l.client_name,
                    pid: l.pid,
                }),
            }
        })
        .collect();

    ExternalSessionListResponse {
        sessions,
        total,
        counts,
    }
}

/// Reads one external session's transcript paged by `(offset, limit)`.
pub fn external_transcript(
    sessions_dir: &Path,
    session_id: &str,
    offset: usize,
    limit: usize,
) -> Result<ExternalTranscriptResponse, String> {
    if v3_session_dir(sessions_dir, session_id).is_none() {
        return Err(UNKNOWN_SESSION.to_string());
    }
    let transcript = hydrate_transcript(sessions_dir, session_id, None, &[]);
    let lease = read_lease(sessions_dir, session_id);
    let total = transcript.len();
    let start = offset.min(total);
    let end = start.saturating_add(limit).min(total);
    Ok(ExternalTranscriptResponse {
        items: transcript[start..end].to_vec(),
        total,
        live: lease.is_some_and(|l| l.alive),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use sha2::{Digest, Sha256};
    use tempfile::tempdir;

    struct TestFixture<'a> {
        id: &'a str,
        cwd: &'a str,
        title: &'a str,
        meta_kiro: Value,
        agent_mode: &'a str,
        parent: Option<&'a str>,
        messages: Option<&'a str>,
    }

    fn write_fixture(sessions_dir: &Path, f: TestFixture<'_>) {
        let mut hasher = Sha256::new();
        hasher.update(f.cwd.as_bytes());
        let ws = &hex::encode(hasher.finalize())[..16];
        let dir = sessions_dir.join(ws).join(f.id);
        std::fs::create_dir_all(&dir).unwrap();
        let mut doc = json!({
            "id": f.id,
            "title": f.title,
            "agentMode": f.agent_mode,
            "workspacePaths": [f.cwd],
            "createdAt": "2026-11-01T00:00:00.000Z",
            "lastModifiedAt": "2026-11-01T00:00:01.000Z",
            "modelId": "claude-test",
            "_meta": { "kiro": f.meta_kiro }
        });
        if let Some(p) = f.parent {
            doc["parentSessionId"] = json!(p);
        }
        std::fs::write(dir.join("session.json"), doc.to_string()).unwrap();
        if let Some(m) = f.messages {
            std::fs::write(dir.join("messages.jsonl"), m).unwrap();
        }
    }

    fn write_lease(kiro_home: &Path, id: &str, content: Value) {
        let dir = kiro_home.join("session-leases");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{id}.lease")), content.to_string()).unwrap();
    }

    #[test]
    fn classify_origin_distinguishes_all_four_origins_and_prefers_lease() {
        let desk =
            json!({ "kiro": { "modeId": "kiro-desk", "modelId": "auto", "effortLevel": "high" } });
        let ide =
            json!({ "kiro": { "shellType": "zsh", "policyPreset": ["default"], "settings": {} } });
        let term = json!({ "kiro": { "shellType": "zsh", "settings": {} } });
        let term2 = json!({ "kiro": { "executionTarget": { "kind": "local" }, "settings": {} } });
        let other = json!({ "kiro": { "customAgents": [] } });

        assert_eq!(
            classify_origin(Some(&desk), Some("kiro-desk"), None),
            ExternalOrigin::Desk
        );
        assert_eq!(
            classify_origin(Some(&ide), Some("vibe"), None),
            ExternalOrigin::Ide
        );
        assert_eq!(
            classify_origin(Some(&term), Some("vibe"), None),
            ExternalOrigin::Terminal
        );
        assert_eq!(
            classify_origin(Some(&term2), Some("vibe"), None),
            ExternalOrigin::Terminal
        );
        assert_eq!(
            classify_origin(Some(&other), Some("kirocrew-lead"), None),
            ExternalOrigin::Other
        );

        // Near misses stay Other
        let extra = json!({ "kiro": { "modeId": "kiro-desk", "modelId": "auto", "extra": 1 } });
        assert_eq!(
            classify_origin(Some(&extra), Some("kiro-desk"), None),
            ExternalOrigin::Other
        );
        assert_eq!(
            classify_origin(Some(&term), Some("kirocrew-x"), None),
            ExternalOrigin::Other
        );

        // Lease client name wins over meta keys
        assert_eq!(
            classify_origin(Some(&term), Some("vibe"), Some("kiro-ide")),
            ExternalOrigin::Ide
        );
        assert_eq!(
            classify_origin(Some(&ide), Some("vibe"), Some("KIRO-CLI")),
            ExternalOrigin::Terminal
        );
        assert_eq!(
            classify_origin(Some(&other), Some("vibe"), Some("kiro-desk")),
            ExternalOrigin::Desk
        );
        assert_eq!(
            classify_origin(Some(&ide), Some("vibe"), Some("vscode")),
            ExternalOrigin::Ide
        );
    }

    #[test]
    fn read_lease_detects_alive_dead_invalid_and_never_leaks_token() {
        let tmp = tempdir().unwrap();
        let kiro_home = tmp.path();
        let sessions = kiro_home.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();

        let my_pid = std::process::id();
        write_lease(
            kiro_home,
            "sess_live",
            json!({ "clientName": "kiro-ide", "pid": my_pid, "token": "SECRET-TOKEN" }),
        );
        write_lease(
            kiro_home,
            "sess_bad_pid_zero",
            json!({ "clientName": "kiro-ide", "pid": 0 }),
        );
        write_lease(
            kiro_home,
            "sess_bad_pid_float",
            json!({ "clientName": "kiro-ide", "pid": 1.5 }),
        );

        let live = read_lease(&sessions, "sess_live").unwrap();
        assert_eq!(live.client_name, "kiro-ide");
        assert_eq!(live.pid, my_pid);
        #[cfg(unix)]
        assert!(live.alive);

        assert!(read_lease(&sessions, "sess_bad_pid_zero").is_none());
        assert!(read_lease(&sessions, "sess_bad_pid_float").is_none());
        assert!(read_lease(&sessions, "../escape").is_none());
        assert!(read_lease(&sessions, "sess_missing").is_none());
    }

    #[test]
    fn lists_filters_counts_checks_outside_root_and_reads_external_transcript() {
        clear_external_cache();
        let tmp = tempdir().unwrap();
        let kiro_home = tmp.path().join("kiro");
        let sessions = kiro_home.join("sessions");
        let root = tmp.path().join("work");
        let outside = tmp.path().join("elsewhere");
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let msg_line = |id: &str, at: &str, text: &str| {
            format!(
                "{}\n",
                json!({ "id": id, "timestamp": at, "payload": { "type": "user", "content": text } })
            )
        };

        let proj_in = root.join("proj").to_string_lossy().into_owned();
        let proj_out = outside.join("secret").to_string_lossy().into_owned();

        write_fixture(
            &sessions,
            TestFixture {
                id: "sess_ide",
                cwd: &proj_in,
                title: "IDE Chat",
                meta_kiro: json!({ "shellType": "zsh", "policyPreset": ["default"], "settings": {} }),
                agent_mode: "vibe",
                parent: None,
                messages: Some(&msg_line("u1", "2026-11-10T10:00:00.000Z", "hello ide")),
            },
        );
        write_fixture(
            &sessions,
            TestFixture {
                id: "sess_term_out",
                cwd: &proj_out,
                title: "Terminal Outside",
                meta_kiro: json!({ "shellType": "zsh", "settings": {} }),
                agent_mode: "vibe",
                parent: None,
                messages: Some(&msg_line("u2", "2026-11-10T11:00:00.000Z", "hello term")),
            },
        );
        write_fixture(
            &sessions,
            TestFixture {
                id: "sess_bound",
                cwd: &proj_in,
                title: "Bound Chat",
                meta_kiro: json!({ "shellType": "zsh", "settings": {} }),
                agent_mode: "vibe",
                parent: None,
                messages: Some(&msg_line("u3", "2026-11-10T12:00:00.000Z", "bound")),
            },
        );
        write_fixture(
            &sessions,
            TestFixture {
                id: "sess_empty",
                cwd: &proj_in,
                title: "Empty Chat",
                meta_kiro: json!({ "shellType": "zsh", "settings": {} }),
                agent_mode: "vibe",
                parent: None,
                messages: Some(""),
            },
        );
        write_fixture(
            &sessions,
            TestFixture {
                id: "sess_sub",
                cwd: &proj_in,
                title: "Subagent",
                meta_kiro: json!({ "shellType": "zsh", "settings": {} }),
                agent_mode: "vibe",
                parent: Some("sess_ide"),
                messages: Some(&msg_line("u4", "2026-11-10T12:00:00.000Z", "sub")),
            },
        );

        write_lease(
            &kiro_home,
            "sess_ide",
            json!({ "clientName": "kiro-ide", "pid": std::process::id() }),
        );

        let mut bound = HashSet::new();
        bound.insert("sess_bound".to_string());

        // Filter to IDE only; counts must still reflect both IDE and Terminal!
        let res = list_external_sessions(
            &sessions,
            &root,
            &ListExternalOptions {
                bound_ids: bound.clone(),
                origins: Some(vec![ExternalOrigin::Ide]),
                ..Default::default()
            },
        );
        assert_eq!(res.total, 1);
        assert_eq!(res.counts.ide, 1);
        assert_eq!(res.counts.terminal, 1);
        assert_eq!(res.sessions[0].session_id, "sess_ide");
        assert!(!res.sessions[0].outside_root);
        #[cfg(unix)]
        assert!(res.sessions[0].lease.is_some());

        // Without origin filter: newest first, outsideRoot set on sess_term_out
        let all = list_external_sessions(
            &sessions,
            &root,
            &ListExternalOptions {
                bound_ids: bound,
                ..Default::default()
            },
        );
        assert_eq!(all.total, 2);
        assert_eq!(all.sessions[0].session_id, "sess_term_out");
        assert!(all.sessions[0].outside_root);
        assert_eq!(all.sessions[1].session_id, "sess_ide");

        // External transcript reading
        let tx = external_transcript(&sessions, "sess_ide", 0, 10).unwrap();
        assert_eq!(tx.total, 1);
        assert_eq!(tx.items.len(), 1);
        #[cfg(unix)]
        assert!(tx.live);
        assert_eq!(
            external_transcript(&sessions, "sess_nope", 0, 10).unwrap_err(),
            UNKNOWN_SESSION
        );
    }
}
