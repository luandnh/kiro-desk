use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::{SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::paths::restrict_mode;
use crate::titles::sanitize_title;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS chats (
  chat_id         TEXT PRIMARY KEY,
  session_id      TEXT UNIQUE,
  title           TEXT,
  cwd             TEXT,
  pinned          INTEGER NOT NULL DEFAULT 0,
  project_id      TEXT,
  source          TEXT,
  permission_mode TEXT NOT NULL DEFAULT 'auto',
  parent_chat_id  TEXT,
  branched_from_message_id TEXT,
  ephemeral       INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS projects (
  project_id   TEXT PRIMARY KEY,
  name         TEXT NOT NULL,
  cwd          TEXT NOT NULL UNIQUE,
  created_at   TEXT NOT NULL,
  last_used_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS logins (
  id           TEXT PRIMARY KEY,
  hash         TEXT NOT NULL UNIQUE,
  created_at   TEXT NOT NULL,
  last_seen_at TEXT NOT NULL,
  user_agent   TEXT
);
CREATE INDEX IF NOT EXISTS logins_hash ON logins (hash);
CREATE TABLE IF NOT EXISTS message_attachments (
  chat_id  TEXT    NOT NULL,
  ordinal  INTEGER NOT NULL,
  path     TEXT    NOT NULL,
  name     TEXT    NOT NULL,
  size     INTEGER NOT NULL,
  kind     TEXT    NOT NULL,
  PRIMARY KEY (chat_id, ordinal, path)
);
CREATE TABLE IF NOT EXISTS turn_endings (
  id         INTEGER PRIMARY KEY AUTOINCREMENT,
  chat_id    TEXT    NOT NULL,
  started_at INTEGER NOT NULL,
  ended_at   INTEGER NOT NULL,
  prompt     TEXT    NOT NULL,
  kind       TEXT    NOT NULL,
  message    TEXT,
  items      TEXT    NOT NULL
);
CREATE INDEX IF NOT EXISTS turn_endings_chat ON turn_endings (chat_id);
CREATE TABLE IF NOT EXISTS kiro_models (
  model_id    TEXT PRIMARY KEY,
  name        TEXT,
  levels      TEXT NOT NULL,
  recommended TEXT,
  effort_key  TEXT
);
CREATE TABLE IF NOT EXISTS push_subscriptions (
  endpoint   TEXT PRIMARY KEY,
  p256dh     TEXT NOT NULL,
  auth       TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS app_kv (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS turn_usage (
  id         INTEGER PRIMARY KEY AUTOINCREMENT,
  chat_id    TEXT NOT NULL,
  project_id TEXT,
  model_id   TEXT,
  credits    REAL NOT NULL DEFAULT 0,
  elapsed_ms INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS turn_usage_created ON turn_usage (created_at);
CREATE VIRTUAL TABLE IF NOT EXISTS transcript_fts USING fts5(chat_id UNINDEXED, role UNINDEXED, content);
CREATE TABLE IF NOT EXISTS transcript_fts_meta (
  chat_id    TEXT PRIMARY KEY,
  indexed_at INTEGER NOT NULL,
  item_count INTEGER NOT NULL
);
"#;

const CHAT_COLUMNS: &str = "chat_id, session_id, title, cwd, pinned, project_id, source, permission_mode, parent_chat_id, branched_from_message_id, ephemeral";
const PROJECT_COLUMNS: &str = "project_id, name, cwd, created_at, last_used_at";
const MAX_QUERY_TOKENS: usize = 12;

#[derive(Debug, Error)]
pub enum DbError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

pub type DbResult<T> = Result<T, DbError>;

pub fn now_iso_utc() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    #[default]
    Auto,
    AskShell,
    AskAll,
}

impl PermissionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::AskShell => "ask_shell",
            Self::AskAll => "ask_all",
        }
    }

    pub fn from_db(v: Option<&str>) -> Self {
        match v {
            Some("ask_shell") => Self::AskShell,
            Some("ask_all") => Self::AskAll,
            _ => Self::Auto,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatSource {
    External,
}

impl ChatSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::External => "external",
        }
    }

    pub fn from_db(v: Option<&str>) -> Option<Self> {
        match v {
            Some("external") => Some(Self::External),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatRow {
    pub chat_id: String,
    pub session_id: Option<String>,
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub pinned: bool,
    pub project_id: Option<String>,
    pub source: Option<ChatSource>,
    pub permission_mode: PermissionMode,
    pub parent_chat_id: Option<String>,
    pub branched_from_message_id: Option<String>,
    pub ephemeral: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRow {
    pub project_id: String,
    pub name: String,
    pub cwd: String,
    pub created_at: String,
    pub last_used_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginRecord {
    pub id: String,
    pub hash: String,
    pub created_at: String,
    pub last_seen_at: String,
    pub user_agent: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageAttachment {
    pub path: String,
    pub name: String,
    pub size: i64,
    pub kind: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TurnEndingKind {
    Failed,
    Interrupted,
}

impl TurnEndingKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Failed => "failed",
            Self::Interrupted => "interrupted",
        }
    }

    pub fn from_db(v: &str) -> Self {
        if v == "interrupted" {
            Self::Interrupted
        } else {
            Self::Failed
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnEndingInput {
    pub started_at: i64,
    pub ended_at: i64,
    pub prompt: String,
    pub kind: TurnEndingKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub items: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredTurnEnding {
    pub id: i64,
    pub started_at: i64,
    pub ended_at: i64,
    pub prompt: String,
    pub kind: TurnEndingKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub items: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LastTurnEnding {
    pub kind: TurnEndingKind,
    pub ended_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KiroModelRow {
    pub model_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub levels: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recommended: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushSubscriptionRow {
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TurnUsageInput {
    pub chat_id: String,
    pub project_id: Option<String>,
    pub model_id: Option<String>,
    pub credits: f64,
    pub elapsed_ms: i64,
    pub created_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TurnUsageRow {
    pub id: i64,
    pub chat_id: String,
    pub project_id: Option<String>,
    pub model_id: Option<String>,
    pub credits: f64,
    pub elapsed_ms: i64,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptFtsMessage {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptFtsMetaRow {
    pub chat_id: String,
    pub indexed_at: i64,
    pub item_count: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptFtsHit {
    pub chat_id: String,
    pub role: String,
    pub snippet: String,
}

/// Thread-safe handle to `<dataDir>/kiro-desk.db`.
pub struct Database {
    conn: Mutex<Connection>,
    path: Option<PathBuf>,
}

impl Database {
    /// Opens `<data_dir>/kiro-desk.db`, creating `data_dir` (`0700` on Unix), applying
    /// WAL/busy_timeout/foreign_keys pragmas, running the schema & idempotent migrations,
    /// and enforcing `0600` permissions on the database files on Unix.
    pub fn open(data_dir: &Path) -> DbResult<Self> {
        std::fs::create_dir_all(data_dir)?;
        let _ = restrict_mode(data_dir, 0o700);

        let file = data_dir.join("kiro-desk.db");
        let conn = Connection::open(&file)?;
        init_connection(&conn)?;

        let _ = restrict_mode(data_dir, 0o700);
        for candidate in [
            file.clone(),
            PathBuf::from(format!("{}-wal", file.display())),
            PathBuf::from(format!("{}-shm", file.display())),
        ] {
            let _ = restrict_mode(&candidate, 0o600);
        }

        Ok(Self {
            conn: Mutex::new(conn),
            path: Some(file),
        })
    }

    /// Opens an in-memory SQLite database initialized with the full schema (for unit tests).
    pub fn open_in_memory() -> DbResult<Self> {
        let conn = Connection::open_in_memory()?;
        init_connection(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            path: None,
        })
    }

    /// Path to the underlying database file, if file-backed.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Executes a closure with exclusive access to the underlying `rusqlite::Connection`.
    pub fn with_conn<T>(&self, f: impl FnOnce(&mut Connection) -> DbResult<T>) -> DbResult<T> {
        let mut guard = self.conn.lock().expect("database mutex poisoned");
        f(&mut guard)
    }

    // -------------------------------------------------------------------------
    // chats
    // -------------------------------------------------------------------------

    pub fn list_chats(&self) -> DbResult<Vec<ChatRow>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(&format!("SELECT {CHAT_COLUMNS} FROM chats"))?;
            let rows = stmt.query_map([], map_chat_row)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
        })
    }

    pub fn get_chat(&self, chat_id: &str) -> DbResult<Option<ChatRow>> {
        self.with_conn(|conn| {
            conn.query_row(
                &format!("SELECT {CHAT_COLUMNS} FROM chats WHERE chat_id = ?1"),
                [chat_id],
                map_chat_row,
            )
            .optional()
            .map_err(Into::into)
        })
    }

    pub fn create_chat(&self, chat_id: &str) -> DbResult<()> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO chats (chat_id) VALUES (?1) ON CONFLICT(chat_id) DO NOTHING",
                [chat_id],
            )?;
            Ok(())
        })
    }

    /// Binds the session kiro named once it started one. A session belongs to
    /// exactly one chat, so any earlier claim on it is released first.
    pub fn bind_session(&self, chat_id: &str, session_id: &str) -> DbResult<()> {
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE chats SET session_id = NULL WHERE session_id = ?1 AND chat_id <> ?2",
                params![session_id, chat_id],
            )?;
            tx.execute(
                "INSERT INTO chats (chat_id, session_id) VALUES (?1, ?2)
                 ON CONFLICT(chat_id) DO UPDATE SET session_id = excluded.session_id",
                params![chat_id, session_id],
            )?;
            tx.commit()?;
            Ok(())
        })
    }

    pub fn chat_id_for_session(&self, session_id: &str) -> DbResult<Option<String>> {
        self.with_conn(|conn| {
            conn.query_row(
                "SELECT chat_id FROM chats WHERE session_id = ?1",
                [session_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(Into::into)
        })
    }

    pub fn session_id_for_chat(&self, chat_id: &str) -> DbResult<Option<String>> {
        self.with_conn(|conn| {
            let res: Option<Option<String>> = conn
                .query_row(
                    "SELECT session_id FROM chats WHERE chat_id = ?1",
                    [chat_id],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(res.flatten())
        })
    }

    pub fn get_chat_title(&self, chat_id: &str) -> DbResult<Option<String>> {
        self.with_conn(|conn| {
            let res: Option<Option<String>> = conn
                .query_row(
                    "SELECT title FROM chats WHERE chat_id = ?1",
                    [chat_id],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(res.flatten())
        })
    }

    pub fn set_chat_title(&self, chat_id: &str, title: &str) -> DbResult<()> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO chats (chat_id, title) VALUES (?1, ?2)
                 ON CONFLICT(chat_id) DO UPDATE SET title = excluded.title",
                params![chat_id, title],
            )?;
            Ok(())
        })
    }

    pub fn get_chat_cwd(&self, chat_id: &str) -> DbResult<Option<String>> {
        self.with_conn(|conn| {
            let res: Option<Option<String>> = conn
                .query_row("SELECT cwd FROM chats WHERE chat_id = ?1", [chat_id], |r| {
                    r.get(0)
                })
                .optional()?;
            Ok(res.flatten())
        })
    }

    pub fn set_chat_cwd(&self, chat_id: &str, cwd: &str) -> DbResult<()> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO chats (chat_id, cwd) VALUES (?1, ?2)
                 ON CONFLICT(chat_id) DO UPDATE SET cwd = excluded.cwd",
                params![chat_id, cwd],
            )?;
            Ok(())
        })
    }

    pub fn set_chat_permission_mode(&self, chat_id: &str, mode: PermissionMode) -> DbResult<()> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO chats (chat_id, permission_mode) VALUES (?1, ?2)
                 ON CONFLICT(chat_id) DO UPDATE SET permission_mode = excluded.permission_mode",
                params![chat_id, mode.as_str()],
            )?;
            Ok(())
        })
    }

    pub fn set_chat_source(&self, chat_id: &str, source: Option<ChatSource>) -> DbResult<bool> {
        self.with_conn(|conn| {
            let changed = conn.execute(
                "UPDATE chats SET source = ?1 WHERE chat_id = ?2",
                params![source.map(ChatSource::as_str), chat_id],
            )?;
            Ok(changed > 0)
        })
    }

    pub fn set_chat_branch_origin(
        &self,
        chat_id: &str,
        parent_chat_id: Option<&str>,
        branched_from_message_id: Option<&str>,
    ) -> DbResult<bool> {
        self.with_conn(|conn| {
            let changed = conn.execute(
                "UPDATE chats SET parent_chat_id = ?1, branched_from_message_id = ?2 WHERE chat_id = ?3",
                params![parent_chat_id, branched_from_message_id, chat_id],
            )?;
            Ok(changed > 0)
        })
    }

    pub fn set_chat_ephemeral(&self, chat_id: &str, ephemeral: bool) -> DbResult<bool> {
        self.with_conn(|conn| {
            let changed = conn.execute(
                "UPDATE chats SET ephemeral = ?1 WHERE chat_id = ?2",
                params![i32::from(ephemeral), chat_id],
            )?;
            Ok(changed > 0)
        })
    }

    pub fn set_chat_pinned(&self, chat_id: &str, pinned: bool) -> DbResult<bool> {
        self.with_conn(|conn| {
            let changed = conn.execute(
                "UPDATE chats SET pinned = ?1 WHERE chat_id = ?2",
                params![i32::from(pinned), chat_id],
            )?;
            Ok(changed > 0)
        })
    }

    pub fn set_chat_project(&self, chat_id: &str, project_id: Option<&str>) -> DbResult<bool> {
        self.with_conn(|conn| {
            let changed = conn.execute(
                "UPDATE chats SET project_id = ?1 WHERE chat_id = ?2",
                params![project_id, chat_id],
            )?;
            Ok(changed > 0)
        })
    }

    pub fn unlink_project_chats(&self, project_id: &str) -> DbResult<()> {
        self.with_conn(|conn| {
            conn.execute(
                "UPDATE chats SET project_id = NULL WHERE project_id = ?1",
                [project_id],
            )?;
            Ok(())
        })
    }

    pub fn remove_chat(&self, chat_id: &str) -> DbResult<()> {
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            tx.execute("DELETE FROM chats WHERE chat_id = ?1", [chat_id])?;
            tx.execute(
                "DELETE FROM message_attachments WHERE chat_id = ?1",
                [chat_id],
            )?;
            tx.execute("DELETE FROM turn_endings WHERE chat_id = ?1", [chat_id])?;
            tx.commit()?;
            Ok(())
        })
    }

    // -------------------------------------------------------------------------
    // message_attachments
    // -------------------------------------------------------------------------

    pub fn set_message_attachments(
        &self,
        chat_id: &str,
        ordinal: i64,
        files: &[MessageAttachment],
    ) -> DbResult<()> {
        if files.is_empty() {
            return Ok(());
        }
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            {
                let mut stmt = tx.prepare(
                    "INSERT INTO message_attachments (chat_id, ordinal, path, name, size, kind)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(chat_id, ordinal, path) DO NOTHING",
                )?;
                for f in files {
                    stmt.execute(params![chat_id, ordinal, f.path, f.name, f.size, f.kind])?;
                }
            }
            tx.commit()?;
            Ok(())
        })
    }

    pub fn attachments_by_chat(
        &self,
        chat_id: &str,
    ) -> DbResult<BTreeMap<i64, Vec<MessageAttachment>>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT ordinal, path, name, size, kind FROM message_attachments
                 WHERE chat_id = ?1 ORDER BY ordinal, path",
            )?;
            let rows = stmt.query_map([chat_id], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    MessageAttachment {
                        path: r.get(1)?,
                        name: r.get(2)?,
                        size: r.get(3)?,
                        kind: r.get(4)?,
                    },
                ))
            })?;
            let mut out: BTreeMap<i64, Vec<MessageAttachment>> = BTreeMap::new();
            for row in rows {
                let (ordinal, att) = row?;
                out.entry(ordinal).or_default().push(att);
            }
            Ok(out)
        })
    }

    // -------------------------------------------------------------------------
    // turn_endings
    // -------------------------------------------------------------------------

    pub fn add_turn_ending(&self, chat_id: &str, e: &TurnEndingInput) -> DbResult<i64> {
        let items_json = serde_json::to_string(&e.items)?;
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO turn_endings (chat_id, started_at, ended_at, prompt, kind, message, items)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    chat_id,
                    e.started_at,
                    e.ended_at,
                    e.prompt,
                    e.kind.as_str(),
                    e.message,
                    items_json,
                ],
            )?;
            Ok(conn.last_insert_rowid())
        })
    }

    pub fn turn_endings_by_chat(&self, chat_id: &str) -> DbResult<Vec<StoredTurnEnding>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, started_at, ended_at, prompt, kind, message, items
                 FROM turn_endings WHERE chat_id = ?1 ORDER BY id",
            )?;
            let rows = stmt.query_map([chat_id], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, String>(6)?,
                ))
            })?;
            let mut out = Vec::new();
            for row in rows {
                let (id, started_at, ended_at, prompt, kind, message, items_raw) = row?;
                if let Ok(items) = serde_json::from_str::<Vec<serde_json::Value>>(&items_raw) {
                    out.push(StoredTurnEnding {
                        id,
                        started_at,
                        ended_at,
                        prompt,
                        kind: TurnEndingKind::from_db(&kind),
                        message,
                        items,
                    });
                }
            }
            Ok(out)
        })
    }

    pub fn last_turn_ending(&self, chat_id: &str) -> DbResult<Option<LastTurnEnding>> {
        self.with_conn(|conn| {
            conn.query_row(
                "SELECT kind, ended_at FROM turn_endings WHERE chat_id = ?1 ORDER BY id DESC LIMIT 1",
                [chat_id],
                |r| {
                    let kind: String = r.get(0)?;
                    let ended_at: i64 = r.get(1)?;
                    Ok(LastTurnEnding {
                        kind: TurnEndingKind::from_db(&kind),
                        ended_at,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
        })
    }

    /// Copies attachments for prompts `< keep_prompts` and turn endings with `started_at < before_ts`.
    pub fn copy_chat_history<F>(
        &self,
        from: &str,
        to: &str,
        keep_prompts: i64,
        before_ts: Option<i64>,
        move_path: F,
    ) -> DbResult<()>
    where
        F: Fn(&str) -> String,
    {
        for (ordinal, files) in self.attachments_by_chat(from)? {
            if ordinal < keep_prompts {
                let moved: Vec<MessageAttachment> = files
                    .into_iter()
                    .map(|mut f| {
                        f.path = move_path(&f.path);
                        f
                    })
                    .collect();
                self.set_message_attachments(to, ordinal, &moved)?;
            }
        }
        for ending in self.turn_endings_by_chat(from)? {
            if before_ts.is_none_or(|b| ending.started_at < b) {
                self.add_turn_ending(
                    to,
                    &TurnEndingInput {
                        started_at: ending.started_at,
                        ended_at: ending.ended_at,
                        prompt: ending.prompt,
                        kind: ending.kind,
                        message: ending.message,
                        items: ending.items,
                    },
                )?;
            }
        }
        Ok(())
    }

    /// Drops attachments at or after `from_prompts` and turn endings at or after `from_ts`.
    pub fn drop_chat_history(
        &self,
        chat_id: &str,
        from_prompts: i64,
        from_ts: i64,
    ) -> DbResult<()> {
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "DELETE FROM message_attachments WHERE chat_id = ?1 AND ordinal >= ?2",
                params![chat_id, from_prompts],
            )?;
            tx.execute(
                "DELETE FROM turn_endings WHERE chat_id = ?1 AND started_at >= ?2",
                params![chat_id, from_ts],
            )?;
            tx.commit()?;
            Ok(())
        })
    }

    // -------------------------------------------------------------------------
    // projects
    // -------------------------------------------------------------------------

    pub fn list_projects(&self) -> DbResult<Vec<ProjectRow>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT {PROJECT_COLUMNS} FROM projects ORDER BY last_used_at DESC, created_at DESC"
            ))?;
            let rows = stmt.query_map([], map_project_row)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
        })
    }

    pub fn get_project(&self, project_id: &str) -> DbResult<Option<ProjectRow>> {
        self.with_conn(|conn| {
            conn.query_row(
                &format!("SELECT {PROJECT_COLUMNS} FROM projects WHERE project_id = ?1"),
                [project_id],
                map_project_row,
            )
            .optional()
            .map_err(Into::into)
        })
    }

    pub fn get_project_by_cwd(&self, cwd: &str) -> DbResult<Option<ProjectRow>> {
        self.with_conn(|conn| {
            conn.query_row(
                &format!("SELECT {PROJECT_COLUMNS} FROM projects WHERE cwd = ?1"),
                [cwd],
                map_project_row,
            )
            .optional()
            .map_err(Into::into)
        })
    }

    pub fn create_project(
        &self,
        cwd: &str,
        name: &str,
        last_used_at: Option<&str>,
    ) -> DbResult<ProjectRow> {
        if let Some(existing) = self.get_project_by_cwd(cwd)? {
            return Ok(existing);
        }
        let now = last_used_at.map(str::to_string).unwrap_or_else(now_iso_utc);
        let project_id = Uuid::new_v4().to_string();
        self.with_conn(|conn| {
            conn.execute(
                &format!(
                    "INSERT INTO projects ({PROJECT_COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(cwd) DO NOTHING"
                ),
                params![project_id, name, cwd, now, now],
            )?;
            conn.query_row(
                &format!("SELECT {PROJECT_COLUMNS} FROM projects WHERE cwd = ?1"),
                [cwd],
                map_project_row,
            )
            .map_err(Into::into)
        })
    }

    pub fn rename_project(&self, project_id: &str, name: &str) -> DbResult<bool> {
        let clean = sanitize_title(name);
        if clean.is_empty() {
            return Ok(false);
        }
        self.with_conn(|conn| {
            let changed = conn.execute(
                "UPDATE projects SET name = ?1 WHERE project_id = ?2",
                params![clean, project_id],
            )?;
            Ok(changed > 0)
        })
    }

    pub fn remove_project(&self, project_id: &str) -> DbResult<bool> {
        self.with_conn(|conn| {
            let changed =
                conn.execute("DELETE FROM projects WHERE project_id = ?1", [project_id])?;
            Ok(changed > 0)
        })
    }

    pub fn touch_project(&self, project_id: &str, now_iso: Option<&str>) -> DbResult<()> {
        let ts = now_iso.map(str::to_string).unwrap_or_else(now_iso_utc);
        self.with_conn(|conn| {
            conn.execute(
                "UPDATE projects SET last_used_at = ?1 WHERE project_id = ?2",
                params![ts, project_id],
            )?;
            Ok(())
        })
    }

    // -------------------------------------------------------------------------
    // logins
    // -------------------------------------------------------------------------

    pub fn insert_login(&self, record: &LoginRecord) -> DbResult<()> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO logins (id, hash, created_at, last_seen_at, user_agent)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    record.id,
                    record.hash,
                    record.created_at,
                    record.last_seen_at,
                    record.user_agent,
                ],
            )?;
            Ok(())
        })
    }

    pub fn get_login_by_hash(&self, hash: &str) -> DbResult<Option<LoginRecord>> {
        self.with_conn(|conn| {
            conn.query_row(
                "SELECT id, hash, created_at, last_seen_at, user_agent FROM logins WHERE hash = ?1",
                [hash],
                map_login_row,
            )
            .optional()
            .map_err(Into::into)
        })
    }

    pub fn update_login_last_seen(&self, id: &str, last_seen_at: &str) -> DbResult<()> {
        self.with_conn(|conn| {
            conn.execute(
                "UPDATE logins SET last_seen_at = ?1 WHERE id = ?2",
                params![last_seen_at, id],
            )?;
            Ok(())
        })
    }

    pub fn list_logins(&self) -> DbResult<Vec<LoginRecord>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, hash, created_at, last_seen_at, user_agent FROM logins ORDER BY last_seen_at DESC",
            )?;
            let rows = stmt.query_map([], map_login_row)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
        })
    }

    pub fn delete_login_by_hash(&self, hash: &str) -> DbResult<bool> {
        self.with_conn(|conn| {
            let changed = conn.execute("DELETE FROM logins WHERE hash = ?1", [hash])?;
            Ok(changed > 0)
        })
    }

    pub fn delete_login_by_id(&self, id: &str) -> DbResult<bool> {
        self.with_conn(|conn| {
            let changed = conn.execute("DELETE FROM logins WHERE id = ?1", [id])?;
            Ok(changed > 0)
        })
    }

    pub fn delete_all_logins(&self) -> DbResult<()> {
        self.with_conn(|conn| {
            conn.execute("DELETE FROM logins", [])?;
            Ok(())
        })
    }

    pub fn prune_logins_before(&self, cutoff_iso: &str) -> DbResult<usize> {
        self.with_conn(|conn| {
            let changed =
                conn.execute("DELETE FROM logins WHERE last_seen_at < ?1", [cutoff_iso])?;
            Ok(changed)
        })
    }

    // -------------------------------------------------------------------------
    // kiro_models
    // -------------------------------------------------------------------------

    pub fn replace_kiro_models(&self, models: &[KiroModelRow]) -> DbResult<()> {
        let serialized: Vec<(&KiroModelRow, String)> = models
            .iter()
            .map(|m| Ok((m, serde_json::to_string(&m.levels)?)))
            .collect::<DbResult<_>>()?;

        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            tx.execute("DELETE FROM kiro_models", [])?;
            {
                let mut stmt = tx.prepare(
                    "INSERT INTO kiro_models (model_id, name, levels, recommended, effort_key)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                )?;
                for (m, levels_json) in serialized {
                    stmt.execute(params![
                        m.model_id,
                        m.name,
                        levels_json,
                        m.recommended,
                        m.effort_key,
                    ])?;
                }
            }
            tx.commit()?;
            Ok(())
        })
    }

    pub fn list_kiro_models(&self) -> DbResult<BTreeMap<String, KiroModelRow>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT model_id, name, levels, recommended, effort_key FROM kiro_models",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })?;
            let mut out = BTreeMap::new();
            for row in rows {
                let (model_id, name, levels_raw, recommended, effort_key) = row?;
                if let Ok(levels) = serde_json::from_str::<Vec<String>>(&levels_raw) {
                    out.insert(
                        model_id.clone(),
                        KiroModelRow {
                            model_id,
                            name: name.filter(|s| !s.is_empty()),
                            levels,
                            recommended: recommended.filter(|s| !s.is_empty()),
                            effort_key: effort_key.filter(|s| !s.is_empty()),
                        },
                    );
                }
            }
            Ok(out)
        })
    }

    // -------------------------------------------------------------------------
    // push_subscriptions
    // -------------------------------------------------------------------------

    pub fn upsert_push_subscription(
        &self,
        endpoint: &str,
        p256dh: &str,
        auth: &str,
        created_at: Option<&str>,
    ) -> DbResult<()> {
        let ts = created_at.map(str::to_string).unwrap_or_else(now_iso_utc);
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO push_subscriptions (endpoint, p256dh, auth, created_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(endpoint) DO UPDATE SET p256dh = excluded.p256dh, auth = excluded.auth",
                params![endpoint, p256dh, auth, ts],
            )?;
            Ok(())
        })
    }

    pub fn delete_push_subscription(&self, endpoint: &str) -> DbResult<bool> {
        self.with_conn(|conn| {
            let changed = conn.execute(
                "DELETE FROM push_subscriptions WHERE endpoint = ?1",
                [endpoint],
            )?;
            Ok(changed > 0)
        })
    }

    pub fn list_push_subscriptions(&self) -> DbResult<Vec<PushSubscriptionRow>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT endpoint, p256dh, auth, created_at FROM push_subscriptions ORDER BY created_at DESC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(PushSubscriptionRow {
                    endpoint: r.get(0)?,
                    p256dh: r.get(1)?,
                    auth: r.get(2)?,
                    created_at: r.get(3)?,
                })
            })?;
            rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
        })
    }

    pub fn has_push_subscriptions(&self) -> DbResult<bool> {
        self.with_conn(|conn| {
            let found: Option<i32> = conn
                .query_row("SELECT 1 FROM push_subscriptions LIMIT 1", [], |r| r.get(0))
                .optional()?;
            Ok(found.is_some())
        })
    }

    pub fn is_push_subscribed(&self, endpoint: Option<&str>) -> DbResult<bool> {
        let Some(ep) = endpoint else {
            return self.has_push_subscriptions();
        };
        self.with_conn(|conn| {
            let found: Option<i32> = conn
                .query_row(
                    "SELECT 1 FROM push_subscriptions WHERE endpoint = ?1 LIMIT 1",
                    [ep],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(found.is_some())
        })
    }

    // -------------------------------------------------------------------------
    // app_kv
    // -------------------------------------------------------------------------

    pub fn get_kv(&self, key: &str) -> DbResult<Option<String>> {
        self.with_conn(|conn| {
            conn.query_row("SELECT value FROM app_kv WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()
            .map_err(Into::into)
        })
    }

    pub fn set_kv(&self, key: &str, value: &str) -> DbResult<()> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT OR REPLACE INTO app_kv (key, value) VALUES (?1, ?2)",
                params![key, value],
            )?;
            Ok(())
        })
    }

    pub fn delete_kv(&self, key: &str) -> DbResult<bool> {
        self.with_conn(|conn| {
            let changed = conn.execute("DELETE FROM app_kv WHERE key = ?1", [key])?;
            Ok(changed > 0)
        })
    }

    // -------------------------------------------------------------------------
    // turn_usage
    // -------------------------------------------------------------------------

    pub fn record_turn_usage(&self, entry: &TurnUsageInput) -> DbResult<i64> {
        let credits = if entry.credits.is_finite() && entry.credits > 0.0 {
            entry.credits
        } else {
            0.0
        };
        let elapsed_ms = entry.elapsed_ms.max(0);
        let created_at = entry.created_at.clone().unwrap_or_else(now_iso_utc);
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO turn_usage (chat_id, project_id, model_id, credits, elapsed_ms, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    entry.chat_id,
                    entry.project_id,
                    entry.model_id,
                    credits,
                    elapsed_ms,
                    created_at,
                ],
            )?;
            Ok(conn.last_insert_rowid())
        })
    }

    pub fn list_turn_usage_since(&self, cutoff_iso: &str) -> DbResult<Vec<TurnUsageRow>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, chat_id, project_id, model_id, credits, elapsed_ms, created_at
                 FROM turn_usage WHERE created_at >= ?1 ORDER BY id",
            )?;
            let rows = stmt.query_map([cutoff_iso], |r| {
                Ok(TurnUsageRow {
                    id: r.get(0)?,
                    chat_id: r.get(1)?,
                    project_id: r.get(2)?,
                    model_id: r.get(3)?,
                    credits: r.get(4)?,
                    elapsed_ms: r.get(5)?,
                    created_at: r.get(6)?,
                })
            })?;
            rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
        })
    }

    // -------------------------------------------------------------------------
    // transcript_fts & transcript_fts_meta
    // -------------------------------------------------------------------------

    pub fn index_chat_transcript(
        &self,
        chat_id: &str,
        messages: &[TranscriptFtsMessage],
        indexed_at_ms: i64,
    ) -> DbResult<()> {
        let filtered: Vec<(&str, &str)> = messages
            .iter()
            .filter(|m| m.role == "user" || m.role == "assistant")
            .filter_map(|m| {
                let text = m.content.trim();
                if text.is_empty() {
                    None
                } else {
                    Some((m.role.as_str(), text))
                }
            })
            .collect();

        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            tx.execute("DELETE FROM transcript_fts WHERE chat_id = ?1", [chat_id])?;
            {
                let mut insert = tx.prepare(
                    "INSERT INTO transcript_fts (chat_id, role, content) VALUES (?1, ?2, ?3)",
                )?;
                for &(role, text) in &filtered {
                    insert.execute(params![chat_id, role, text])?;
                }
            }
            tx.execute(
                "INSERT INTO transcript_fts_meta (chat_id, indexed_at, item_count)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(chat_id) DO UPDATE SET indexed_at = excluded.indexed_at, item_count = excluded.item_count",
                params![chat_id, indexed_at_ms, filtered.len() as i64],
            )?;
            tx.commit()?;
            Ok(())
        })
    }

    pub fn remove_chat_from_search(&self, chat_id: &str) -> DbResult<()> {
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            tx.execute("DELETE FROM transcript_fts WHERE chat_id = ?1", [chat_id])?;
            tx.execute(
                "DELETE FROM transcript_fts_meta WHERE chat_id = ?1",
                [chat_id],
            )?;
            tx.commit()?;
            Ok(())
        })
    }

    pub fn list_indexed_chat_ids(&self) -> DbResult<HashSet<String>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare("SELECT chat_id FROM transcript_fts_meta")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            rows.collect::<Result<HashSet<_>, _>>().map_err(Into::into)
        })
    }

    pub fn get_transcript_fts_meta(&self, chat_id: &str) -> DbResult<Option<TranscriptFtsMetaRow>> {
        self.with_conn(|conn| {
            conn.query_row(
                "SELECT chat_id, indexed_at, item_count FROM transcript_fts_meta WHERE chat_id = ?1",
                [chat_id],
                |r| {
                    Ok(TranscriptFtsMetaRow {
                        chat_id: r.get(0)?,
                        indexed_at: r.get(1)?,
                        item_count: r.get(2)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
        })
    }

    pub fn search_transcript_fts(
        &self,
        raw_query: &str,
        limit: usize,
    ) -> DbResult<Vec<TranscriptFtsHit>> {
        let fts_query = sanitize_fts_query(raw_query);
        if fts_query.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT chat_id, role, snippet(transcript_fts, 2, '[[', ']]', '…', 18) AS snippet
                 FROM transcript_fts
                 WHERE transcript_fts MATCH ?1
                 ORDER BY bm25(transcript_fts)
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![fts_query, limit as i64], |r| {
                Ok(TranscriptFtsHit {
                    chat_id: r.get(0)?,
                    role: r.get(1)?,
                    snippet: r.get(2)?,
                })
            })?;
            rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
        })
    }
}

