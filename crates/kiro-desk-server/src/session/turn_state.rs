//! Live turn observability state ([`TurnState`]) and in-flight turn recording
//! ([`TurnRecorder`]) for persisting failed or interrupted turns into SQLite.

use kiro_desk_core::db::{TurnEndingInput, TurnEndingKind};
use kiro_desk_core::kiro_v3_files::{
    TranscriptItem, TranscriptMessage, TurnDraft, commit_draft, empty_draft, fold_session_update,
    settle_tools,
};
use kiro_desk_core::titles::strip_attachments_line;
use serde_json::Value;

use crate::protocol::{
    KiroDeskEvent, KiroDeskEventPayload, ObservabilitySnapshot, PromptContentBlock, TurnStatus,
};

const MAX_RECORDED_STRING: usize = 20_000;

/// Pure deterministic fold of a chat's event stream into its [`ObservabilitySnapshot`].
/// Matches `server/src/session/TurnState.ts`.
#[derive(Debug, Clone, Default)]
pub struct TurnState {
    snapshot: ObservabilitySnapshot,
}

impl TurnState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self) -> ObservabilitySnapshot {
        self.snapshot.clone()
    }

    pub fn apply(&mut self, payload: &KiroDeskEventPayload) -> ObservabilitySnapshot {
        match payload {
            KiroDeskEventPayload::TurnStarted { .. } => {
                self.snapshot.turn_status = TurnStatus::Running;
            }
            KiroDeskEventPayload::TurnEnded { .. } | KiroDeskEventPayload::TurnError { .. } => {
                self.snapshot.turn_status = TurnStatus::Idle;
                self.snapshot.waiting_choice = None;
                self.snapshot.waiting_permission = None;
            }
            KiroDeskEventPayload::ProcessExited { .. } => {
                self.snapshot.turn_status = TurnStatus::Idle;
                self.snapshot.compacting = false;
                self.snapshot.waiting_choice = None;
                self.snapshot.waiting_permission = None;
            }
            KiroDeskEventPayload::ChoiceWaiting { tool_call_id } => {
                self.snapshot.waiting_choice = Some(tool_call_id.clone());
            }
            KiroDeskEventPayload::ChoiceSettled { tool_call_id, .. } => {
                if self.snapshot.waiting_choice.as_deref() == Some(tool_call_id.as_str()) {
                    self.snapshot.waiting_choice = None;
                }
            }
            KiroDeskEventPayload::PermissionWaiting { permission } => {
                self.snapshot.waiting_permission = Some(permission.clone());
            }
            KiroDeskEventPayload::PermissionSettled { request_id } => {
                if self
                    .snapshot
                    .waiting_permission
                    .as_ref()
                    .is_some_and(|p| p.request_id == *request_id)
                {
                    self.snapshot.waiting_permission = None;
                }
            }
            KiroDeskEventPayload::Metadata { params } => {
                if let Some(pct) = params.context_usage_percentage {
                    self.snapshot.context_usage_percentage = pct;
                }
                if let Some(bd) = &params.context_breakdown {
                    self.snapshot.context_breakdown = Some(bd.clone());
                }
                if let Some(credits) = params.session_credits {
                    self.snapshot.session_credits = Some(credits);
                }
            }
            KiroDeskEventPayload::Compaction { params } => {
                self.snapshot.compacting = params.status.status_type == "started";
            }
            _ => {}
        }
        self.snapshot.clone()
    }

    /// Marks an active turn as `cancelling` while waiting for kiro to terminate it.
    pub fn set_cancelling(&mut self) {
        if self.snapshot.turn_status == TurnStatus::Running {
            self.snapshot.turn_status = TurnStatus::Cancelling;
        }
    }

    /// Seeds context usage percentage from kiro's persisted session metadata on resume.
    pub fn seed(&mut self, context_usage_percentage: f64) {
        self.snapshot.context_usage_percentage = context_usage_percentage;
    }
}

/// Builds a steer user transcript item (matches `steerMessage` in `TurnRecorder.ts`).
pub fn steer_message(text: &str, seq: u64, ts: i64) -> TranscriptItem {
    TranscriptItem::Message {
        message: TranscriptMessage {
            id: format!("s-{seq}"),
            role: "user".to_string(),
            text: text.to_string(),
            timestamp: Some(ts),
            attachments: None,
            message_id: None,
            steer: Some(true),
            model_id: None,
        },
    }
}

