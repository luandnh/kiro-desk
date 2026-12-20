use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::db::{MessageAttachment, StoredTurnEnding, TurnEndingKind};
use crate::paths::is_valid_session_id;
use crate::titles::strip_attachments_line;

/// The name Kiro Desk gives the tool call that starts a subagent.
pub const SUBAGENT_TOOL: &str = "invoke_sub_agent";

/// kiro's title for a session it has not named yet.
const PLACEHOLDER_TITLE: &str = "New Session";

/// kiro writes hidden reasoning as this placeholder plus an encrypted signature.
const HIDDEN_REASONING: &str = "...";

/// kiro 2.x's store, which kiro 3.x leaves in place. Must not be read as a workspace.
const V2_STORE: &str = "cli";

/// How much of the end of `messages.jsonl` is searched for latest context usage and prompt.
const CONTEXT_TAIL_BYTES: u64 = 1024 * 1024;
const CONTEXT_CHUNK_BYTES: u64 = 16 * 1024;

const START_SUFFIX: &str = "-sub-agent-start";
const COMPLETE_SUFFIX: &str = "-sub-agent-complete";

/// A prompt belongs to a stored turn if it was written between the turn's start and end,
/// give or take this much: kiro stamped prompts in whole seconds before V3.
pub const STAMP_PAD_MS: i64 = 2000;

/// Default trailing transcript page size returned in `ChatDetail`.
pub const TRANSCRIPT_PAGE_SIZE: usize = 80;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedSession {
    pub session_id: String,
    pub title: String,
    pub cwd: String,
    pub created_at: String,
    pub updated_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort_level: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_usage_percentage: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptMessage {
    pub id: String,
    pub role: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<MessageAttachment>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steer: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptToolCall {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<Value>,
    pub content: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TranscriptItem {
    Message {
        message: TranscriptMessage,
    },
    ToolCall {
        tool: TranscriptToolCall,
    },
    Compaction {
        id: String,
        summary: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        timestamp: Option<i64>,
    },
    TurnError {
        id: String,
        message: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        timestamp: Option<i64>,
    },
    TurnInterrupted {
        id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        timestamp: Option<i64>,
    },
    #[serde(rename_all = "camelCase")]
    TurnStats {
        id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        elapsed_ms: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        credits: Option<f64>,
    },
}

/// A transcript before stored turn endings and attachments are merged in.
#[derive(Debug, Clone, PartialEq)]
pub enum TranscriptEntry {
    Prompt {
        id: String,
        text: String,
        at_ms: Option<i64>,
        timestamp: Option<i64>,
    },
    Item(TranscriptItem),
}

/// Paginated transcript response supporting `limit` and `before` cursor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptPage {
    pub items: Vec<TranscriptItem>,
    pub total: usize,
    pub has_more: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oldest_seq: Option<usize>,
}

/// One subagent a V3 session started, as recorded in its `messages.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubExecution {
    pub session_id: String,
    pub name: String,
    pub tool_call_id: String,
    pub status: String,
    pub stopped: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptStamp {
    pub id: String,
    pub at_ms: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct V3SessionJson {
    id: String,
    title: Option<String>,
    agent_mode: Option<String>,
    model_id: Option<String>,
    effort_level: Option<String>,
    workspace_paths: Option<Vec<String>>,
    created_at: Option<String>,
    last_modified_at: Option<String>,
}

struct V3Line {
    id: String,
    timestamp: Option<String>,
    payload: Map<String, Value>,
}

fn parse_v3_line(raw: &str) -> Option<V3Line> {
    let parsed: Value = serde_json::from_str(raw).ok()?;
    let obj = parsed.as_object()?;
    let id = obj.get("id")?.as_str()?.to_string();
    let payload = obj.get("payload")?.as_object()?.clone();
    let timestamp = obj
        .get("timestamp")
        .and_then(Value::as_str)
        .map(str::to_string);
    Some(V3Line {
        id,
        timestamp,
        payload,
    })
}

fn epoch_iso() -> String {
    DateTime::<Utc>::from_timestamp(0, 0)
        .expect("epoch timestamp")
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn normalize_iso(value: Option<&str>) -> Option<String> {
    let raw = value?;
    if raw.is_empty() {
        return None;
    }
    match DateTime::parse_from_rfc3339(raw) {
        Ok(dt) => Some(
            dt.with_timezone(&Utc)
                .to_rfc3339_opts(SecondsFormat::Millis, true),
        ),
        Err(_) => Some(raw.to_string()),
    }
}

fn parse_timestamp_ms(value: Option<&str>) -> Option<i64> {
    let raw = value?;
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|dt| dt.timestamp_millis())
}

fn str_field<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    map.get(key).and_then(Value::as_str)
}

/// The tool name Kiro Desk uses for a kiro tool call, live or read back from kiro's files.
/// Matches `kiroToolName` in `shared/src/acp.ts`.
pub fn kiro_tool_name(
    title: Option<&str>,
    kiro_meta: Option<&Map<String, Value>>,
) -> Option<String> {
    let meta = kiro_meta?;
    if meta.get("kind").and_then(Value::as_str) == Some("agent-subtask") {
        return Some(SUBAGENT_TOOL.to_string());
    }
    let server = meta.get("serverName").and_then(Value::as_str)?;
    if server.is_empty() {
        return None;
    }
    let title = title.unwrap_or("");
    let prefix = format!("@{server}/");
    let tool = title.strip_prefix(&prefix).unwrap_or(title);
    Some(format!("{server}/{tool}"))
}

fn v3_tool_kind(tool_name: &str) -> Option<&'static str> {
    match tool_name {
        "execute_bash" => Some("execute"),
        "read_file" => Some("read"),
        "fs_write" | "fs_append" | "str_replace" => Some("edit"),
        "delete_file" => Some("delete"),
        "grep_search" | "file_search" | "list_directory" => Some("search"),
        "web_fetch" => Some("fetch"),
        _ => None,
    }
}

/// The server and tool a deferred call names in its `tool_id`, as `tool::<server>::<tool>`
/// or `<server>::<tool>`. `None` for a built-in tool, named `tool::<tool>`.
fn deferred_mcp_name(tool_id: Option<&str>) -> Option<String> {
    let raw = tool_id?;
    let mut parts: Vec<&str> = raw.split("::").collect();
    if parts.first() == Some(&"tool") {
        parts.remove(0);
    }
    if parts.len() == 2 && !parts[0].is_empty() && !parts[1].is_empty() {
        Some(format!("{}/{}", parts[0], parts[1]))
    } else {
        None
    }
}

/// The workspace directories of the store, skipping hidden entries and kiro 2.x's `cli/`.
fn workspace_dirs(sessions_dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(sessions_dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|e| {
            let Ok(ft) = e.file_type() else {
                return false;
            };
            if !ft.is_dir() {
                return false;
            }
            let name = e.file_name();
            let Some(name_str) = name.to_str() else {
                return false;
            };
            !name_str.starts_with('.') && name_str != V2_STORE
        })
        .map(|e| e.path())
        .collect()
}

/// Every V3 session directory by session id, for reading many sessions at once.
pub fn v3_session_dirs(sessions_dir: &Path) -> HashMap<String, PathBuf> {
    let mut out = HashMap::new();
    for dir in workspace_dirs(sessions_dir) {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if !ft.is_dir() {
                continue;
            }
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if !name_str.starts_with('.') && is_valid_session_id(name_str) {
                out.insert(name_str.to_string(), entry.path());
            }
        }
    }
    out
}

