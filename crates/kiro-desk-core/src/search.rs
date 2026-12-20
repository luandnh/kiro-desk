use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::UNIX_EPOCH;

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::db::{Database, DbResult, TranscriptFtsMessage};
use crate::kiro_v3_files::{TranscriptItem, hydrate_transcript, v3_session_dir};

pub use crate::db::sanitize_fts_query;

const DEFAULT_LIMIT: usize = 30;
const MAX_LIMIT: usize = 100;
const MAX_LAZY_INDEX_PER_SEARCH: usize = 50;

/// Metadata about a candidate chat passed into [`search_transcripts`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchableChat {
    pub chat_id: String,
    pub title: String,
    pub project_id: Option<String>,
    pub updated_at: String,
    /// Optional transcript file mtime in epoch milliseconds. When set, an already-indexed chat
    /// is skipped if `transcript_fts_meta.indexed_at >= mtime_ms`, and re-indexed otherwise.
    pub transcript_mtime_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptSearchHit {
    pub chat_id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    pub role: String,
    pub snippet: String,
    pub updated_at: String,
}

#[derive(Debug, Default, Clone)]
pub struct SearchTranscriptsOptions {
    pub chats: Vec<SearchableChat>,
    pub project_id: Option<String>,
    pub limit: Option<usize>,
}

fn extract_fts_messages(items: &[TranscriptItem]) -> Vec<TranscriptFtsMessage> {
    let mut out = Vec::new();
    for item in items {
        let TranscriptItem::Message { message } = item else {
            continue;
        };
        if message.role != "user" && message.role != "assistant" {
            continue;
        }
        let text = message.text.trim();
        if text.is_empty() {
            continue;
        }
        out.push(TranscriptFtsMessage {
            role: message.role.clone(),
            content: text.to_string(),
        });
    }
    out
}

/// Replaces prior FTS5 rows for `chat_id` with its current user/assistant messages.
pub fn index_chat_transcript(
    db: &Database,
    chat_id: &str,
    items: &[TranscriptItem],
) -> DbResult<()> {
    index_chat_transcript_at(db, chat_id, items, Utc::now().timestamp_millis())
}

/// Same as [`index_chat_transcript`] with an explicit `indexed_at_ms` timestamp.
pub fn index_chat_transcript_at(
    db: &Database,
    chat_id: &str,
    items: &[TranscriptItem],
    indexed_at_ms: i64,
) -> DbResult<()> {
    let messages = extract_fts_messages(items);
    db.index_chat_transcript(chat_id, &messages, indexed_at_ms)
}

/// Incrementally indexes `chat_id` only when absent from `transcript_fts_meta` or when
/// `mtime_ms > meta.indexed_at`. Returns `true` if re-indexed, `false` if skipped unchanged.
pub fn index_chat_if_stale<F>(
    db: &Database,
    chat_id: &str,
    mtime_ms: i64,
    hydrate: F,
) -> DbResult<bool>
where
    F: FnOnce() -> Vec<TranscriptItem>,
{
    if let Some(meta) = db.get_transcript_fts_meta(chat_id)?
        && meta.indexed_at >= mtime_ms
    {
        return Ok(false);
    }
    let items = hydrate();
    let stamp = mtime_ms.max(Utc::now().timestamp_millis());
    index_chat_transcript_at(db, chat_id, &items, stamp)?;
    Ok(true)
}

/// Reads the modification time (in epoch milliseconds) of a V3 session's `messages.jsonl`.
pub fn session_messages_mtime_ms(sessions_dir: &Path, session_id: &str) -> Option<i64> {
    let dir = v3_session_dir(sessions_dir, session_id)?;
    let meta = std::fs::metadata(dir.join("messages.jsonl")).ok()?;
    let modified = meta.modified().ok()?;
    let dur = modified.duration_since(UNIX_EPOCH).ok()?;
    Some(dur.as_millis() as i64)
}