/// Follows the turn in progress so that a turn which fails or is interrupted can be
/// stored in SQLite `turn_endings` (since kiro drops uncommitted in-flight output).
#[derive(Debug, Default)]
pub struct TurnRecorder {
    draft: Option<TurnDraft>,
    started_at: i64,
    prompt: String,
}

impl TurnRecorder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn observe(&mut self, event: &KiroDeskEvent, model_id: Option<&str>) {
        match &event.payload {
            KiroDeskEventPayload::TurnStarted { prompt, .. } => {
                self.draft = Some(empty_draft());
                self.started_at = event.ts;
                let joined: String = prompt
                    .iter()
                    .filter_map(|b| match b {
                        PromptContentBlock::Text { text } => Some(text.as_str()),
                        PromptContentBlock::Image { .. } => None,
                    })
                    .collect();
                self.prompt = strip_attachments_line(&joined);
            }
            KiroDeskEventPayload::SessionUpdate { update } => {
                if let Some(draft) = self.draft.take() {
                    self.draft = Some(fold_session_update(
                        draft,
                        update,
                        event.seq as usize,
                        event.ts,
                        model_id,
                    ));
                }
            }
            KiroDeskEventPayload::SteerInjected { text, .. } => {
                if let Some(draft) = self.draft.take() {
                    let mut items =
                        commit_draft(&draft, &format!("s-{}", event.seq), event.ts, model_id);
                    items.push(steer_message(text, event.seq, event.ts));
                    let mut next = empty_draft();
                    next.items = items;
                    self.draft = Some(next);
                }
            }
            _ => {}
        }
    }

    /// Finalizes the active draft into a [`TurnEndingInput`] suitable for SQLite storage.
    /// Returns `None` when no turn was being tracked.
    pub fn finish(
        &mut self,
        kind: TurnEndingKind,
        message: Option<String>,
        ended_at: i64,
        model_id: Option<&str>,
    ) -> Option<TurnEndingInput> {
        let draft = self.draft.take()?;
        let committed = commit_draft(&draft, &format!("end-{ended_at}"), ended_at, model_id);
        let settled = settle_tools(committed);
        let bounded: Vec<Value> = settled
            .into_iter()
            .map(bound_item)
            .filter_map(|it| serde_json::to_value(it).ok())
            .collect();
        Some(TurnEndingInput {
            started_at: self.started_at,
            ended_at,
            prompt: self.prompt.clone(),
            kind,
            message,
            items: bounded,
        })
    }

    /// Discards the active draft when a turn completes normally (kiro persisted it).
    pub fn discard(&mut self) {
        self.draft = None;
    }
}

fn is_image_block(val: &Value) -> bool {
    let Some(obj) = val.as_object() else {
        return false;
    };
    if obj.get("type").and_then(Value::as_str) == Some("image") {
        return true;
    }
    obj.get("content")
        .and_then(Value::as_object)
        .and_then(|c| c.get("type"))
        .and_then(Value::as_str)
        == Some("image")
}

fn cap_value(val: Value) -> Value {
    match val {
        Value::String(s) => {
            if s.chars().count() > MAX_RECORDED_STRING {
                let prefix: String = s.chars().take(MAX_RECORDED_STRING).collect();
                Value::String(format!("{prefix}\n[truncated]"))
            } else {
                Value::String(s)
            }
        }
        Value::Array(arr) => Value::Array(
            arr.into_iter()
                .filter(|v| !is_image_block(v))
                .map(cap_value)
                .collect(),
        ),
        Value::Object(map) => {
            Value::Object(map.into_iter().map(|(k, v)| (k, cap_value(v))).collect())
        }
        other => other,
    }
}

