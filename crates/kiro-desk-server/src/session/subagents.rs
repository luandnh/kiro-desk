//! In-memory subagent tracker for one live chat session.
//! Matches `server/src/session/SubagentTracker.ts`.

use std::collections::HashMap;

use kiro_desk_core::db::now_iso_utc;

use crate::protocol::{SubagentStatus, SubagentSummary};

/// Tracks a chat's subagents for the lifetime of its live process.
///
/// kiro starts each subagent with a tool call whose `_meta.kiro.kind == "agent-subtask"`
/// and `_meta.kiro.agentSubtaskId` identifies the subagent, then emits the subagent's
/// own updates on the parent session tagged with `_meta.kiro.agentSubtaskId`.
/// Each mutating method returns `true` only when the visible state changed.
#[derive(Debug, Default)]
pub struct SubagentTracker {
    by_id: HashMap<String, SubagentSummary>,
}

impl SubagentTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the start of a subagent from the parent tool call.
    pub fn started(&mut self, subagent_id: &str, tool_call_id: &str, name: &str) -> bool {
        self.started_at(subagent_id, tool_call_id, name, &now_iso_utc())
    }

    pub fn started_at(
        &mut self,
        subagent_id: &str,
        tool_call_id: &str,
        name: &str,
        at: &str,
    ) -> bool {
        if self.by_id.contains_key(subagent_id) {
            return false;
        }
        self.by_id.insert(
            subagent_id.to_string(),
            SubagentSummary {
                session_id: subagent_id.to_string(),
                stage_name: name.to_string(),
                tool_call_id: Some(tool_call_id.to_string()),
                status: SubagentStatus::Working,
                activity: None,
                created_at: at.to_string(),
                updated_at: at.to_string(),
            },
        );
        true
    }

    /// Updates a working subagent's current activity phrase from one of its own updates.
    pub fn progressed(&mut self, subagent_id: &str, activity: Option<&str>) -> bool {
        self.progressed_at(subagent_id, activity, &now_iso_utc())
    }

    pub fn progressed_at(&mut self, subagent_id: &str, activity: Option<&str>, at: &str) -> bool {
        let Some(sub) = self.by_id.get_mut(subagent_id) else {
            return false;
        };
        if sub.status != SubagentStatus::Working {
            return false;
        }
        sub.updated_at = at.to_string();
        let Some(act) = activity.filter(|a| !a.is_empty()) else {
            return false;
        };
        if sub.activity.as_deref() == Some(act) {
            return false;
        }
        sub.activity = Some(act.to_string());
        true
    }

    /// Marks the subagent started by `tool_call_id` as completed or failed.
    pub fn finished(&mut self, tool_call_id: &str, ok: bool) -> bool {
        self.finished_at(tool_call_id, ok, &now_iso_utc())
    }

    pub fn finished_at(&mut self, tool_call_id: &str, ok: bool, at: &str) -> bool {
        for sub in self.by_id.values_mut() {
            if sub.tool_call_id.as_deref() != Some(tool_call_id)
                || sub.status != SubagentStatus::Working
            {
                continue;
            }
            sub.status = if ok {
                SubagentStatus::Completed
            } else {
                SubagentStatus::Failed
            };
            sub.activity = None;
            sub.updated_at = at.to_string();
            return true;
        }
        false
    }

    /// Called when the parent turn ends: any subagent still marked working was stopped with it.
    pub fn turn_ended(&mut self) -> bool {
        let at = now_iso_utc();
        let mut changed = false;
        for sub in self.by_id.values_mut() {
            if sub.status != SubagentStatus::Working {
                continue;
            }
            sub.status = SubagentStatus::Failed;
            sub.activity = Some("Stopped".to_string());
            sub.updated_at = at.clone();
            changed = true;
        }
        changed
    }

    /// Snapshot of all tracked subagents sorted by `created_at` ascending.
    pub fn list(&self) -> Vec<SubagentSummary> {
        let mut out: Vec<SubagentSummary> = self.by_id.values().cloned().collect();
        out.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        out
    }

    pub fn get(&self, subagent_id: &str) -> Option<SubagentSummary> {
        self.by_id.get(subagent_id).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_subagent_lifecycle() {
        let mut tracker = SubagentTracker::new();
        assert!(tracker.started_at("sub-1", "tc-1", "research", "2026-01-01T00:00:01.000Z"));
        assert!(!tracker.started_at("sub-1", "tc-1", "research", "2026-01-01T00:00:02.000Z"));

        assert!(tracker.progressed_at("sub-1", Some("Reading foo.rs"), "2026-01-01T00:00:03.000Z"));
        assert!(!tracker.progressed_at(
            "sub-1",
            Some("Reading foo.rs"),
            "2026-01-01T00:00:04.000Z"
        ));
        assert!(!tracker.progressed_at("sub-1", None, "2026-01-01T00:00:05.000Z"));

        assert!(tracker.started_at("sub-2", "tc-2", "lint", "2026-01-01T00:00:06.000Z"));
        assert!(tracker.finished_at("tc-1", true, "2026-01-01T00:00:07.000Z"));
        assert!(!tracker.finished_at("tc-1", true, "2026-01-01T00:00:08.000Z"));

        assert!(tracker.turn_ended());
        let list = tracker.list();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].session_id, "sub-1");
        assert_eq!(list[0].status, SubagentStatus::Completed);
        assert_eq!(list[0].activity, None);
        assert_eq!(list[1].session_id, "sub-2");
        assert_eq!(list[1].status, SubagentStatus::Failed);
        assert_eq!(list[1].activity.as_deref(), Some("Stopped"));
    }
}
