//! `kiro-cli` metadata helpers for models, agents, defaults, MCP servers, and skills,
//! matching `server/src/session/models.ts`, `agents.ts`, and `kiroTools.ts`.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use kiro_desk_core::config::Config;
use kiro_desk_core::db::{Database, KiroModelRow};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::process::Command;
use tokio::sync::Mutex as AsyncMutex;
use tracing::info;

use crate::protocol::AgentMode;

const AGENTS_CACHE_TTL: Duration = Duration::from_secs(15);
const DEFAULT_AGENT_CACHE_TTL: Duration = Duration::from_secs(30);

/// Mapped from `kiro-cli chat --list-models -f json`, matching `ModelInfo` in `rest-dto.ts`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub model_id: String,
    pub model_name: String,
    pub description: String,
    pub context_window_tokens: u64,
    pub rate_multiplier: f64,
    pub rate_unit: String,
    pub is_default: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort_levels: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<String>,
}

/// An MCP server in kiro's global `mcp.json`. Environment values are never sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerInfo {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub args: Vec<String>,
    pub env_keys: Vec<String>,
    pub disabled: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerInput {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub args: Option<Vec<String>>,
    #[serde(default)]
    pub env: Option<HashMap<String, String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillInfo {
    pub name: String,
    pub description: String,
    pub path: String,
}

#[derive(Debug, Deserialize)]
struct RawModelList {
    models: Vec<RawModel>,
    #[serde(default)]
    default_model: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawModel {
    model_id: String,
    model_name: String,
    description: String,
    context_window_tokens: u64,
    rate_multiplier: f64,
    rate_unit: String,
    #[serde(default)]
    default_model: Option<bool>,
}

struct CachedModels {
    models: Vec<ModelInfo>,
    user_efforts: HashMap<String, String>,
}

struct CachedAgents {
    at: Instant,
    agents: Vec<AgentMode>,
}

/// Per-server cached helper for `kiro-cli` metadata and `~/.kiro` tool configuration.
pub struct KiroCliService {
    config: Config,
    db: Arc<Database>,
    models_cache: AsyncMutex<Option<CachedModels>>,
    agents_cache: AsyncMutex<Option<CachedAgents>>,
    live_modes: StdMutex<Option<Vec<AgentMode>>>,
    default_agent_cache: AsyncMutex<Option<(Instant, Option<String>)>>,
}

impl KiroCliService {
    pub fn new(config: Config, db: Arc<Database>) -> Self {
        Self {
            config,
            db,
            models_cache: AsyncMutex::new(None),
            agents_cache: AsyncMutex::new(None),
            live_modes: StdMutex::new(None),
            default_agent_cache: AsyncMutex::new(None),
        }
    }

    pub fn kiro_home(&self) -> PathBuf {
        self.config
            .kiro_sessions_dir
            .parent()
            .unwrap_or_else(|| Path::new("/"))
            .to_path_buf()
    }

    fn mcp_file(&self) -> PathBuf {
        self.kiro_home().join("settings").join("mcp.json")
    }

    async fn exec_kiro(&self, args: &[&str]) -> Result<(String, String), String> {
        let output = Command::new(&self.config.kiro_bin)
            .args(args)
            .output()
            .await
            .map_err(|e| e.to_string())?;
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        if !output.status.success() {
            let msg = if stderr.trim().is_empty() {
                format!("kiro exited with status {}", output.status)
            } else {
                stderr.trim().to_string()
            };
            return Err(msg);
        }
        Ok((stdout, stderr))
    }

    async fn read_setting(&self, key: &str) -> Option<Value> {
        let (stdout, _) = self
            .exec_kiro(&["settings", key, "-f", "json"])
            .await
            .ok()?;
        serde_json::from_str(&stdout).ok()
    }

    async fn write_setting(&self, key: &str, value: &str) -> Result<(), String> {
        self.exec_kiro(&["settings", key, value]).await?;
        Ok(())
    }

    pub async fn kiro_version(&self) -> Option<String> {
        let (stdout, _) = self.exec_kiro(&["--version"]).await.ok()?;
        let trimmed = stdout.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    }

    // -------------------------------------------------------------------------
    // Models
    // -------------------------------------------------------------------------

    async fn configured_default_model(&self) -> Option<String> {
        match self.read_setting("chat.defaultModel").await {
            Some(Value::String(s)) if !s.is_empty() => Some(s),
            _ => None,
        }
    }

    async fn configured_efforts(&self) -> HashMap<String, String> {
        let mut out = HashMap::new();
        let Some(Value::Object(map)) = self.read_setting("chat.modelDefaults").await else {
            return out;
        };
        for (model_id, settings) in map {
            let Some(obj) = settings.as_object() else {
                continue;
            };
            for section in obj.values() {
                if let Some(effort) = section
                    .as_object()
                    .and_then(|s| s.get("effort"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    out.insert(model_id, effort.to_string());
                    break;
                }
            }
        }
        out
    }

    pub async fn list_models(&self) -> Result<Vec<ModelInfo>, String> {
        let mut guard = self.models_cache.lock().await;
        if guard.is_none() {
            let (stdout, _) = self
                .exec_kiro(&["chat", "--list-models", "-f", "json"])
                .await?;
            let parsed: RawModelList = serde_json::from_str(&stdout).map_err(|e| e.to_string())?;
            let (configured, user_efforts) =
                tokio::join!(self.configured_default_model(), self.configured_efforts());
            let preferred = configured
                .filter(|c| parsed.models.iter().any(|m| m.model_id == *c))
                .or(parsed.default_model);
            let models: Vec<ModelInfo> = parsed
                .models
                .into_iter()
                .enumerate()
                .map(|(i, m)| {
                    let is_default = match preferred.as_deref() {
                        Some(p) => m.model_id == p,
                        None => m.default_model.unwrap_or(i == 0),
                    };
                    ModelInfo {
                        model_id: m.model_id,
                        model_name: m.model_name,
                        description: m.description,
                        context_window_tokens: m.context_window_tokens,
                        rate_multiplier: m.rate_multiplier,
                        rate_unit: m.rate_unit,
                        is_default,
                        effort_levels: None,
                        recommended_effort: None,
                        default_effort: None,
                    }
                })
                .collect();
            info!(
                count = models.len(),
                default = preferred.as_deref().unwrap_or(""),
                "loaded model list"
            );
            *guard = Some(CachedModels {
                models,
                user_efforts,
            });
        }
        let cached = guard.as_ref().expect("populated above");
        let known = self.db.list_kiro_models().unwrap_or_default();
        Ok(cached
            .models
            .iter()
            .map(|m| with_kiro_details(m, &known, &cached.user_efforts))
            .collect())
    }

    pub async fn default_model_id(&self) -> Option<String> {
        self.list_models()
            .await
            .ok()?
            .into_iter()
            .find(|m| m.is_default)
            .map(|m| m.model_id)
    }

    pub async fn default_effort_for(&self, model_id: Option<&str>) -> Option<String> {
        let model_id = model_id?;
        self.list_models()
            .await
            .ok()?
            .into_iter()
            .find(|m| m.model_id == model_id)
            .and_then(|m| m.default_effort)
    }

    pub async fn invalidate_models(&self) {
        *self.models_cache.lock().await = None;
    }

    pub async fn set_default_model(&self, model_id: &str) -> Result<(), String> {
        let models = self.list_models().await?;
        if !models.iter().any(|m| m.model_id == model_id) {
            return Err(format!("Unknown model: {model_id}"));
        }
        self.write_setting("chat.defaultModel", model_id).await?;
        self.invalidate_models().await;
        Ok(())
    }

    pub async fn set_default_effort(&self, model_id: &str, level: &str) -> Result<(), String> {
        let models = self.list_models().await?;
        let model = models.iter().find(|m| m.model_id == model_id);
        let valid = model
            .and_then(|m| m.effort_levels.as_ref())
            .is_some_and(|levels| levels.iter().any(|l| l == level));
        if !valid {
            return Err(format!("{model_id} has no effort level {level}"));
        }

        let mut all: Map<String, Value> = match self.read_setting("chat.modelDefaults").await {
            Some(Value::Object(map)) => map,
            _ => Map::new(),
        };
        let mut entry = all
            .get(model_id)
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();

        let existing_section = entry
            .iter()
            .find(|(_, v)| {
                v.as_object()
                    .and_then(|s| s.get("effort"))
                    .and_then(Value::as_str)
                    .is_some()
            })
            .map(|(k, _)| k.clone());

        let known = self.db.list_kiro_models().unwrap_or_default();
        let section = existing_section
            .or_else(|| known.get(model_id).and_then(|k| k.effort_key.clone()))
            .unwrap_or_else(|| {
                if model_id.starts_with("claude") {
                    "output_config".to_string()
                } else {
                    "reasoning".to_string()
                }
            });

        let mut section_obj = entry
            .get(&section)
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        section_obj.insert("effort".to_string(), Value::String(level.to_string()));
        entry.insert(section, Value::Object(section_obj));
        all.insert(model_id.to_string(), Value::Object(entry));

        let serialized = serde_json::to_string(&all).map_err(|e| e.to_string())?;
        self.write_setting("chat.modelDefaults", &serialized)
            .await?;
        self.invalidate_models().await;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Agents
    // -------------------------------------------------------------------------

    pub fn remember_modes(&self, modes: Vec<AgentMode>) {
        if !modes.is_empty() {
            *self.live_modes.lock().expect("live_modes mutex") = Some(modes);
        }
    }

    pub async fn invalidate_agents(&self) {
        *self.live_modes.lock().expect("live_modes mutex") = None;
        *self.agents_cache.lock().await = None;
    }

    pub async fn list_agents(&self) -> Vec<AgentMode> {
        if let Some(modes) = self.live_modes.lock().expect("live_modes mutex").clone() {
            return modes;
        }
        let mut guard = self.agents_cache.lock().await;
        if let Some(cached) = guard.as_ref()
            && cached.at.elapsed() < AGENTS_CACHE_TTL
        {
            return cached.agents.clone();
        }

        let default_mode = AgentMode {
            id: "vibe".to_string(),
            name: "Default".to_string(),
            description: Some("General coding assistance".to_string()),
            meta: None,
        };
        let mut found = vec![default_mode];

        if let Ok(output) = Command::new(&self.config.kiro_bin)
            .args(["agent", "list"])
            .current_dir(&self.config.default_cwd)
            .output()
            .await
            && output.status.success()
        {
            let combined = format!(
                "{}\n{}",
                String::from_utf8_lossy(&output.stderr),
                String::from_utf8_lossy(&output.stdout)
            );
            for raw_line in combined.lines() {
                let line = strip_ansi(raw_line);
                if let Some(id) = parse_agent_list_row(&line)
                    && !found.iter().any(|a| a.id == id)
                {
                    found.push(AgentMode {
                        id: id.clone(),
                        name: id,
                        description: None,
                        meta: None,
                    });
                }
            }
        }

        *guard = Some(CachedAgents {
            at: Instant::now(),
            agents: found.clone(),
        });
        found
    }

    pub async fn configured_default_agent(&self) -> Option<String> {
        let mut guard = self.default_agent_cache.lock().await;
        if let Some((at, value)) = guard.as_ref()
            && at.elapsed() < DEFAULT_AGENT_CACHE_TTL
        {
            return value.clone();
        }
        let value = match self.read_setting("chat.defaultAgent").await {
            Some(Value::String(s)) if !s.is_empty() => Some(s),
            _ => None,
        };
        *guard = Some((Instant::now(), value.clone()));
        value
    }

    pub async fn set_default_agent(&self, agent_id: &str) -> Result<(), String> {
        self.write_setting("chat.defaultAgent", agent_id).await?;
        *self.default_agent_cache.lock().await = None;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // MCP servers & Skills
    // -------------------------------------------------------------------------

    fn read_mcp_file(&self) -> Result<Map<String, Value>, String> {
        let file = self.mcp_file();
        match std::fs::read_to_string(&file) {
            Ok(text) => match serde_json::from_str::<Value>(&text) {
                Ok(Value::Object(obj)) => Ok(obj),
                Ok(_) => Ok(Map::new()),
                Err(err) => Err(format!("Could not read {}: {err}", file.display())),
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
            Err(err) => Err(format!("Could not read {}: {err}", file.display())),
        }
    }

    fn write_mcp_file(&self, data: &Map<String, Value>) -> Result<(), String> {
        let file = self.mcp_file();
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(&file)
                .map(|m| m.permissions().mode() & 0o777)
                .unwrap_or(0o600)
        };
        let suffix: u64 = rand::random();
        let tmp = file.with_file_name(format!(
            "mcp.json.kiro-desk-{}-{suffix:016x}",
            std::process::id()
        ));
        let json = format!(
            "{}\n",
            serde_json::to_string_pretty(&Value::Object(data.clone())).map_err(|e| e.to_string())?
        );
        std::fs::write(&tmp, json.as_bytes()).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode));
        }
        std::fs::rename(&tmp, &file).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            e.to_string()
        })?;
        Ok(())
    }

    pub fn list_mcp_servers(&self) -> Result<Vec<McpServerInfo>, String> {
        let data = self.read_mcp_file()?;
        let Some(servers) = data.get("mcpServers").and_then(Value::as_object) else {
            return Ok(Vec::new());
        };
        let mut out = Vec::with_capacity(servers.len());
        for (name, val) in servers {
            let Some(obj) = val.as_object() else {
                continue;
            };
            let command = obj
                .get("command")
                .and_then(Value::as_str)
                .map(str::to_string);
            let url = obj.get("url").and_then(Value::as_str).map(str::to_string);
            let args = obj
                .get("args")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let env_keys = obj
                .get("env")
                .and_then(Value::as_object)
                .map(|m| m.keys().cloned().collect())
                .unwrap_or_default();
            let disabled = obj
                .get("disabled")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            out.push(McpServerInfo {
                name: name.clone(),
                command,
                url,
                args,
                env_keys,
                disabled,
            });
        }
        Ok(out)
    }

    pub fn add_mcp_server(&self, input: McpServerInput) -> Result<(), String> {
        let name = input.name.trim().to_string();
        if !is_valid_server_name(&name) {
            return Err("A name is letters, digits, dots, dashes and underscores".to_string());
        }
        let command = input
            .command
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let url = input
            .url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if command.is_some() == url.is_some() {
            return Err("Give either a command or a URL".to_string());
        }
        if let Some(ref u) = url
            && !(u.starts_with("http://") || u.starts_with("https://"))
        {
            return Err("The URL must start with http:// or https://".to_string());
        }

        let mut env_obj = Map::new();
        if let Some(env) = input.env {
            for (k, v) in env {
                if !is_valid_env_key(&k) {
                    return Err(format!("Bad environment variable: {k}"));
                }
                env_obj.insert(k, Value::String(v));
            }
        }

        let mut data = self.read_mcp_file()?;
        let mut servers = data
            .get("mcpServers")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        if servers.contains_key(&name) {
            return Err(format!("A server named {name} already exists"));
        }

        let mut entry = Map::new();
        if let Some(u) = url {
            entry.insert("url".to_string(), Value::String(u));
        } else if let Some(cmd) = command {
            entry.insert("command".to_string(), Value::String(cmd));
            let args: Vec<Value> = input
                .args
                .unwrap_or_default()
                .into_iter()
                .map(Value::String)
                .collect();
            entry.insert("args".to_string(), Value::Array(args));
        }
        if !env_obj.is_empty() {
            entry.insert("env".to_string(), Value::Object(env_obj));
        }
        servers.insert(name, Value::Object(entry));
        data.insert("mcpServers".to_string(), Value::Object(servers));
        self.write_mcp_file(&data)
    }

    pub fn set_mcp_server_disabled(&self, name: &str, disabled: bool) -> Result<(), String> {
        let mut data = self.read_mcp_file()?;
        let mut servers = data
            .get("mcpServers")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let Some(mut entry) = servers.get(name).and_then(Value::as_object).cloned() else {
            return Err(format!("No server named {name}"));
        };
        if disabled {
            entry.insert("disabled".to_string(), Value::Bool(true));
        } else {
            entry.remove("disabled");
        }
        servers.insert(name.to_string(), Value::Object(entry));
        data.insert("mcpServers".to_string(), Value::Object(servers));
        self.write_mcp_file(&data)
    }

    pub fn remove_mcp_server(&self, name: &str) -> Result<(), String> {
        let mut data = self.read_mcp_file()?;
        let mut servers = data
            .get("mcpServers")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        if servers.remove(name).is_none() {
            return Err(format!("No server named {name}"));
        }
        data.insert("mcpServers".to_string(), Value::Object(servers));
        self.write_mcp_file(&data)
    }

    pub fn list_skills(&self) -> Vec<SkillInfo> {
        let dir = self.kiro_home().join("skills");
        let Ok(read_dir) = std::fs::read_dir(&dir) else {
            return Vec::new();
        };
        let mut entries: Vec<String> = read_dir
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_type()
                    .map(|ft| ft.is_dir() || ft.is_symlink())
                    .unwrap_or(false)
            })
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        entries.sort();

        let mut out = Vec::new();
        for name in entries {
            let file = dir.join(&name).join("SKILL.md");
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            let meta = parse_front_matter(&text);
            let skill_name = meta
                .get("name")
                .filter(|s| !s.is_empty())
                .cloned()
                .unwrap_or(name);
            let description = meta.get("description").cloned().unwrap_or_default();
            out.push(SkillInfo {
                name: skill_name,
                description,
                path: file.to_string_lossy().into_owned(),
            });
        }
        out
    }
}