fn bound_item(item: TranscriptItem) -> TranscriptItem {
    match item {
        TranscriptItem::ToolCall { mut tool } => {
            tool.input = tool.input.map(cap_value);
            tool.output = tool.output.map(cap_value);
            tool.content = tool
                .content
                .into_iter()
                .filter(|v| !is_image_block(v))
                .map(cap_value)
                .collect();
            TranscriptItem::ToolCall { tool }
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{
        CompactionStatus, KiroCompactionStatusParams, KiroMetadataParams, PendingPermission,
    };
    use serde_json::json;

    #[test]
    fn turn_state_transitions_and_clears_waits() {
        let mut ts = TurnState::new();
        ts.seed(12.5);
        assert_eq!(ts.get().turn_status, TurnStatus::Idle);
        assert_eq!(ts.get().context_usage_percentage, 12.5);

        ts.apply(&KiroDeskEventPayload::TurnStarted {
            prompt: vec![],
            attachments: None,
        });
        assert_eq!(ts.get().turn_status, TurnStatus::Running);

        ts.apply(&KiroDeskEventPayload::ChoiceWaiting {
            tool_call_id: "tc-1".to_string(),
        });
        assert_eq!(ts.get().waiting_choice.as_deref(), Some("tc-1"));

        ts.apply(&KiroDeskEventPayload::PermissionWaiting {
            permission: PendingPermission {
                request_id: "req-1".to_string(),
                tool_call_id: Some("tc-2".to_string()),
                title: "Run bash".to_string(),
                kind: None,
                options: vec![],
            },
        });
        assert!(ts.get().waiting_permission.is_some());

        ts.set_cancelling();
        assert_eq!(ts.get().turn_status, TurnStatus::Cancelling);

        ts.apply(&KiroDeskEventPayload::Compaction {
            params: KiroCompactionStatusParams {
                session_id: "s1".to_string(),
                status: CompactionStatus {
                    status_type: "started".to_string(),
                },
                summary: None,
            },
        });
        assert!(ts.get().compacting);

        ts.apply(&KiroDeskEventPayload::ProcessExited {
            code: Some(1),
            signal: None,
        });
        let snap = ts.get();
        assert_eq!(snap.turn_status, TurnStatus::Idle);
        assert!(!snap.compacting);
        assert!(snap.waiting_choice.is_none());
        assert!(snap.waiting_permission.is_none());

        ts.apply(&KiroDeskEventPayload::Metadata {
            params: KiroMetadataParams {
                session_id: "s1".to_string(),
                context_usage_percentage: Some(42.0),
                context_breakdown: None,
                session_credits: Some(1.5),
            },
        });
        assert_eq!(ts.get().context_usage_percentage, 42.0);
        assert_eq!(ts.get().session_credits, Some(1.5));
    }

    #[test]
    fn turn_recorder_captures_chunks_steers_and_settles_running_tools() {
        let mut rec = TurnRecorder::new();
        rec.observe(
            &KiroDeskEvent {
                seq: 1,
                ts: 1000,
                chat_id: "c1".to_string(),
                payload: KiroDeskEventPayload::TurnStarted {
                    prompt: vec![PromptContentBlock::Text {
                        text: "Attached files: /tmp/a\nDo the work".to_string(),
                    }],
                    attachments: None,
                },
            },
            Some("claude-sonnet"),
        );
        rec.observe(
            &KiroDeskEvent {
                seq: 2,
                ts: 1100,
                chat_id: "c1".to_string(),
                payload: KiroDeskEventPayload::SessionUpdate {
                    update: json!({
                        "sessionUpdate": "agent_message_chunk",
                        "content": { "type": "text", "text": "Working on it" }
                    }),
                },
            },
            Some("claude-sonnet"),
        );
        rec.observe(
            &KiroDeskEvent {
                seq: 3,
                ts: 1200,
                chat_id: "c1".to_string(),
                payload: KiroDeskEventPayload::SessionUpdate {
                    update: json!({
                        "sessionUpdate": "tool_call",
                        "toolCallId": "tool-1",
                        "title": "Run tests",
                        "status": "in_progress",
                        "content": [{ "type": "image", "data": "abc" }]
                    }),
                },
            },
            Some("claude-sonnet"),
        );
        rec.observe(
            &KiroDeskEvent {
                seq: 4,
                ts: 1300,
                chat_id: "c1".to_string(),
                payload: KiroDeskEventPayload::SteerInjected {
                    text: "stop please".to_string(),
                    client_id: Some("cid-1".to_string()),
                },
            },
            Some("claude-sonnet"),
        );

        let ending = rec
            .finish(
                TurnEndingKind::Interrupted,
                None,
                2000,
                Some("claude-sonnet"),
            )
            .unwrap();
        assert_eq!(ending.prompt, "Do the work");
        assert_eq!(ending.started_at, 1000);
        assert_eq!(ending.ended_at, 2000);
        assert_eq!(ending.items.len(), 3);
        // Tool call should have been settled to "failed" and image block stripped.
        assert_eq!(ending.items[1]["type"], "tool_call");
        assert_eq!(ending.items[1]["tool"]["status"], "failed");
        assert_eq!(ending.items[1]["tool"]["content"], json!([]));
        // Steer message recorded as user steer.
        assert_eq!(ending.items[2]["message"]["steer"], true);
        assert_eq!(ending.items[2]["message"]["text"], "stop please");
    }
}