/// One session's V3 directory, or `None` if kiro V3 has no such session.
pub fn v3_session_dir(sessions_dir: &Path, session_id: &str) -> Option<PathBuf> {
    if !is_valid_session_id(session_id) {
        return None;
    }
    for dir in workspace_dirs(sessions_dir) {
        let candidate = dir.join(session_id);
        if candidate.join("session.json").is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Whether kiro can load this session back without starting an empty session under the id.
pub fn is_loadable(sessions_dir: &Path, session_id: &str) -> bool {
    v3_session_dir(sessions_dir, session_id).is_some()
}

/// Deletes a persisted V3 session directory if present.
pub fn delete_persisted_session(sessions_dir: &Path, session_id: &str) -> io::Result<()> {
    if let Some(dir) = v3_session_dir(sessions_dir, session_id) {
        std::fs::remove_dir_all(dir)?;
    }
    Ok(())
}

#[derive(Default)]
struct TailFacts {
    context_usage: Option<f64>,
    last_prompt_at: Option<String>,
}

impl TailFacts {
    fn done(&self) -> bool {
        self.context_usage.is_some() && self.last_prompt_at.is_some()
    }
}

fn read_tail_line(line: &str, facts: &mut TailFacts) {
    let need_usage = facts.context_usage.is_none() && line.contains("\"contextUsage\"");
    let need_prompt = facts.last_prompt_at.is_none() && line.contains("\"user\"");
    if !need_usage && !need_prompt {
        return;
    }
    let Some(parsed) = parse_v3_line(line) else {
        return;
    };
    let p = &parsed.payload;
    if need_usage
        && str_field(p, "type") == Some("session_metadata")
        && str_field(p, "key") == Some("contextUsage")
        && let Some(val) = p
            .get("value")
            .and_then(Value::as_object)
            .and_then(|v| v.get("usagePercentage"))
            .and_then(Value::as_f64)
        && val.is_finite()
    {
        facts.context_usage = Some(val);
    }
    if need_prompt
        && str_field(p, "type") == Some("user")
        && let Some(ts) = parsed.timestamp.as_deref()
    {
        facts.last_prompt_at = normalize_iso(Some(ts));
    }
}

/// Reads the end of `messages.jsonl` backwards in 16 KB chunks (up to 1 MB) for the latest
/// context usage percentage and prompt timestamp.
fn read_tail(file_path: &Path) -> TailFacts {
    let mut facts = TailFacts::default();
    let Ok(mut file) = File::open(file_path) else {
        return facts;
    };
    let Ok(meta) = file.metadata() else {
        return facts;
    };
    let size = meta.len();
    let mut end = size;
    let mut tail: Vec<u8> = Vec::new();

    while end > 0 && size - end < CONTEXT_TAIL_BYTES && !facts.done() {
        let start = end.saturating_sub(CONTEXT_CHUNK_BYTES);
        let len = (end - start) as usize;
        if file.seek(SeekFrom::Start(start)).is_err() {
            break;
        }
        let mut buf = vec![0u8; len];
        if file.read_exact(&mut buf).is_err() {
            break;
        }
        end = start;

        buf.extend_from_slice(&tail);
        let mut parts: Vec<&[u8]> = buf.split(|&b| b == b'\n').collect();
        // The first segment may be incomplete unless this chunk begins at offset 0.
        let next_tail = if end > 0 && !parts.is_empty() {
            parts.remove(0).to_vec()
        } else {
            Vec::new()
        };

        for seg in parts.into_iter().rev() {
            if facts.done() {
                break;
            }
            if seg.is_empty() {
                continue;
            }
            let line = String::from_utf8_lossy(seg);
            read_tail_line(&line, &mut facts);
        }
        tail = next_tail;
    }

    if !tail.is_empty() && !facts.done() {
        let line = String::from_utf8_lossy(&tail);
        read_tail_line(&line, &mut facts);
    }

    facts
}

/// Reads one session's metadata from its V3 directory.
pub fn read_v3_session(dir: &Path) -> Option<PersistedSession> {
    let raw = std::fs::read_to_string(dir.join("session.json")).ok()?;
    let j: V3SessionJson = serde_json::from_str(&raw).ok()?;
    let title = j.title.as_deref().map(str::trim).unwrap_or("");
    let created_at = normalize_iso(j.created_at.as_deref()).unwrap_or_else(epoch_iso);
    let tail = read_tail(&dir.join("messages.jsonl"));
    let updated_at = tail
        .last_prompt_at
        .or_else(|| normalize_iso(j.last_modified_at.as_deref()))
        .unwrap_or_else(|| created_at.clone());

    Some(PersistedSession {
        session_id: j.id,
        title: if title == PLACEHOLDER_TITLE {
            String::new()
        } else {
            title.to_string()
        },
        cwd: j
            .workspace_paths
            .and_then(|mut paths| {
                if paths.is_empty() {
                    None
                } else {
                    Some(paths.remove(0))
                }
            })
            .unwrap_or_default(),
        created_at,
        updated_at,
        agent_id: j.agent_mode,
        model_id: j.model_id,
        effort_level: j.effort_level,
        context_usage_percentage: tail.context_usage,
    })
}

pub fn read_persisted_session(sessions_dir: &Path, session_id: &str) -> Option<PersistedSession> {
    let dir = v3_session_dir(sessions_dir, session_id)?;
    read_v3_session(&dir)
}

pub fn read_persisted_sessions(
    sessions_dir: &Path,
    session_ids: &[&str],
) -> HashMap<String, PersistedSession> {
    let dirs = v3_session_dirs(sessions_dir);
    let mut out = HashMap::new();
    for &id in session_ids {
        if !is_valid_session_id(id) {
            continue;
        }
        if let Some(dir) = dirs.get(id)
            && let Some(found) = read_v3_session(dir)
        {
            out.insert(id.to_string(), found);
        }
    }
    out
}

fn read_lines(file: &Path, filter: Option<&str>) -> Vec<V3Line> {
    let Ok(raw) = std::fs::read_to_string(file) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in raw.split('\n') {
        if line.trim().is_empty() {
            continue;
        }
        if let Some(needle) = filter
            && !line.contains(needle)
        {
            continue;
        }
        if let Some(parsed) = parse_v3_line(line) {
            out.push(parsed);
        }
    }
    out
}

/// Sums per-turn credits recorded in a session's `messages.jsonl`.
pub fn read_v3_credits(dir: &Path) -> f64 {
    let mut seen: HashSet<String> = HashSet::new();
    let mut total = 0.0_f64;
    for line in read_lines(&dir.join("messages.jsonl"), Some("\"usage_summary\"")) {
        if str_field(&line.payload, "type") != Some("usage_summary") || !seen.insert(line.id) {
            continue;
        }
        if let Some(summaries) = line
            .payload
            .get("promptTurnSummaries")
            .and_then(Value::as_array)
        {
            for s in summaries {
                if let Some(usage) = s.get("usage").and_then(Value::as_f64)
                    && usage.is_finite()
                {
                    total += usage;
                }
            }
        }
    }
    total
}

pub fn session_credits(sessions_dir: &Path, session_id: &str) -> Option<f64> {
    let dir = v3_session_dir(sessions_dir, session_id)?;
    Some(read_v3_credits(&dir))
}

fn user_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(arr)) => {
            let mut out = String::new();
            for block in arr {
                if let Some(obj) = block.as_object()
                    && obj.get("type").and_then(Value::as_str) == Some("text")
                    && let Some(t) = obj.get("text").and_then(Value::as_str)
                {
                    out.push_str(t);
                }
            }
            out
        }
        _ => String::new(),
    }
}