fn with_kiro_details(
    m: &ModelInfo,
    known: &BTreeMap<String, KiroModelRow>,
    user_efforts: &HashMap<String, String>,
) -> ModelInfo {
    let mut out = m.clone();
    let Some(k) = known.get(&m.model_id) else {
        return out;
    };
    if let Some(ref name) = k.name
        && !name.is_empty()
    {
        out.model_name = name.clone();
    }
    if k.levels.is_empty() {
        return out;
    }
    let own = user_efforts.get(&m.model_id);
    let fallback = k
        .recommended
        .as_ref()
        .filter(|r| k.levels.contains(r))
        .cloned();
    let default_effort = own
        .filter(|o| k.levels.contains(o))
        .cloned()
        .or_else(|| fallback.clone());
    out.effort_levels = Some(k.levels.clone());
    out.recommended_effort = fallback;
    out.default_effort = default_effort;
    out
}

fn is_valid_server_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 {
        return false;
    }
    if !bytes[0].is_ascii_alphanumeric() {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

fn is_valid_env_key(key: &str) -> bool {
    let bytes = key.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    if !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_') {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
}

fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for nc in chars.by_ref() {
                if nc == 'm' {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Parses rows like `  * name   Global  description` or `name  Local`.
fn parse_agent_list_row(line: &str) -> Option<String> {
    let mut s = line;
    // Allow up to 2 leading spaces.
    let mut spaces = 0;
    while s.starts_with(' ') && spaces < 2 {
        s = &s[1..];
        spaces += 1;
    }
    if let Some(rest) = s.strip_prefix("* ") {
        s = rest;
    }
    let id_len = s
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        .count();
    if id_len == 0 {
        return None;
    }
    let id = &s[..id_len];
    let after = &s[id_len..];
    // Require at least 2 spaces between id and scope.
    let gap = after
        .bytes()
        .take_while(|b| b.is_ascii_whitespace())
        .count();
    if gap < 2 {
        return None;
    }
    let rest = &after[gap..];
    let scope_ok = ["Global", "Workspace", "Local"].iter().any(|scope| {
        rest.strip_prefix(scope)
            .is_some_and(|tail| tail.is_empty() || tail.starts_with(char::is_whitespace))
    });
    if scope_ok { Some(id.to_string()) } else { None }
}

fn parse_front_matter(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Some(rest) = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))
    else {
        return out;
    };
    for line in rest.lines() {
        if line.trim_end() == "---" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            if !key.is_empty()
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphabetic() || matches!(b, b'_' | b'-'))
            {
                let val = v.trim();
                let unquoted = val
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .or_else(|| val.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
                    .unwrap_or(val)
                    .trim();
                out.insert(key.to_string(), unquoted.to_string());
            }
        }
    }
    out
}