/// Incrementally indexes a V3 session's `messages.jsonl` if its file mtime is newer than
/// `transcript_fts_meta.indexed_at`. Returns `true` when indexed, `false` when unchanged or missing.
pub fn index_session_file_if_stale(
    db: &Database,
    chat_id: &str,
    sessions_dir: &Path,
    session_id: &str,
) -> DbResult<bool> {
    let Some(mtime_ms) = session_messages_mtime_ms(sessions_dir, session_id) else {
        return Ok(false);
    };
    index_chat_if_stale(db, chat_id, mtime_ms, || {
        hydrate_transcript(sessions_dir, session_id, None, &[])
    })
}

/// Removes a chat from `transcript_fts` and `transcript_fts_meta`.
pub fn remove_chat_from_search(db: &Database, chat_id: &str) -> DbResult<()> {
    db.remove_chat_from_search(chat_id)
}

/// Searches indexed chat transcripts with BM25 ranking, lazily indexing missing or stale chats.
/// Matches `searchTranscripts` in `server/src/session/transcriptSearch.ts`.
pub fn search_transcripts<F>(
    db: &Database,
    query: &str,
    opts: &SearchTranscriptsOptions,
    mut hydrate: F,
) -> DbResult<Vec<TranscriptSearchHit>>
where
    F: FnMut(&str) -> Option<Vec<TranscriptItem>>,
{
    let fts_query = sanitize_fts_query(query);
    if fts_query.is_empty() {
        return Ok(Vec::new());
    }

    let limit = opts.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let candidates: Vec<&SearchableChat> = match opts.project_id.as_deref() {
        Some(pid) => opts
            .chats
            .iter()
            .filter(|c| c.project_id.as_deref() == Some(pid))
            .collect(),
        None => opts.chats.iter().collect(),
    };
    if candidates.is_empty() {
        return Ok(Vec::new());
    }

    let chat_map: HashMap<&str, &SearchableChat> = candidates
        .iter()
        .map(|c| (c.chat_id.as_str(), *c))
        .collect();

    let indexed = db.list_indexed_chat_ids()?;
    let mut indexed_now = 0usize;
    for chat in &candidates {
        if indexed_now >= MAX_LAZY_INDEX_PER_SEARCH {
            break;
        }
        let needs_index = if !indexed.contains(&chat.chat_id) {
            true
        } else if let Some(mtime_ms) = chat.transcript_mtime_ms {
            db.get_transcript_fts_meta(&chat.chat_id)?
                .is_none_or(|meta| mtime_ms > meta.indexed_at)
        } else {
            false
        };
        if !needs_index {
            continue;
        }
        indexed_now += 1;
        if let Some(items) = hydrate(&chat.chat_id) {
            let stamp = chat
                .transcript_mtime_ms
                .map(|m| m.max(Utc::now().timestamp_millis()))
                .unwrap_or_else(|| Utc::now().timestamp_millis());
            let _ = index_chat_transcript_at(db, &chat.chat_id, &items, stamp);
        }
    }

    let fetch_limit = (limit * 6).min(300);
    let rows = db.search_transcript_fts(query, fetch_limit)?;

    let mut hits = Vec::new();
    let mut seen_chats = HashSet::new();
    for row in rows {
        if !seen_chats.insert(row.chat_id.clone()) {
            continue;
        }
        let Some(&chat) = chat_map.get(row.chat_id.as_str()) else {
            continue;
        };
        hits.push(TranscriptSearchHit {
            chat_id: chat.chat_id.clone(),
            title: chat.title.clone(),
            project_id: chat.project_id.clone(),
            role: if row.role == "user" {
                "user".to_string()
            } else {
                "assistant".to_string()
            },
            snippet: row.snippet,
            updated_at: chat.updated_at.clone(),
        });
        if hits.len() >= limit {
            break;
        }
    }

    Ok(hits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kiro_v3_files::TranscriptMessage;

    fn msg(id: &str, role: &str, text: &str) -> TranscriptItem {
        TranscriptItem::Message {
            message: TranscriptMessage {
                id: id.to_string(),
                role: role.to_string(),
                text: text.to_string(),
                timestamp: None,
                attachments: None,
                message_id: None,
                steer: None,
                model_id: None,
            },
        }
    }

    #[test]
    fn sanitizes_fts_queries_and_filters_special_characters() {
        assert_eq!(sanitize_fts_query("hello world"), "\"hello\"* \"world\"*");
        assert_eq!(
            sanitize_fts_query(r#"foo:bar "baz" (test)-1*"#),
            "\"foo:bar\"* \"baz\"* \"(test)-1*\"*"
        );
        assert_eq!(sanitize_fts_query("   ::: --- \"\"   "), "");
    }

    #[test]
    fn incremental_indexing_skips_unchanged_mtime_and_reindexes_on_newer_mtime() {
        let db = Database::open_in_memory().unwrap();
        let mut hydrate_calls = 0usize;

        // First call indexes
        let indexed1 = index_chat_if_stale(&db, "chat-1", 1_000, || {
            hydrate_calls += 1;
            vec![msg("m1", "user", "initial alpha content")]
        })
        .unwrap();
        assert!(indexed1);
        assert_eq!(hydrate_calls, 1);

        // Same or older mtime skips hydration completely
        let indexed2 = index_chat_if_stale(&db, "chat-1", 1_000, || {
            hydrate_calls += 1;
            vec![msg("m1", "user", "should not run")]
        })
        .unwrap();
        assert!(!indexed2);
        assert_eq!(hydrate_calls, 1);

        // Newer mtime triggers re-index
        let meta = db.get_transcript_fts_meta("chat-1").unwrap().unwrap();
        let indexed3 = index_chat_if_stale(&db, "chat-1", meta.indexed_at + 5_000, || {
            hydrate_calls += 1;
            vec![msg("m2", "assistant", "updated beta content")]
        })
        .unwrap();
        assert!(indexed3);
        assert_eq!(hydrate_calls, 2);

        let chats = vec![SearchableChat {
            chat_id: "chat-1".to_string(),
            title: "Chat 1".to_string(),
            project_id: None,
            updated_at: "2026-01-01T00:00:00.000Z".to_string(),
            transcript_mtime_ms: None,
        }];
        let beta = search_transcripts(
            &db,
            "beta",
            &SearchTranscriptsOptions {
                chats: chats.clone(),
                ..Default::default()
            },
            |_| None,
        )
        .unwrap();
        assert_eq!(beta.len(), 1);
        assert!(beta[0].snippet.contains("[[beta]]"));

        // Old term no longer matches after replacement
        let alpha = search_transcripts(
            &db,
            "alpha",
            &SearchTranscriptsOptions {
                chats,
                ..Default::default()
            },
            |_| None,
        )
        .unwrap();
        assert!(alpha.is_empty());
    }

    #[test]
    fn searches_with_snippets_bm25_ranking_project_filter_and_removal() {
        let db = Database::open_in_memory().unwrap();
        index_chat_transcript(
            &db,
            "chat-a",
            &[
                msg("m1", "user", "Configure nginx:8080 reverse proxy"),
                msg(
                    "m2",
                    "assistant",
                    "Updated nginx configuration for upstream.",
                ),
                msg("m3", "thinking", "secret internal thought tokenxyz"),
            ],
        )
        .unwrap();
        index_chat_transcript(
            &db,
            "chat-b",
            &[msg("m4", "user", "Deploy nginx ingress controller")],
        )
        .unwrap();

        let chats = vec![
            SearchableChat {
                chat_id: "chat-a".to_string(),
                title: "Nginx Proxy".to_string(),
                project_id: Some("proj-1".to_string()),
                updated_at: "2026-01-02T00:00:00.000Z".to_string(),
                transcript_mtime_ms: None,
            },
            SearchableChat {
                chat_id: "chat-b".to_string(),
                title: "K8s Ingress".to_string(),
                project_id: Some("proj-2".to_string()),
                updated_at: "2026-01-03T00:00:00.000Z".to_string(),
                transcript_mtime_ms: None,
            },
        ];

        let special = search_transcripts(
            &db,
            "nginx:8080",
            &SearchTranscriptsOptions {
                chats: chats.clone(),
                ..Default::default()
            },
            |_| None,
        )
        .unwrap();
        assert_eq!(special.len(), 1);
        assert_eq!(special[0].chat_id, "chat-a");
        assert!(special[0].snippet.contains("[[nginx:8080]]"));

        // Thinking role is never indexed
        let thinking = search_transcripts(
            &db,
            "tokenxyz",
            &SearchTranscriptsOptions {
                chats: chats.clone(),
                ..Default::default()
            },
            |_| None,
        )
        .unwrap();
        assert!(thinking.is_empty());

        // Project filter
        let proj = search_transcripts(
            &db,
            "nginx",
            &SearchTranscriptsOptions {
                chats: chats.clone(),
                project_id: Some("proj-2".to_string()),
                ..Default::default()
            },
            |_| None,
        )
        .unwrap();
        assert_eq!(proj.len(), 1);
        assert_eq!(proj[0].chat_id, "chat-b");

        // Remove from search
        remove_chat_from_search(&db, "chat-a").unwrap();
        let after = search_transcripts(
            &db,
            "nginx",
            &SearchTranscriptsOptions {
                chats,
                ..Default::default()
            },
            |_| None,
        )
        .unwrap();
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].chat_id, "chat-b");
    }

    #[test]
    fn lazily_indexes_v3_session_files_and_ranks_by_bm25() {
        use serde_json::json;
        use tempfile::tempdir;

        let tmp = tempdir().unwrap();
        let sessions = tmp.path();
        let ws = sessions.join("deadbeef01234567");
        let dir_low = ws.join("sess_low");
        let dir_high = ws.join("sess_high");
        std::fs::create_dir_all(&dir_low).unwrap();
        std::fs::create_dir_all(&dir_high).unwrap();

        std::fs::write(
            dir_low.join("session.json"),
            json!({ "id": "sess_low", "workspacePaths": ["/tmp"] }).to_string(),
        )
        .unwrap();
        std::fs::write(
            dir_low.join("messages.jsonl"),
            format!(
                "{}\n",
                json!({
                    "id": "m1",
                    "timestamp": "2026-11-07T06:00:00.000Z",
                    "payload": { "type": "user", "content": "One brief mention of quantum in a long unrelated paragraph about gardening and cooking recipes for dinner tonight" }
                })
            ),
        )
        .unwrap();

        std::fs::write(
            dir_high.join("session.json"),
            json!({ "id": "sess_high", "workspacePaths": ["/tmp"] }).to_string(),
        )
        .unwrap();
        std::fs::write(
            dir_high.join("messages.jsonl"),
            format!(
                "{}\n",
                json!({
                    "id": "m2",
                    "timestamp": "2026-11-07T06:00:00.000Z",
                    "payload": { "type": "user", "content": "Quantum calibration quantum gate quantum error correction" }
                })
            ),
        )
        .unwrap();

        let db = Database::open_in_memory().unwrap();
        assert!(index_session_file_if_stale(&db, "c-low", sessions, "sess_low").unwrap());
        // Second call with unchanged mtime skips
        assert!(!index_session_file_if_stale(&db, "c-low", sessions, "sess_low").unwrap());

        let chats = vec![
            SearchableChat {
                chat_id: "c-low".to_string(),
                title: "Low".to_string(),
                project_id: None,
                updated_at: "2026-11-07T06:00:00.000Z".to_string(),
                transcript_mtime_ms: None,
            },
            SearchableChat {
                chat_id: "c-high".to_string(),
                title: "High".to_string(),
                project_id: None,
                updated_at: "2026-11-07T06:00:00.000Z".to_string(),
                transcript_mtime_ms: None,
            },
        ];

        // c-high is lazily indexed during search
        let hits = search_transcripts(
            &db,
            "quantum",
            &SearchTranscriptsOptions {
                chats,
                ..Default::default()
            },
            |cid| {
                if cid == "c-high" {
                    Some(hydrate_transcript(sessions, "sess_high", None, &[]))
                } else {
                    None
                }
            },
        )
        .unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].chat_id, "c-high");
        assert_eq!(hits[1].chat_id, "c-low");
    }
}