/// A tool result as the content blocks the web renders, minus inline images.
fn result_blocks(content: Option<&Value>) -> Vec<Value> {
    match content {
        Some(Value::String(s)) => {
            if s.is_empty() {
                Vec::new()
            } else {
                vec![json!({ "type": "text", "text": s })]
            }
        }
        Some(Value::Array(arr)) => arr
            .iter()
            .filter(|b| {
                !b.as_object()
                    .is_some_and(|obj| obj.get("type").and_then(Value::as_str) == Some("image"))
            })
            .cloned()
            .collect(),
        Some(Value::Object(_)) => vec![json!({ "kind": "json", "data": content.unwrap() })],
        _ => Vec::new(),
    }
}

/// Whether a line repeats one already read from a kiro 2.x-imported compaction copy:
/// `compact_<summary id>_<id of the line it repeats>`.
fn is_compaction_copy(id: &str, seen: &HashSet<String>) -> bool {
    let Some(rest) = id.strip_prefix("compact_") else {
        return false;
    };
    match rest.find('_') {
        Some(sep) => seen.contains(&rest[sep + 1..]),
        None => false,
    }
}

fn assistant_model_id(p: &Map<String, Value>) -> Option<String> {
    let kiro_meta = p
        .get("_meta")
        .and_then(Value::as_object)
        .and_then(|m| m.get("kiro"))
        .and_then(Value::as_object);
    str_field(p, "modelId")
        .or_else(|| str_field(p, "model"))
        .or_else(|| kiro_meta.and_then(|m| str_field(m, "modelId")))
        .map(str::to_string)
}