/// Turns raw user input into safe quoted FTS5 prefix tokens, matching
/// `server/src/session/transcriptSearch.ts`.
pub fn sanitize_fts_query(raw: &str) -> String {
    let cleaned = raw.replace('"', " ");
    let tokens: Vec<String> = cleaned
        .split_whitespace()
        .filter(|tok| tok.chars().any(char::is_alphanumeric))
        .take(MAX_QUERY_TOKENS)
        .map(|tok| format!("\"{tok}\"*"))
        .collect();
    tokens.join(" ")
}

fn init_connection(conn: &Connection) -> DbResult<()> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA busy_timeout = 5000;
         PRAGMA foreign_keys = ON;",
    )?;
    conn.execute_batch(SCHEMA)?;
    migrate(conn)?;
    Ok(())
}

fn table_columns(conn: &Connection, table: &str) -> DbResult<HashSet<String>> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
    rows.collect::<Result<HashSet<_>, _>>().map_err(Into::into)
}

fn migrate(conn: &Connection) -> DbResult<()> {
    let model_cols = table_columns(conn, "kiro_models")?;
    if !model_cols.contains("effort_key") {
        conn.execute_batch("ALTER TABLE kiro_models ADD COLUMN effort_key TEXT;")?;
    }

    let chat_cols = table_columns(conn, "chats")?;
    if !chat_cols.contains("pinned") {
        conn.execute_batch("ALTER TABLE chats ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;")?;
    }
    if !chat_cols.contains("project_id") {
        conn.execute_batch("ALTER TABLE chats ADD COLUMN project_id TEXT;")?;
    }
    if !chat_cols.contains("source") {
        conn.execute_batch("ALTER TABLE chats ADD COLUMN source TEXT;")?;
    }
    if !chat_cols.contains("parent_chat_id") {
        conn.execute_batch("ALTER TABLE chats ADD COLUMN parent_chat_id TEXT;")?;
    }
    if !chat_cols.contains("branched_from_message_id") {
        conn.execute_batch("ALTER TABLE chats ADD COLUMN branched_from_message_id TEXT;")?;
    }
    if !chat_cols.contains("ephemeral") {
        conn.execute_batch("ALTER TABLE chats ADD COLUMN ephemeral INTEGER NOT NULL DEFAULT 0;")?;
    }
    if !chat_cols.contains("permission_mode") {
        conn.execute_batch(
            "ALTER TABLE chats ADD COLUMN permission_mode TEXT NOT NULL DEFAULT 'auto';",
        )?;
    }

    Ok(())
}

