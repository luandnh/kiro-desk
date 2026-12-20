use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::db::{Database, DbResult, ProjectRow, TurnUsageInput};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectLabel {
    pub project_id: String,
    pub name: String,
}

impl From<&ProjectRow> for ProjectLabel {
    fn from(row: &ProjectRow) -> Self {
        Self {
            project_id: row.project_id.clone(),
            name: row.name.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageAnalyticsTotals {
    pub credits: f64,
    pub turns: usize,
    pub elapsed_ms: i64,
    pub active_chats: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageAnalyticsDaily {
    pub date: String,
    pub credits: f64,
    pub turns: usize,
    pub elapsed_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageAnalyticsModel {
    pub model_id: String,
    pub credits: f64,
    pub turns: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageAnalyticsProject {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    pub name: String,
    pub credits: f64,
    pub turns: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageAnalyticsResponse {
    pub days: usize,
    pub totals: UsageAnalyticsTotals,
    pub daily: Vec<UsageAnalyticsDaily>,
    pub by_model: Vec<UsageAnalyticsModel>,
    pub by_project: Vec<UsageAnalyticsProject>,
}

/// Records a completed turn's usage in `turn_usage`.
pub fn record_turn_usage(db: &Database, entry: &TurnUsageInput) -> DbResult<i64> {
    db.record_turn_usage(entry)
}

/// Aggregates usage analytics over the last `raw_days` UTC calendar days (clamped to `1..=365`,
/// defaulting to `30` when `None`). Matches `getUsageAnalytics` in
/// `server/src/session/usageAnalytics.ts`.
pub fn get_usage_analytics(
    db: &Database,
    raw_days: Option<i64>,
    projects: &[ProjectLabel],
) -> DbResult<UsageAnalyticsResponse> {
    get_usage_analytics_at(db, raw_days, projects, Utc::now())
}

/// Deterministic variant of [`get_usage_analytics`] anchored to `now_utc`.
pub fn get_usage_analytics_at(
    db: &Database,
    raw_days: Option<i64>,
    projects: &[ProjectLabel],
    now_utc: DateTime<Utc>,
) -> DbResult<UsageAnalyticsResponse> {
    let days = raw_days.unwrap_or(30).clamp(1, 365) as usize;
    let today = now_utc.date_naive();

    let mut daily: Vec<UsageAnalyticsDaily> = Vec::with_capacity(days);
    let mut daily_index: HashMap<String, usize> = HashMap::with_capacity(days);
    for i in (0..days).rev() {
        let day = today - Duration::days(i as i64);
        let key = day.format("%Y-%m-%d").to_string();
        daily_index.insert(key.clone(), daily.len());
        daily.push(UsageAnalyticsDaily {
            date: key,
            credits: 0.0,
            turns: 0,
            elapsed_ms: 0,
        });
    }

    let cutoff_iso = format!("{}T00:00:00.000Z", daily[0].date);
    let rows = db.list_turn_usage_since(&cutoff_iso)?;

    let project_names: HashMap<&str, &str> = projects
        .iter()
        .map(|p| (p.project_id.as_str(), p.name.as_str()))
        .collect();
    let mut active_chat_ids: HashSet<String> = HashSet::new();
    let mut model_map: HashMap<String, UsageAnalyticsModel> = HashMap::new();
    let mut project_map: HashMap<String, UsageAnalyticsProject> = HashMap::new();

    let mut total_credits = 0.0_f64;
    let mut total_turns = 0usize;
    let mut total_elapsed_ms = 0i64;

    for row in rows {
        let credits = if row.credits.is_finite() {
            row.credits
        } else {
            0.0
        };
        let elapsed_ms = row.elapsed_ms;

        total_credits += credits;
        total_turns += 1;
        total_elapsed_ms += elapsed_ms;
        active_chat_ids.insert(row.chat_id);

        if let Some(day_key) = row.created_at.get(..10)
            && let Some(&idx) = daily_index.get(day_key)
        {
            let bucket = &mut daily[idx];
            bucket.credits += credits;
            bucket.turns += 1;
            bucket.elapsed_ms += elapsed_ms;
        }

        let model_id = row
            .model_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("unknown")
            .to_string();
        let model_bucket =
            model_map
                .entry(model_id.clone())
                .or_insert_with(|| UsageAnalyticsModel {
                    model_id,
                    credits: 0.0,
                    turns: 0,
                });
        model_bucket.credits += credits;
        model_bucket.turns += 1;

        let proj_id = row.project_id.filter(|s| !s.is_empty());
        let proj_key = proj_id.clone().unwrap_or_default();
        let proj_bucket = project_map.entry(proj_key).or_insert_with(|| {
            let name = proj_id
                .as_deref()
                .and_then(|id| project_names.get(id).copied())
                .unwrap_or("Scratch")
                .to_string();
            UsageAnalyticsProject {
                project_id: proj_id,
                name,
                credits: 0.0,
                turns: 0,
            }
        });
        proj_bucket.credits += credits;
        proj_bucket.turns += 1;
    }

    let mut by_model: Vec<UsageAnalyticsModel> = model_map.into_values().collect();
    by_model.sort_by(|a, b| {
        b.credits
            .total_cmp(&a.credits)
            .then_with(|| b.turns.cmp(&a.turns))
            .then_with(|| a.model_id.cmp(&b.model_id))
    });

    let mut by_project: Vec<UsageAnalyticsProject> = project_map.into_values().collect();
    by_project.sort_by(|a, b| {
        b.credits
            .total_cmp(&a.credits)
            .then_with(|| b.turns.cmp(&a.turns))
            .then_with(|| a.name.cmp(&b.name))
    });

    Ok(UsageAnalyticsResponse {
        days,
        totals: UsageAnalyticsTotals {
            credits: total_credits,
            turns: total_turns,
            elapsed_ms: total_elapsed_ms,
            active_chats: active_chat_ids.len(),
        },
        daily,
        by_model,
        by_project,
    })
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    #[test]
    fn aggregates_7_30_90_day_daily_model_and_project_usage() {
        let db = Database::open_in_memory().unwrap();
        let anchor = Utc.with_ymd_and_hms(2026, 11, 20, 15, 0, 0).unwrap();

        let ts = |days_ago: i64| (anchor - Duration::days(days_ago)).to_rfc3339();

        // Today (0 days ago)
        record_turn_usage(
            &db,
            &TurnUsageInput {
                chat_id: "u-chat-1".to_string(),
                project_id: Some("p-alpha".to_string()),
                model_id: Some("claude-sonnet-4".to_string()),
                credits: 1.5,
                elapsed_ms: 4200,
                created_at: Some(ts(0)),
            },
        )
        .unwrap();
        record_turn_usage(
            &db,
            &TurnUsageInput {
                chat_id: "u-chat-1".to_string(),
                project_id: Some("p-alpha".to_string()),
                model_id: Some("claude-opus-4".to_string()),
                credits: 4.0,
                elapsed_ms: 9100,
                created_at: Some(ts(0)),
            },
        )
        .unwrap();
        // Yesterday (1 day ago) — Scratch chat
        record_turn_usage(
            &db,
            &TurnUsageInput {
                chat_id: "u-chat-2".to_string(),
                project_id: None,
                model_id: Some("claude-sonnet-4".to_string()),
                credits: 0.5,
                elapsed_ms: 1800,
                created_at: Some(ts(1)),
            },
        )
        .unwrap();
        // 20 days ago (included in 30d & 90d, excluded from 7d)
        record_turn_usage(
            &db,
            &TurnUsageInput {
                chat_id: "u-chat-3".to_string(),
                project_id: Some("p-beta".to_string()),
                model_id: None,
                credits: 2.0,
                elapsed_ms: 3000,
                created_at: Some(ts(20)),
            },
        )
        .unwrap();
        // 60 days ago (included in 90d only)
        record_turn_usage(
            &db,
            &TurnUsageInput {
                chat_id: "u-chat-4".to_string(),
                project_id: Some("p-alpha".to_string()),
                model_id: Some("claude-haiku-4.5".to_string()),
                credits: 0.25,
                elapsed_ms: 900,
                created_at: Some(ts(60)),
            },
        )
        .unwrap();

        let projects = vec![
            ProjectLabel {
                project_id: "p-alpha".to_string(),
                name: "Alpha".to_string(),
            },
            ProjectLabel {
                project_id: "p-beta".to_string(),
                name: "Beta".to_string(),
            },
        ];

        // 7-day window
        let a7 = get_usage_analytics_at(&db, Some(7), &projects, anchor).unwrap();
        assert_eq!(a7.days, 7);
        assert_eq!(a7.daily.len(), 7);
        assert_eq!(a7.totals.turns, 3);
        assert_eq!(a7.totals.active_chats, 2);
        assert!((a7.totals.credits - 6.0).abs() < 1e-9);
        assert_eq!(a7.totals.elapsed_ms, 15100);
        assert_eq!(a7.by_model[0].model_id, "claude-opus-4");
        assert_eq!(a7.by_model[1].model_id, "claude-sonnet-4");
        assert_eq!(a7.by_model[1].turns, 2);
        assert_eq!(a7.by_project[0].name, "Alpha");
        assert_eq!(a7.by_project[0].project_id.as_deref(), Some("p-alpha"));
        assert_eq!(a7.by_project[1].name, "Scratch");
        assert_eq!(a7.by_project[1].project_id, None);

        // 30-day window (default)
        let a30 = get_usage_analytics_at(&db, None, &projects, anchor).unwrap();
        assert_eq!(a30.days, 30);
        assert_eq!(a30.daily.len(), 30);
        assert_eq!(a30.totals.turns, 4);
        assert_eq!(a30.totals.active_chats, 3);
        assert!((a30.totals.credits - 8.0).abs() < 1e-9);
        assert!(a30.by_model.iter().any(|m| m.model_id == "unknown"));

        // 90-day window
        let a90 = get_usage_analytics_at(&db, Some(90), &projects, anchor).unwrap();
        assert_eq!(a90.days, 90);
        assert_eq!(a90.daily.len(), 90);
        assert_eq!(a90.totals.turns, 5);
        assert_eq!(a90.totals.active_chats, 4);
        assert!((a90.totals.credits - 8.25).abs() < 1e-9);
    }
}
