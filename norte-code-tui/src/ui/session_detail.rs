//! The fields shown for a session, shared by the sessions and telemetry tabs.

use terminalui::components::badge::BadgeVariant;

use norte_code_wire::{SessionStatus, SessionSummary};

use super::detail_panel::Field;
use crate::context::human_count;
use crate::session_stats::SessionUsage;

fn duration(ms: u64) -> String {
    let secs = ms / 1000;
    if secs >= 3600 {
        format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
    } else if secs >= 60 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else {
        format!("{secs}s")
    }
}

fn status_variant(status: SessionStatus) -> BadgeVariant {
    match status {
        SessionStatus::Active => BadgeVariant::Success,
        SessionStatus::Suspended => BadgeVariant::Warning,
        SessionStatus::Closed | SessionStatus::Unknown => BadgeVariant::Neutral,
    }
}

/// The panel content for one session and its rolled-up usage.
pub(crate) fn fields(session: &SessionSummary, usage: &SessionUsage) -> Vec<Field> {
    let title = session
        .title
        .clone()
        .unwrap_or_else(|| "untitled".to_owned());
    let model = session.model.as_ref().map_or_else(
        || "unknown".to_owned(),
        |model| {
            session.provider.as_ref().map_or_else(
                || model.id.clone(),
                |provider| format!("{provider}/{}", model.id),
            )
        },
    );
    let turns = session.turn_count.unwrap_or(usage.turns.len() as u64);
    let models = usage
        .top_models(2)
        .into_iter()
        .map(|(model, count)| format!("{model} ×{count}"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut fields = vec![
        Field::new("title", title),
        Field::new("id", terminalui::clip(&session.session_id, 36)),
        Field::new("model", terminalui::clip(&model, 36)),
        Field::badge(
            "status",
            session.status.label(),
            status_variant(session.status),
        ),
        Field::new(
            "agent",
            session
                .agent
                .as_ref()
                .map_or_else(|| "unknown".to_owned(), |agent| agent.id.clone()),
        ),
        Field::new("turns", turns.to_string()),
        Field::new("requests", usage.requests.to_string()),
        Field::new(
            "tokens",
            format!("{}:{}", human_count(usage.input), human_count(usage.output)),
        ),
        Field::new("cache", format!("{:.0}%", usage.cache_rate())),
        Field::new("tools", usage.tools.to_string()),
        Field::new(
            "models",
            if models.is_empty() {
                "none".to_owned()
            } else {
                models
            },
        ),
    ];
    append_timestamps(&mut fields, session);
    if usage.errors > 0 || usage.cancelled > 0 {
        fields.push(Field::new(
            "failed",
            format!("{} err · {} cancelled", usage.errors, usage.cancelled),
        ));
    }
    if usage.duration_ms > 0 {
        fields.push(Field::new("time", duration(usage.duration_ms)));
    }
    if usage.has_cost {
        fields.push(Field::new("cost", format!("${:.4}", usage.cost)));
    }
    if let Some(parent) = &session.parent_session_id {
        fields.push(Field::new("parent", terminalui::clip(parent, 34)));
    }
    fields.push(Field::separator());
    fields.push(Field::badge(
        "pinned",
        session.pinned.to_string(),
        if session.pinned {
            BadgeVariant::Success
        } else {
            BadgeVariant::Neutral
        },
    ));
    fields.push(Field::badge(
        "archived",
        session.archived.to_string(),
        if session.archived {
            BadgeVariant::Warning
        } else {
            BadgeVariant::Neutral
        },
    ));
    fields
}

fn append_timestamps(fields: &mut Vec<Field>, session: &SessionSummary) {
    for (label, timestamp) in [
        ("created", session.created_at),
        ("updated", session.updated_at),
        ("last activity", session.last_activity_at),
    ] {
        if let Some(time) = timestamp.and_then(chrono::DateTime::from_timestamp_millis) {
            fields.push(Field::new(
                label,
                time.with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M")
                    .to_string(),
            ));
        }
    }
}

/// Discovery lists identities, not a fleet billing report. Only an exact
/// attachment can supply totals for a row, even if the selection changes.
pub(super) fn scoped_fields(
    session: &SessionSummary,
    active: Option<&str>,
    snapshot: &crate::session_state::UsageSnapshot,
) -> Vec<Field> {
    use crate::session_state::UsageSnapshot;
    let mut fields = vec![
        Field::new("id", terminalui::clip(&session.session_id, 36)),
        Field::new(
            "agent",
            session.agent.as_ref().map_or("unknown", |a| a.id.as_str()),
        ),
    ];
    if let Some(title) = &session.title {
        fields.push(Field::new("title", title.clone()));
    }
    if active != Some(session.session_id.as_str()) {
        fields.push(Field::new("usage", "open session to refresh"));
    } else {
        match snapshot {
            UsageSnapshot::NotRequested => fields.push(Field::new("usage", "Ctrl-R to refresh")),
            UsageSnapshot::Unavailable => fields.push(Field::new("usage", "unavailable")),
            UsageSnapshot::Loaded(total) => {
                fields.push(Field::new("usage", "last session snapshot"));
                append_spend(&mut fields, total);
                for (name, n) in [
                    ("requests", total.extra.requests),
                    ("input", total.input_tokens),
                    ("output", total.output_tokens),
                    ("cached", total.cached_tokens),
                    ("reasoning", total.reasoning_tokens),
                    ("tools", total.tool_calls),
                ] {
                    if let Some(n) = n {
                        fields.push(Field::new(name, n.to_string()));
                    }
                }
                if let Some(ms) = total.duration_ms {
                    fields.push(Field::new("time", duration(ms)));
                }
            }
        }
    }
    fields.push(Field::new("fleet cost", "not available here"));
    fields
}

fn append_spend(fields: &mut Vec<Field>, total: &norte_code_wire::usage::UsageTotal) {
    let unpriced = total.extra.unpriced_requests;
    let valid = total.cost.as_ref().filter(|c| {
        c.amount.is_finite()
            && c.amount >= 0.0
            && c.currency.len() == 3
            && c.currency.bytes().all(|b| b.is_ascii_uppercase())
    });
    if let Some(cost) = valid {
        let label = if unpriced == Some(0) {
            "cost"
        } else {
            "subtotal"
        };
        fields.push(Field::new(
            label,
            format!("{} {}", cost.currency, cost.amount),
        ));
    } else {
        fields.push(Field::new("cost", "unknown"));
    }
    match unpriced {
        Some(0) => {}
        Some(n) => fields.push(Field::new("unpriced", n.to_string())),
        None => fields.push(Field::new("unpriced", "unknown")),
    }
}

#[cfg(test)]
#[path = "../../tests/unit/ui/session_usage.rs"]
mod usage_tests;