fn map_chat_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ChatRow> {
    let pinned: i64 = r.get(4)?;
    let source: Option<String> = r.get(6)?;
    let permission_mode: Option<String> = r.get(7)?;
    let ephemeral: i64 = r.get(10)?;
    Ok(ChatRow {
        chat_id: r.get(0)?,
        session_id: r.get(1)?,
        title: r.get(2)?,
        cwd: r.get(3)?,
        pinned: pinned == 1,
        project_id: r.get(5)?,
        source: ChatSource::from_db(source.as_deref()),
        permission_mode: PermissionMode::from_db(permission_mode.as_deref()),
        parent_chat_id: r.get(8)?,
        branched_from_message_id: r.get(9)?,
        ephemeral: ephemeral == 1,
    })
}

fn map_project_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ProjectRow> {
    Ok(ProjectRow {
        project_id: r.get(0)?,
        name: r.get(1)?,
        cwd: r.get(2)?,
        created_at: r.get(3)?,
        last_used_at: r.get(4)?,
    })
}

fn map_login_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<LoginRecord> {
    Ok(LoginRecord {
        id: r.get(0)?,
        hash: r.get(1)?,
        created_at: r.get(2)?,
        last_seen_at: r.get(3)?,
        user_agent: r.get(4)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::tempdir;

    #[test]
    fn migrates_legacy_v1_schema_idempotently_and_enforces_permissions() {
        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("kiro-desk-data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let db_file = data_dir.join("kiro-desk.db");

        // Build a legacy v1 database predating the newer chats and kiro_models columns.
        {
            let raw = Connection::open(&db_file).unwrap();
            raw.execute_batch(
                "CREATE TABLE chats (chat_id TEXT PRIMARY KEY, session_id TEXT UNIQUE, title TEXT, cwd TEXT);
                 INSERT INTO chats (chat_id, title) VALUES ('old', 'Legacy chat');
                 CREATE TABLE kiro_models (model_id TEXT PRIMARY KEY, name TEXT, levels TEXT NOT NULL, recommended TEXT);
                 INSERT INTO kiro_models (model_id, name, levels, recommended) VALUES ('m1', 'Model 1', '[\"low\"]', 'low');",
            )
            .unwrap();
        }

        // First open migrates; second open is idempotent.
        {
            let db = Database::open(&data_dir).unwrap();
            let row = db.get_chat("old").unwrap().unwrap();
            assert_eq!(row.title.as_deref(), Some("Legacy chat"));
            assert!(!row.pinned);
            assert_eq!(row.permission_mode, PermissionMode::Auto);
            assert_eq!(row.parent_chat_id, None);
            assert_eq!(row.branched_from_message_id, None);
            assert!(!row.ephemeral);
            assert_eq!(row.source, None);
            assert_eq!(row.project_id, None);

            assert!(
                db.set_chat_branch_origin("old", Some("p"), Some("m1"))
                    .unwrap()
            );
            assert!(db.set_chat_ephemeral("old", true).unwrap());
            assert!(!db.set_chat_ephemeral("nope", true).unwrap());
        }

        let db2 = Database::open(&data_dir).unwrap();
        let row2 = db2.get_chat("old").unwrap().unwrap();
        assert_eq!(row2.parent_chat_id.as_deref(), Some("p"));
        assert_eq!(row2.branched_from_message_id.as_deref(), Some("m1"));
        assert!(row2.ephemeral);

        let models = db2.list_kiro_models().unwrap();
        assert_eq!(models["m1"].effort_key, None);
        assert_eq!(models["m1"].levels, vec!["low"]);

        // Verify WAL mode, busy_timeout, and foreign_keys pragmas on disk-backed database
        db2.with_conn(|conn| {
            let journal_mode: String = conn.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
            assert_eq!(journal_mode.to_lowercase(), "wal");
            let busy_timeout: i64 = conn.query_row("PRAGMA busy_timeout", [], |r| r.get(0))?;
            assert_eq!(busy_timeout, 5000);
            let foreign_keys: i64 = conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0))?;
            assert_eq!(foreign_keys, 1);
            Ok(())
        })
        .unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = std::fs::metadata(&data_dir).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
            let file_mode = std::fs::metadata(&db_file).unwrap().permissions().mode() & 0o777;
            assert_eq!(file_mode, 0o600);
        }
    }

    #[test]
    fn schema_contains_all_11_tables_and_expected_columns_and_indexes() {
        let db = Database::open_in_memory().unwrap();
        db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT name FROM sqlite_master WHERE type IN ('table', 'index') AND name NOT LIKE 'sqlite_%'",
            )?;
            let names: HashSet<String> = stmt
                .query_map([], |r| r.get(0))?
                .collect::<Result<_, _>>()?;

            for expected in [
                "chats",
                "projects",
                "logins",
                "logins_hash",
                "message_attachments",
                "turn_endings",
                "turn_endings_chat",
                "kiro_models",
                "push_subscriptions",
                "app_kv",
                "turn_usage",
                "turn_usage_created",
                "transcript_fts",
                "transcript_fts_meta",
            ] {
                assert!(
                    names.contains(expected),
                    "missing schema object: {expected}"
                );
            }

            let chat_cols = table_columns(conn, "chats")?;
            for col in [
                "chat_id",
                "session_id",
                "title",
                "cwd",
                "pinned",
                "project_id",
                "source",
                "permission_mode",
                "parent_chat_id",
                "branched_from_message_id",
                "ephemeral",
            ] {
                assert!(chat_cols.contains(col), "missing chats.{col}");
            }

            // Verify defaults via PRAGMA table_info
            let mut info = conn.prepare("PRAGMA table_info(chats)")?;
            let defaults: BTreeMap<String, Option<String>> = info
                .query_map([], |r| Ok((r.get::<_, String>(1)?, r.get::<_, Option<String>>(4)?)))?
                .collect::<Result<_, _>>()?;
            assert_eq!(defaults["pinned"].as_deref(), Some("0"));
            assert_eq!(defaults["ephemeral"].as_deref(), Some("0"));
            assert_eq!(defaults["permission_mode"].as_deref(), Some("'auto'"));
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn crud_round_trip_for_all_tables() {
        let db = Database::open_in_memory().unwrap();

        // 1. projects
        let p1 = db
            .create_project("/work/alpha", "Alpha", Some("2026-01-01T00:00:00.000Z"))
            .unwrap();
        let p1_dup = db.create_project("/work/alpha", "Ignored", None).unwrap();
        assert_eq!(p1.project_id, p1_dup.project_id);
        assert!(
            db.rename_project(&p1.project_id, "  Alpha   Renamed ")
                .unwrap()
        );
        assert!(!db.rename_project(&p1.project_id, "   ").unwrap());
        assert_eq!(
            db.get_project(&p1.project_id).unwrap().unwrap().name,
            "Alpha Renamed"
        );
        db.touch_project(&p1.project_id, Some("2026-02-01T00:00:00.000Z"))
            .unwrap();
        assert_eq!(db.list_projects().unwrap().len(), 1);

        // 2. chats
        db.create_chat("c1").unwrap();
        db.bind_session("c1", "s1").unwrap();
        assert_eq!(db.chat_id_for_session("s1").unwrap().as_deref(), Some("c1"));
        // Rebinding s1 to c2 releases c1's claim
        db.bind_session("c2", "s1").unwrap();
        assert_eq!(db.session_id_for_chat("c1").unwrap(), None);
        assert_eq!(db.chat_id_for_session("s1").unwrap().as_deref(), Some("c2"));

        db.set_chat_title("c1", "Chat One").unwrap();
        db.set_chat_cwd("c1", "/work/alpha").unwrap();
        db.set_chat_permission_mode("c1", PermissionMode::AskShell)
            .unwrap();
        assert!(db.set_chat_pinned("c1", true).unwrap());
        assert!(
            db.set_chat_source("c1", Some(ChatSource::External))
                .unwrap()
        );
        assert!(db.set_chat_project("c1", Some(&p1.project_id)).unwrap());
        let c1 = db.get_chat("c1").unwrap().unwrap();
        assert_eq!(c1.title.as_deref(), Some("Chat One"));
        assert_eq!(c1.cwd.as_deref(), Some("/work/alpha"));
        assert_eq!(c1.permission_mode, PermissionMode::AskShell);
        assert!(c1.pinned);
        assert_eq!(c1.source, Some(ChatSource::External));
        assert_eq!(c1.project_id.as_deref(), Some(p1.project_id.as_str()));

        db.unlink_project_chats(&p1.project_id).unwrap();
        assert_eq!(db.get_chat("c1").unwrap().unwrap().project_id, None);
        assert!(db.remove_project(&p1.project_id).unwrap());

        // 3. message_attachments & 4. turn_endings + copy/drop history
        db.set_message_attachments(
            "c1",
            0,
            &[MessageAttachment {
                path: "/data/c1/a.png".into(),
                name: "a.png".into(),
                size: 42,
                kind: "image".into(),
            }],
        )
        .unwrap();
        db.set_message_attachments(
            "c1",
            1,
            &[MessageAttachment {
                path: "/data/c1/b.txt".into(),
                name: "b.txt".into(),
                size: 10,
                kind: "text".into(),
            }],
        )
        .unwrap();
        assert_eq!(db.attachments_by_chat("c1").unwrap().len(), 2);

        db.add_turn_ending(
            "c1",
            &TurnEndingInput {
                started_at: 100,
                ended_at: 200,
                prompt: "first".into(),
                kind: TurnEndingKind::Failed,
                message: Some("boom".into()),
                items: vec![json!({"type": "turn_error", "id": "e1", "message": "boom"})],
            },
        )
        .unwrap();
        db.add_turn_ending(
            "c1",
            &TurnEndingInput {
                started_at: 300,
                ended_at: 400,
                prompt: "second".into(),
                kind: TurnEndingKind::Interrupted,
                message: None,
                items: vec![],
            },
        )
        .unwrap();
        assert_eq!(
            db.last_turn_ending("c1").unwrap(),
            Some(LastTurnEnding {
                kind: TurnEndingKind::Interrupted,
                ended_at: 400,
            })
        );

        db.copy_chat_history("c1", "c2", 1, Some(250), |p| p.replace("c1", "c2"))
            .unwrap();
        let c2_att = db.attachments_by_chat("c2").unwrap();
        assert_eq!(c2_att.len(), 1);
        assert_eq!(c2_att[&0][0].path, "/data/c2/a.png");
        let c2_endings = db.turn_endings_by_chat("c2").unwrap();
        assert_eq!(c2_endings.len(), 1);
        assert_eq!(c2_endings[0].kind, TurnEndingKind::Failed);

        db.drop_chat_history("c1", 1, 250).unwrap();
        assert_eq!(db.attachments_by_chat("c1").unwrap().len(), 1);
        assert_eq!(db.turn_endings_by_chat("c1").unwrap().len(), 1);

        // 5. kiro_models
        db.replace_kiro_models(&[KiroModelRow {
            model_id: "claude-opus".into(),
            name: Some("Claude Opus".into()),
            levels: vec!["low".into(), "high".into()],
            recommended: Some("high".into()),
            effort_key: Some("output_config".into()),
        }])
        .unwrap();
        let models = db.list_kiro_models().unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(
            models["claude-opus"].effort_key.as_deref(),
            Some("output_config")
        );

        // 6. push_subscriptions
        assert!(!db.has_push_subscriptions().unwrap());
        db.upsert_push_subscription("https://push.example/1", "p256", "auth1", None)
            .unwrap();
        assert!(
            db.is_push_subscribed(Some("https://push.example/1"))
                .unwrap()
        );
        assert!(
            !db.is_push_subscribed(Some("https://push.example/2"))
                .unwrap()
        );
        db.upsert_push_subscription("https://push.example/1", "p256-new", "auth2", None)
            .unwrap();
        let subs = db.list_push_subscriptions().unwrap();
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0].p256dh, "p256-new");
        assert!(
            db.delete_push_subscription("https://push.example/1")
                .unwrap()
        );

        // 7. app_kv
        db.set_kv("vapid_public", "pub123").unwrap();
        assert_eq!(
            db.get_kv("vapid_public").unwrap().as_deref(),
            Some("pub123")
        );
        assert!(db.delete_kv("vapid_public").unwrap());
        assert_eq!(db.get_kv("vapid_public").unwrap(), None);

        // 8. turn_usage
        db.record_turn_usage(&TurnUsageInput {
            chat_id: "c1".into(),
            project_id: None,
            model_id: Some("claude-opus".into()),
            credits: 1.5,
            elapsed_ms: 2500,
            created_at: Some("2026-03-10T12:00:00.000Z".into()),
        })
        .unwrap();
        db.record_turn_usage(&TurnUsageInput {
            chat_id: "c1".into(),
            project_id: None,
            model_id: None,
            credits: f64::NAN,
            elapsed_ms: -5,
            created_at: Some("2026-03-11T12:00:00.000Z".into()),
        })
        .unwrap();
        let usage = db
            .list_turn_usage_since("2026-03-10T00:00:00.000Z")
            .unwrap();
        assert_eq!(usage.len(), 2);
        assert!((usage[0].credits - 1.5).abs() < f64::EPSILON);
        assert_eq!(usage[1].credits, 0.0);
        assert_eq!(usage[1].elapsed_ms, 0);

        // 9. transcript_fts & 10. transcript_fts_meta
        db.index_chat_transcript(
            "c1",
            &[
                TranscriptFtsMessage {
                    role: "user".into(),
                    content: "Implement SQLite FTS5 indexing".into(),
                },
                TranscriptFtsMessage {
                    role: "thinking".into(),
                    content: "ignored role".into(),
                },
                TranscriptFtsMessage {
                    role: "assistant".into(),
                    content: "Done with rusqlite bundled fts5 support.".into(),
                },
            ],
            123_456,
        )
        .unwrap();
        assert!(db.list_indexed_chat_ids().unwrap().contains("c1"));
        assert_eq!(
            db.get_transcript_fts_meta("c1")
                .unwrap()
                .unwrap()
                .item_count,
            2
        );
        let hits = db.search_transcript_fts("rusqlite fts5", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].chat_id, "c1");
        assert!(hits[0].snippet.contains("[[rusqlite]]"));

        db.remove_chat_from_search("c1").unwrap();
        assert!(!db.list_indexed_chat_ids().unwrap().contains("c1"));

        // Remove chat cascades attachments & turn_endings
        db.remove_chat("c1").unwrap();
        assert!(db.get_chat("c1").unwrap().is_none());
        assert!(db.attachments_by_chat("c1").unwrap().is_empty());
        assert!(db.turn_endings_by_chat("c1").unwrap().is_empty());
    }
}