/// Reads all entries from a V3 conversation file (`messages.jsonl` or `sub-executions/<id>.jsonl`),
/// deduplicating 2.x compaction copies, handling checkpoint tombstones, steers, and subagents.
pub fn read_v3_entries(file: &Path) -> Vec<TranscriptEntry> {
    let mut out: Vec<TranscriptEntry> = Vec::new();
    let mut tools_by_id: HashMap<String, usize> = HashMap::new();

    let add_tool = |tool: TranscriptToolCall,
                    out: &mut Vec<TranscriptEntry>,
                    tools_by_id: &mut HashMap<String, usize>| {
        if let Some(&idx) = tools_by_id.get(&tool.id)
            && let Some(TranscriptEntry::Item(TranscriptItem::ToolCall { tool: existing })) =
                out.get_mut(idx)
        {
            let kept_content = std::mem::take(&mut existing.content);
            let kept_output = existing.output.take().or(tool.output);
            *existing = TranscriptToolCall {
                content: kept_content,
                output: kept_output,
                ..tool
            };
            return;
        }
        let idx = out.len();
        tools_by_id.insert(tool.id.clone(), idx);
        out.push(TranscriptEntry::Item(TranscriptItem::ToolCall { tool }));
    };

    let mut seen: HashSet<String> = HashSet::new();
    let mut steers: HashMap<String, String> = HashMap::new();

    for line in read_lines(file, None) {
        let copy = is_compaction_copy(&line.id, &seen);
        seen.insert(line.id.clone());
        if copy {
            continue;
        }
        let p = &line.payload;
        let at = parse_timestamp_ms(line.timestamp.as_deref());

        match str_field(p, "type") {
            Some("user") => {
                if str_field(p, "source") == Some("steer") {
                    let text = user_text(p.get("content"));
                    if !text.trim().is_empty() {
                        steers.insert(line.id.clone(), text);
                    }
                    continue;
                }
                let kiro = p
                    .get("_meta")
                    .and_then(Value::as_object)
                    .and_then(|m| m.get("kiro"))
                    .and_then(Value::as_object);
                if kiro.is_some_and(|k| {
                    k.get("syntheticUserMessageReason")
                        .is_some_and(|v| !v.is_null())
                }) {
                    if let Some(ids) = kiro
                        .and_then(|k| k.get("steeringConsumedIds"))
                        .and_then(Value::as_array)
                    {
                        for id_val in ids {
                            let Some(id) = id_val.as_str() else {
                                continue;
                            };
                            let Some(text) = steers.get(id) else {
                                continue;
                            };
                            out.push(TranscriptEntry::Item(TranscriptItem::Message {
                                message: TranscriptMessage {
                                    id: format!("s-{id}"),
                                    role: "user".to_string(),
                                    text: text.clone(),
                                    timestamp: at,
                                    attachments: None,
                                    message_id: None,
                                    steer: Some(true),
                                    model_id: None,
                                },
                            }));
                        }
                    }
                    continue;
                }
                out.push(TranscriptEntry::Prompt {
                    id: line.id,
                    text: user_text(p.get("content")),
                    at_ms: at,
                    timestamp: at,
                });
            }
            Some("tombstone") => {
                if str_field(p, "kind") == Some("checkpoint_revert")
                    && let Some(from) = str_field(p, "effectiveFromMessageId")
                    && let Some(pos) = out
                        .iter()
                        .position(|e| matches!(e, TranscriptEntry::Prompt { id, .. } if id == from))
                {
                    out.truncate(pos);
                    tools_by_id.retain(|_, idx| *idx < pos);
                }
            }
            Some("usage_summary") => {
                let credits: f64 = p
                    .get("promptTurnSummaries")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|s| s.get("usage").and_then(Value::as_f64))
                            .filter(|u| u.is_finite())
                            .sum()
                    })
                    .unwrap_or(0.0);
                let elapsed_ms = p
                    .get("elapsedTime")
                    .and_then(Value::as_f64)
                    .filter(|v| v.is_finite() && *v > 0.0)
                    .map(|v| v.round() as i64);
                if credits > 0.0 || elapsed_ms.is_some() {
                    out.push(TranscriptEntry::Item(TranscriptItem::TurnStats {
                        id: format!("u-{}", line.id),
                        elapsed_ms,
                        credits: (credits > 0.0).then_some(credits),
                    }));
                }
            }
            Some("assistant") => {
                let text = str_field(p, "content").unwrap_or("");
                if text.trim().is_empty() {
                    continue;
                }
                match str_field(p, "operationType") {
                    Some("Summary") => {
                        out.push(TranscriptEntry::Item(TranscriptItem::Compaction {
                            id: format!("c-{}", line.id),
                            summary: text.to_string(),
                            timestamp: at,
                        }));
                    }
                    Some("Reasoning") => {
                        let trimmed = text.trim();
                        if trimmed != HIDDEN_REASONING {
                            out.push(TranscriptEntry::Item(TranscriptItem::Message {
                                message: TranscriptMessage {
                                    id: format!("t-{}", line.id),
                                    role: "thinking".to_string(),
                                    text: trimmed.to_string(),
                                    timestamp: at,
                                    attachments: None,
                                    message_id: None,
                                    steer: None,
                                    model_id: None,
                                },
                            }));
                        }
                    }
                    _ => {
                        out.push(TranscriptEntry::Item(TranscriptItem::Message {
                            message: TranscriptMessage {
                                id: format!("a-{}", line.id),
                                role: "assistant".to_string(),
                                text: text.to_string(),
                                timestamp: at,
                                attachments: None,
                                message_id: None,
                                steer: None,
                                model_id: assistant_model_id(p),
                            },
                        }));
                    }
                }
            }
            Some("tool_call") => {
                let Some(id) = str_field(p, "toolCallId") else {
                    continue;
                };
                let title = str_field(p, "title");
                let kiro_meta = p
                    .get("_meta")
                    .and_then(Value::as_object)
                    .and_then(|m| m.get("kiro"))
                    .and_then(Value::as_object);
                let tool_name = str_field(p, "toolName");
                let args = p.get("args");
                let deferred_args = if tool_name == Some("tool_call") {
                    args.and_then(Value::as_object)
                        .filter(|obj| obj.contains_key("arguments"))
                } else {
                    None
                };
                let input = match deferred_args {
                    Some(obj) => obj.get("arguments").cloned(),
                    None => args.cloned(),
                };
                let kind = str_field(p, "kind")
                    .or_else(|| tool_name.and_then(v3_tool_kind))
                    .map(str::to_string);
                let name = kiro_tool_name(title, kiro_meta)
                    .or_else(|| {
                        deferred_args.and_then(|obj| deferred_mcp_name(str_field(obj, "tool_id")))
                    })
                    .or_else(|| {
                        if kind.is_none() {
                            tool_name.map(str::to_string)
                        } else {
                            None
                        }
                    });
                let status = if str_field(p, "status") == Some("failed") {
                    "failed"
                } else {
                    "completed"
                };

                add_tool(
                    TranscriptToolCall {
                        id: id.to_string(),
                        name,
                        title: title.or(tool_name).unwrap_or(id).to_string(),
                        kind,
                        status: status.to_string(),
                        input,
                        output: None,
                        content: Vec::new(),
                    },
                    &mut out,
                    &mut tools_by_id,
                );
            }
            Some("tool_result") => {
                let Some(tool_id) = str_field(p, "toolCallId") else {
                    continue;
                };
                if let Some(&idx) = tools_by_id.get(tool_id)
                    && let Some(TranscriptEntry::Item(TranscriptItem::ToolCall { tool })) =
                        out.get_mut(idx)
                {
                    tool.status = if p.get("success") == Some(&Value::Bool(false)) {
                        "failed".to_string()
                    } else {
                        "completed".to_string()
                    };
                    tool.content = result_blocks(p.get("content"));
                }
            }
            Some("sub_agent_start") => {
                let name = str_field(p, "subAgentName").unwrap_or("subagent");
                let tool_id = line.id.strip_suffix(START_SUFFIX).unwrap_or(&line.id);
                let mut input_map = Map::new();
                input_map.insert("name".to_string(), Value::String(name.to_string()));
                if let Some(prompt) = str_field(p, "prompt") {
                    input_map.insert("prompt".to_string(), Value::String(prompt.to_string()));
                }
                if let Some(explanation) = str_field(p, "explanation") {
                    input_map.insert(
                        "explanation".to_string(),
                        Value::String(explanation.to_string()),
                    );
                }
                add_tool(
                    TranscriptToolCall {
                        id: tool_id.to_string(),
                        name: Some(SUBAGENT_TOOL.to_string()),
                        title: format!("Sub-agent: {name}"),
                        kind: Some("other".to_string()),
                        status: "failed".to_string(),
                        input: Some(Value::Object(input_map)),
                        output: None,
                        content: Vec::new(),
                    },
                    &mut out,
                    &mut tools_by_id,
                );
            }
            Some("sub_agent_complete") => {
                let Some(tool_id) = line.id.strip_suffix(COMPLETE_SUFFIX) else {
                    continue;
                };
                if let Some(&idx) = tools_by_id.get(tool_id)
                    && let Some(TranscriptEntry::Item(TranscriptItem::ToolCall { tool })) =
                        out.get_mut(idx)
                {
                    tool.status = if str_field(p, "status") == Some("success") {
                        "completed".to_string()
                    } else {
                        "failed".to_string()
                    };
                    tool.output = str_field(p, "response").map(|s| Value::String(s.to_string()));
                }
            }
            _ => {}
        }
    }

    out
}

fn ending_items(e: &StoredTurnEnding) -> Vec<TranscriptItem> {
    let prefix = format!("te{}-", e.id);
    let mut items: Vec<TranscriptItem> = e
        .items
        .iter()
        .filter_map(|v| serde_json::from_value::<TranscriptItem>(v.clone()).ok())
        .map(|it| match it {
            TranscriptItem::Message { mut message } => {
                message.id = format!("{prefix}{}", message.id);
                TranscriptItem::Message { message }
            }
            other => other,
        })
        .collect();

    let end_item = match e.kind {
        TurnEndingKind::Failed => TranscriptItem::TurnError {
            id: format!("{prefix}end"),
            message: e.message.clone().unwrap_or_default(),
            timestamp: Some(e.ended_at),
        },
        TurnEndingKind::Interrupted => TranscriptItem::TurnInterrupted {
            id: format!("{prefix}end"),
            timestamp: Some(e.ended_at),
        },
    };
    items.push(end_item);
    items
}

fn unrecorded_ending_items(e: &StoredTurnEnding) -> Vec<TranscriptItem> {
    let mut out = vec![TranscriptItem::Message {
        message: TranscriptMessage {
            id: format!("te{}-u", e.id),
            role: "user".to_string(),
            text: e.prompt.clone(),
            timestamp: Some(e.started_at),
            attachments: None,
            message_id: None,
            steer: None,
            model_id: None,
        },
    }];
    out.extend(ending_items(e));
    out
}

/// Merges stored turn endings and per-prompt attachments into a session's V3 entries,
/// matching `mergeTranscript` in `server/src/session/kiroFiles.ts`.
pub fn merge_transcript(
    entries: Vec<TranscriptEntry>,
    attachments: Option<&BTreeMap<i64, Vec<MessageAttachment>>>,
    endings: &[StoredTurnEnding],
) -> Vec<TranscriptItem> {
    let mut items: Vec<TranscriptItem> = Vec::new();
    let mut user_ordinal: i64 = 0;
    let mut waiting: Vec<&StoredTurnEnding> = endings.iter().collect();
    let mut replaced = false;

    for entry in entries {
        match entry {
            TranscriptEntry::Item(item) => {
                // A compaction belongs to the conversation, not one turn, so it outlives replacement.
                if !replaced || matches!(item, TranscriptItem::Compaction { .. }) {
                    items.push(item);
                }
            }
            TranscriptEntry::Prompt {
                id,
                text: raw_text,
                at_ms,
                timestamp,
            } => {
                replaced = false;
                let text = strip_attachments_line(&raw_text);
                let mut matched: Option<&StoredTurnEnding> = None;

                if let Some(at) = at_ms {
                    let match_pos = waiting.iter().position(|e| {
                        e.prompt.trim() == text.trim()
                            && at >= e.started_at - STAMP_PAD_MS
                            && at <= e.ended_at + STAMP_PAD_MS
                    });
                    let matched_ptr = match_pos.map(|idx| waiting[idx] as *const StoredTurnEnding);

                    while let Some(&front) = waiting.first() {
                        if matched_ptr.is_some_and(|p| std::ptr::eq(p, front)) {
                            break;
                        }
                        if front.ended_at < at - STAMP_PAD_MS {
                            let e = waiting.remove(0);
                            items.extend(unrecorded_ending_items(e));
                        } else {
                            break;
                        }
                    }

                    if let Some(p) = matched_ptr
                        && let Some(idx) = waiting.iter().position(|&e| std::ptr::eq(e, p))
                    {
                        matched = Some(waiting.remove(idx));
                    }
                }

                let attached = attachments
                    .and_then(|map| map.get(&user_ordinal))
                    .filter(|v| !v.is_empty())
                    .cloned();
                user_ordinal += 1;

                if !text.trim().is_empty() || attached.is_some() {
                    items.push(TranscriptItem::Message {
                        message: TranscriptMessage {
                            id: format!("u-{id}"),
                            role: "user".to_string(),
                            text,
                            timestamp,
                            attachments: attached,
                            message_id: Some(id),
                            steer: None,
                            model_id: None,
                        },
                    });
                }

                if let Some(m) = matched {
                    items.extend(ending_items(m));
                    replaced = true;
                }
            }
        }
    }

    for e in waiting {
        items.extend(unrecorded_ending_items(e));
    }

    items
}

/// Hydrates a session's transcript from kiro's V3 files.
pub fn hydrate_transcript(
    sessions_dir: &Path,
    session_id: &str,
    attachments: Option<&BTreeMap<i64, Vec<MessageAttachment>>>,
    endings: &[StoredTurnEnding],
) -> Vec<TranscriptItem> {
    let Some(dir) = v3_session_dir(sessions_dir, session_id) else {
        return Vec::new();
    };
    merge_transcript(
        read_v3_entries(&dir.join("messages.jsonl")),
        attachments,
        endings,
    )
}

pub fn prompt_stamps(sessions_dir: &Path, session_id: &str) -> Vec<PromptStamp> {
    let Some(dir) = v3_session_dir(sessions_dir, session_id) else {
        return Vec::new();
    };
    read_v3_entries(&dir.join("messages.jsonl"))
        .into_iter()
        .filter_map(|e| match e {
            TranscriptEntry::Prompt { id, at_ms, .. } => Some(PromptStamp { id, at_ms }),
            TranscriptEntry::Item(_) => None,
        })
        .collect()
}

pub fn prompt_count(sessions_dir: &Path, session_id: &str) -> usize {
    prompt_stamps(sessions_dir, session_id).len()
}

/// The subagents a V3 session started, oldest first.
pub fn read_sub_executions(dir: &Path) -> Vec<SubExecution> {
    let mut order: Vec<String> = Vec::new();
    let mut by_id: HashMap<String, SubExecution> = HashMap::new();

    for line in read_lines(&dir.join("messages.jsonl"), Some("\"sub_agent_")) {
        let p = &line.payload;
        let Some(sub_id) = str_field(p, "subSessionId") else {
            continue;
        };
        let at = normalize_iso(line.timestamp.as_deref()).unwrap_or_else(epoch_iso);
        match str_field(p, "type") {
            Some("sub_agent_start") => {
                if !by_id.contains_key(sub_id) {
                    order.push(sub_id.to_string());
                }
                let tool_call_id = line
                    .id
                    .strip_suffix(START_SUFFIX)
                    .unwrap_or(&line.id)
                    .to_string();
                by_id.insert(
                    sub_id.to_string(),
                    SubExecution {
                        session_id: sub_id.to_string(),
                        name: str_field(p, "subAgentName").unwrap_or(sub_id).to_string(),
                        tool_call_id,
                        status: "failed".to_string(),
                        stopped: true,
                        created_at: at.clone(),
                        updated_at: at,
                    },
                );
            }
            Some("sub_agent_complete") => {
                if let Some(sub) = by_id.get_mut(sub_id) {
                    sub.status = if str_field(p, "status") == Some("success") {
                        "completed".to_string()
                    } else {
                        "failed".to_string()
                    };
                    sub.stopped = false;
                    sub.updated_at = at;
                }
            }
            _ => {}
        }
    }

    order
        .into_iter()
        .filter_map(|id| by_id.remove(&id))
        .collect()
}

pub fn list_sub_executions(sessions_dir: &Path, session_id: &str) -> Option<Vec<SubExecution>> {
    let dir = v3_session_dir(sessions_dir, session_id)?;
    Some(read_sub_executions(&dir))
}

/// A subagent's own conversation file, or `None` for an id that cannot name one.
pub fn sub_execution_file(dir: &Path, subagent_id: &str) -> Option<PathBuf> {
    if is_valid_session_id(subagent_id) {
        Some(
            dir.join("sub-executions")
                .join(format!("{subagent_id}.jsonl")),
        )
    } else {
        None
    }
}

/// One subagent's transcript, or `None` if the session has no such subagent.
pub fn hydrate_sub_execution(
    sessions_dir: &Path,
    session_id: &str,
    subagent_id: &str,
) -> Option<Vec<TranscriptItem>> {
    let dir = v3_session_dir(sessions_dir, session_id)?;
    let file = sub_execution_file(&dir, subagent_id)?;
    if !file.is_file() {
        return None;
    }
    Some(merge_transcript(read_v3_entries(&file), None, &[]))
}

/// Slices a hydrated transcript by `(offset, limit)`, clamped to bounds (matching Node's
/// `GET /api/chats/:id/transcript?offset=&limit=`).
pub fn paginate_transcript_offset(
    items: &[TranscriptItem],
    offset: usize,
    limit: usize,
) -> Vec<TranscriptItem> {
    let start = offset.min(items.len());
    let end = start.saturating_add(limit).min(items.len());
    items[start..end].to_vec()
}

/// Slices a hydrated transcript backwards from `before` (exclusive index, defaulting to `total`)
/// taking up to `limit` items, returning `{ items, total, hasMore, oldestSeq }`.
pub fn paginate_transcript_before(
    items: &[TranscriptItem],
    limit: usize,
    before: Option<usize>,
) -> TranscriptPage {
    let total = items.len();
    let end = before.unwrap_or(total).min(total);
    let start = end.saturating_sub(limit);
    let slice = items[start..end].to_vec();
    let has_more = start > 0;
    let oldest_seq = if slice.is_empty() { None } else { Some(start) };
    TranscriptPage {
        items: slice,
        total,
        has_more,
        oldest_seq,
    }
}

// -----------------------------------------------------------------------------
// Turn folding (verbatim port of `shared/src/turnFold.ts`)
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TurnDraft {
    pub items: Vec<TranscriptItem>,
    pub streaming_text: String,
    pub streaming_thought: String,
}

pub fn empty_draft() -> TurnDraft {
    TurnDraft::default()
}

pub fn commit_draft(
    draft: &TurnDraft,
    base_id: &str,
    ts: i64,
    model_id: Option<&str>,
) -> Vec<TranscriptItem> {
    let mut next = draft.items.clone();
    if !draft.streaming_thought.trim().is_empty() {
        next.push(TranscriptItem::Message {
            message: TranscriptMessage {
                id: format!("t-{base_id}"),
                role: "thinking".to_string(),
                text: draft.streaming_thought.trim().to_string(),
                timestamp: Some(ts),
                attachments: None,
                message_id: None,
                steer: None,
                model_id: None,
            },
        });
    }
    if !draft.streaming_text.trim().is_empty() {
        next.push(TranscriptItem::Message {
            message: TranscriptMessage {
                id: format!("a-{base_id}"),
                role: "assistant".to_string(),
                text: draft.streaming_text.clone(),
                timestamp: Some(ts),
                attachments: None,
                message_id: None,
                steer: None,
                model_id: model_id.filter(|s| !s.is_empty()).map(str::to_string),
            },
        });
    }
    next
}

/// Tool calls still running when their turn ended will never report back.
pub fn settle_tools(items: Vec<TranscriptItem>) -> Vec<TranscriptItem> {
    items
        .into_iter()
        .map(|it| match it {
            TranscriptItem::ToolCall { mut tool }
                if tool.status == "pending" || tool.status == "in_progress" =>
            {
                tool.status = "failed".to_string();
                TranscriptItem::ToolCall { tool }
            }
            other => other,
        })
        .collect()
}

/// Applies one ACP `sessionUpdate` JSON object to a [`TurnDraft`].
pub fn fold_session_update(
    mut draft: TurnDraft,
    update: &Value,
    seq: usize,
    ts: i64,
    model_id: Option<&str>,
) -> TurnDraft {
    let Some(obj) = update.as_object() else {
        return draft;
    };
    match str_field(obj, "sessionUpdate") {
        Some("agent_message_chunk") => {
            if let Some(chunk) = obj
                .get("content")
                .and_then(|c| c.get("text"))
                .and_then(Value::as_str)
            {
                draft.streaming_text.push_str(chunk);
            }
            draft
        }
        Some("agent_thought_chunk") => {
            if let Some(chunk) = obj
                .get("content")
                .and_then(|c| c.get("text"))
                .and_then(Value::as_str)
            {
                draft.streaming_thought.push_str(chunk);
            }
            draft
        }
        Some("tool_call") => {
            let tool_call_id = str_field(obj, "toolCallId").unwrap_or("").to_string();
            let title = str_field(obj, "title");
            let kiro_meta = obj
                .get("_meta")
                .and_then(Value::as_object)
                .and_then(|m| m.get("kiro"))
                .and_then(Value::as_object);
            let mut items = commit_draft(&draft, &format!("s-{seq}"), ts, model_id);
            items.push(TranscriptItem::ToolCall {
                tool: TranscriptToolCall {
                    id: tool_call_id.clone(),
                    name: kiro_tool_name(title, kiro_meta),
                    title: title.unwrap_or(&tool_call_id).to_string(),
                    kind: str_field(obj, "kind").map(str::to_string),
                    status: str_field(obj, "status").unwrap_or("pending").to_string(),
                    input: obj.get("rawInput").cloned(),
                    output: None,
                    content: obj
                        .get("content")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default(),
                },
            });
            TurnDraft {
                items,
                streaming_text: String::new(),
                streaming_thought: String::new(),
            }
        }
        Some("tool_call_update") => {
            let Some(target_id) = str_field(obj, "toolCallId") else {
                return draft;
            };
            for item in &mut draft.items {
                if let TranscriptItem::ToolCall { tool } = item
                    && tool.id == target_id
                {
                    if let Some(status) = str_field(obj, "status") {
                        tool.status = status.to_string();
                    }
                    if let Some(raw_output) = obj.get("rawOutput") {
                        tool.output = Some(raw_output.clone());
                    }
                    if let Some(content) = obj.get("content").and_then(Value::as_array) {
                        tool.content = content.clone();
                    }
                }
            }
            draft
        }
        _ => draft,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use tempfile::tempdir;

    fn write_v3_session(
        sessions_dir: &Path,
        id: &str,
        cwd: &str,
        session_json: Value,
        messages: Option<&[Value]>,
    ) -> PathBuf {
        let mut hasher = Sha256::new();
        hasher.update(cwd.as_bytes());
        let ws = &hex::encode(hasher.finalize())[..16];
        let dir = sessions_dir.join(ws).join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("session.json"), session_json.to_string()).unwrap();
        if let Some(lines) = messages {
            let mut buf = String::new();
            for l in lines {
                buf.push_str(&l.to_string());
                buf.push('\n');
            }
            std::fs::write(dir.join("messages.jsonl"), buf).unwrap();
        }
        dir
    }

    fn line(id: &str, ts: &str, payload: Value) -> Value {
        json!({ "id": id, "timestamp": ts, "payload": payload })
    }

    fn summarize(items: &[TranscriptItem]) -> Vec<String> {
        items
            .iter()
            .map(|it| match it {
                TranscriptItem::Message { message } => {
                    format!("{}:{}", message.role, message.text)
                }
                TranscriptItem::ToolCall { tool } => format!(
                    "tool:{}:{}",
                    tool.name.as_deref().or(tool.kind.as_deref()).unwrap_or(""),
                    tool.status
                ),
                TranscriptItem::Compaction { .. } => "compaction".to_string(),
                TranscriptItem::TurnError { .. } => "turn_error".to_string(),
                TranscriptItem::TurnInterrupted { .. } => "turn_interrupted".to_string(),
                TranscriptItem::TurnStats { .. } => "turn_stats".to_string(),
            })
            .collect()
    }

    #[test]
    fn reads_metadata_ignores_cli_v2_dir_and_tracks_loadable() {
        let tmp = tempdir().unwrap();
        let sessions = tmp.path();

        // A kiro 2.x session under cli/ must be completely ignored.
        let v2_dir = sessions.join("cli").join("sess_v2_only");
        std::fs::create_dir_all(&v2_dir).unwrap();
        std::fs::write(
            v2_dir.join("session.json"),
            json!({ "id": "sess_v2_only", "title": "Old", "workspacePaths": ["/tmp/x"] })
                .to_string(),
        )
        .unwrap();
        assert!(!is_loadable(sessions, "sess_v2_only"));
        assert!(read_persisted_session(sessions, "sess_v2_only").is_none());

        write_v3_session(
            sessions,
            "sess_meta",
            "/work/app",
            json!({
                "id": "sess_meta",
                "title": "New Session",
                "agentMode": "kiro-desk",
                "modelId": "claude-haiku-4.5",
                "workspacePaths": ["/work/app"],
                "createdAt": "2026-11-07T06:39:07.031Z",
                "lastModifiedAt": "2026-11-07T06:39:15.621Z"
            }),
            None,
        );
        assert!(is_loadable(sessions, "sess_meta"));
        assert!(!is_loadable(sessions, "../escape"));

        let s = read_persisted_session(sessions, "sess_meta").unwrap();
        assert_eq!(s.session_id, "sess_meta");
        assert_eq!(s.title, "");
        assert_eq!(s.cwd, "/work/app");
        assert_eq!(s.agent_id.as_deref(), Some("kiro-desk"));
        assert_eq!(s.model_id.as_deref(), Some("claude-haiku-4.5"));
        assert_eq!(s.updated_at, "2026-11-07T06:39:15.621Z");
    }

    #[test]
    fn reads_tail_context_usage_and_latest_prompt_timestamp() {
        let tmp = tempdir().unwrap();
        let sessions = tmp.path();

        let big = "x".repeat(40_000);
        write_v3_session(
            sessions,
            "sess_tail",
            "/work/app",
            json!({
                "id": "sess_tail",
                "title": "Tail Test",
                "workspacePaths": ["/work/app"],
                "createdAt": "2026-09-14T16:40:00Z",
                "lastModifiedAt": "2026-11-07T18:12:09.240Z"
            }),
            Some(&[
                line(
                    "m1",
                    "2026-09-14T16:44:38Z",
                    json!({ "type": "session_metadata", "key": "contextUsage", "value": { "usagePercentage": 1.5 } }),
                ),
                line(
                    "m2",
                    "2026-09-14T16:44:39Z",
                    json!({ "type": "user", "content": "first" }),
                ),
                line(
                    "m3",
                    "2026-09-14T16:47:07Z",
                    json!({ "type": "user", "content": big }),
                ),
                line(
                    "m4",
                    "2026-11-07T18:12:09.189Z",
                    json!({ "type": "assistant", "content": "reply" }),
                ),
                line(
                    "m5",
                    "2026-11-07T18:12:09.189Z",
                    json!({ "type": "session_metadata", "key": "contextUsage", "value": { "usagePercentage": 8.333 } }),
                ),
            ]),
        );

        let s = read_persisted_session(sessions, "sess_tail").unwrap();
        assert_eq!(s.context_usage_percentage, Some(8.333));
        assert_eq!(s.updated_at, "2026-09-14T16:47:07.000Z");
    }

    #[test]
    fn hydrates_messages_tools_compaction_dedup_subagents_and_pagination() {
        let tmp = tempdir().unwrap();
        let sessions = tmp.path();
        let ts = "2026-11-07T06:39:09.132Z";

        let dir = write_v3_session(
            sessions,
            "sess_full",
            "/work/app",
            json!({
                "id": "sess_full",
                "title": "Full",
                "workspacePaths": ["/work/app"]
            }),
            Some(&[
                line("p1", ts, json!({ "type": "user", "content": "Run it" })),
                line(
                    "r0",
                    ts,
                    json!({ "type": "assistant", "operationType": "Reasoning", "content": "..." }),
                ),
                line(
                    "r1",
                    ts,
                    json!({ "type": "assistant", "operationType": "Reasoning", "content": "\nThinking out loud.\n" }),
                ),
                line(
                    "tc1",
                    ts,
                    json!({
                        "type": "tool_call",
                        "toolCallId": "sh-1",
                        "toolName": "execute_bash",
                        "title": "Print hello",
                        "args": { "command": "echo hi" },
                        "status": "pending"
                    }),
                ),
                line(
                    "tr1",
                    ts,
                    json!({ "type": "tool_result", "toolCallId": "sh-1", "content": "Output:\nhi", "success": true }),
                ),
                line(
                    "mcp1",
                    ts,
                    json!({
                        "type": "tool_call",
                        "toolCallId": "mcp-1",
                        "toolName": "tool_call",
                        "title": "Tool Call",
                        "args": { "tool_id": "tool::kiro-desk::show_choice", "arguments": { "lead_in": "Pick" } },
                        "status": "pending"
                    }),
                ),
                line(
                    "invoke-1-sub-agent-start",
                    ts,
                    json!({ "type": "sub_agent_start", "subSessionId": "sub-1", "subAgentName": "explorer", "prompt": "Scan." }),
                ),
                line(
                    "invoke-1-sub-agent-complete",
                    ts,
                    json!({ "type": "sub_agent_complete", "subSessionId": "sub-1", "response": "Done.", "status": "success" }),
                ),
                line(
                    "a1",
                    ts,
                    json!({ "type": "assistant", "operationType": "Say", "content": "All set." }),
                ),
                line(
                    "sum1",
                    ts,
                    json!({ "type": "assistant", "operationType": "Summary", "content": "Compacted." }),
                ),
                // Duplicated 2.x compaction copies must be skipped
                line(
                    "compact_s1_p1",
                    ts,
                    json!({ "type": "user", "content": "Run it" }),
                ),
                line(
                    "compact_s1_a1",
                    ts,
                    json!({ "type": "assistant", "operationType": "Say", "content": "All set." }),
                ),
                // Unmatched compact_ id is kept
                line(
                    "compact_s1_new",
                    ts,
                    json!({ "type": "user", "content": "After compaction" }),
                ),
                line(
                    "u1",
                    ts,
                    json!({ "type": "usage_summary", "promptTurnSummaries": [{ "usage": 1.25 }, { "usage": 0.75 }], "elapsedTime": 2500 }),
                ),
            ]),
        );

        // Write sub-execution file
        let sub_dir = dir.join("sub-executions");
        std::fs::create_dir_all(&sub_dir).unwrap();
        std::fs::write(
            sub_dir.join("sub-1.jsonl"),
            format!(
                "{}\n{}\n",
                line("sp1", ts, json!({ "type": "user", "content": "Scan." })),
                line(
                    "sa1",
                    ts,
                    json!({ "type": "assistant", "content": "Found 3 files." })
                ),
            ),
        )
        .unwrap();

        let items = hydrate_transcript(sessions, "sess_full", None, &[]);
        assert_eq!(
            summarize(&items),
            vec![
                "user:Run it",
                "thinking:Thinking out loud.",
                "tool:execute:completed",
                "tool:kiro-desk/show_choice:completed",
                "tool:invoke_sub_agent:completed",
                "assistant:All set.",
                "compaction",
                "user:After compaction",
                "turn_stats",
            ]
        );
        assert_eq!(prompt_count(sessions, "sess_full"), 2);
        assert!((session_credits(sessions, "sess_full").unwrap() - 2.0).abs() < 1e-9);

        // Sub-executions listing and hydration
        let subs = list_sub_executions(sessions, "sess_full").unwrap();
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0].session_id, "sub-1");
        assert_eq!(subs[0].tool_call_id, "invoke-1");
        assert_eq!(subs[0].status, "completed");
        assert!(!subs[0].stopped);

        let sub_items = hydrate_sub_execution(sessions, "sess_full", "sub-1").unwrap();
        assert_eq!(
            summarize(&sub_items),
            vec!["user:Scan.", "assistant:Found 3 files."]
        );
        assert!(hydrate_sub_execution(sessions, "sess_full", "../escape").is_none());

        // Cursor pagination (before / limit / hasMore / oldestSeq)
        let page1 = paginate_transcript_before(&items, 4, None);
        assert_eq!(page1.total, 9);
        assert_eq!(page1.items.len(), 4);
        assert!(page1.has_more);
        assert_eq!(page1.oldest_seq, Some(5));

        let page2 = paginate_transcript_before(&items, 4, page1.oldest_seq);
        assert_eq!(page2.items.len(), 4);
        assert!(page2.has_more);
        assert_eq!(page2.oldest_seq, Some(1));

        let page3 = paginate_transcript_before(&items, 4, page2.oldest_seq);
        assert_eq!(page3.items.len(), 1);
        assert!(!page3.has_more);
        assert_eq!(page3.oldest_seq, Some(0));

        // Offset pagination
        let slice = paginate_transcript_offset(&items, 2, 3);
        assert_eq!(slice.len(), 3);
        assert_eq!(slice[0], items[2]);
    }

    #[test]
    fn turn_fold_commits_streamed_text_and_settles_running_tools() {
        let mut draft = empty_draft();
        draft = fold_session_update(
            draft,
            &json!({ "sessionUpdate": "agent_thought_chunk", "content": { "text": "Plan" } }),
            1,
            1000,
            Some("claude-4"),
        );
        draft = fold_session_update(
            draft,
            &json!({ "sessionUpdate": "agent_message_chunk", "content": { "text": "Working" } }),
            2,
            1001,
            Some("claude-4"),
        );
        draft = fold_session_update(
            draft,
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "tc1",
                "title": "@kiro-desk/show_widget",
                "status": "in_progress",
                "_meta": { "kiro": { "serverName": "kiro-desk" } }
            }),
            3,
            1002,
            Some("claude-4"),
        );
        let settled = settle_tools(commit_draft(&draft, "end", 1003, Some("claude-4")));
        assert_eq!(
            summarize(&settled),
            vec![
                "thinking:Plan",
                "assistant:Working",
                "tool:kiro-desk/show_widget:failed"
            ]
        );
    }

    #[test]
    fn merges_attachments_turn_endings_steers_checkpoint_reverts_and_serializes_dto_shapes() {
        let tmp = tempdir().unwrap();
        let sessions = tmp.path();

        write_v3_session(
            sessions,
            "sess_merge",
            "/work/app",
            json!({ "id": "sess_merge", "workspacePaths": ["/work/app"] }),
            Some(&[
                line(
                    "p1",
                    "2026-11-07T06:00:10.000Z",
                    json!({ "type": "user", "content": "Attached files: /tmp/a.png\nFirst prompt" }),
                ),
                line(
                    "s1",
                    "2026-11-07T06:00:11.000Z",
                    json!({ "type": "user", "source": "steer", "content": "Wait, also check tests" }),
                ),
                line(
                    "syn1",
                    "2026-11-07T06:00:12.000Z",
                    json!({
                        "type": "user",
                        "content": "wrapper",
                        "_meta": { "kiro": { "syntheticUserMessageReason": "steering", "steeringConsumedIds": ["s1"] } }
                    }),
                ),
                line(
                    "a1",
                    "2026-11-07T06:00:13.000Z",
                    json!({ "type": "assistant", "content": "Partial reply" }),
                ),
                line(
                    "p2",
                    "2026-11-07T06:00:20.000Z",
                    json!({ "type": "user", "content": "To be reverted" }),
                ),
                line(
                    "a2",
                    "2026-11-07T06:00:21.000Z",
                    json!({ "type": "assistant", "content": "Reverted reply" }),
                ),
                line(
                    "tb1",
                    "2026-11-07T06:00:22.000Z",
                    json!({ "type": "tombstone", "kind": "checkpoint_revert", "effectiveFromMessageId": "p2" }),
                ),
                line(
                    "p3",
                    "2026-11-07T06:00:30.000Z",
                    json!({ "type": "user", "content": "Broken turn" }),
                ),
                line(
                    "a3",
                    "2026-11-07T06:00:31.000Z",
                    json!({ "type": "assistant", "content": "Dropped by ending" }),
                ),
                line(
                    "sum3",
                    "2026-11-07T06:00:32.000Z",
                    json!({ "type": "assistant", "operationType": "Summary", "content": "Kept compaction" }),
                ),
            ]),
        );

        let mut attachments = BTreeMap::new();
        attachments.insert(
            0,
            vec![MessageAttachment {
                path: "/tmp/a.png".to_string(),
                name: "a.png".to_string(),
                size: 42,
                kind: "image".to_string(),
            }],
        );

        let p3_ms = parse_timestamp_ms(Some("2026-11-07T06:00:30.000Z")).unwrap();
        let endings = vec![
            StoredTurnEnding {
                id: 1,
                started_at: p3_ms - 500,
                ended_at: p3_ms + 1000,
                prompt: "Broken turn".to_string(),
                kind: TurnEndingKind::Failed,
                message: Some("Network drop".to_string()),
                items: vec![json!({
                    "type": "message",
                    "message": { "id": "m0", "role": "assistant", "text": "Before crash" }
                })],
            },
            StoredTurnEnding {
                id: 2,
                started_at: p3_ms + 5000,
                ended_at: p3_ms + 6000,
                prompt: "Never reached kiro".to_string(),
                kind: TurnEndingKind::Interrupted,
                message: None,
                items: vec![],
            },
        ];

        let items = hydrate_transcript(sessions, "sess_merge", Some(&attachments), &endings);
        assert_eq!(
            summarize(&items),
            vec![
                "user:First prompt",
                "user:Wait, also check tests",
                "assistant:Partial reply",
                "user:Broken turn",
                "assistant:Before crash",
                "turn_error",
                "compaction",
                "user:Never reached kiro",
                "turn_interrupted",
            ]
        );

        // Verify attachments and steer flag
        let TranscriptItem::Message { message: first } = &items[0] else {
            panic!("expected user message");
        };
        assert_eq!(first.attachments.as_ref().unwrap().len(), 1);
        let TranscriptItem::Message { message: steer } = &items[1] else {
            panic!("expected steer message");
        };
        assert_eq!(steer.steer, Some(true));

        // Verify JSON wire format of TurnStats matches shared/src/rest-dto.ts
        let stats_json = serde_json::to_value(TranscriptItem::TurnStats {
            id: "u-1".to_string(),
            elapsed_ms: Some(1234),
            credits: Some(0.5),
        })
        .unwrap();
        assert_eq!(
            stats_json,
            json!({ "type": "turn_stats", "id": "u-1", "elapsedMs": 1234, "credits": 0.5 })
        );
    }
}
