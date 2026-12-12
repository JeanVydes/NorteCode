//! The subagent rows the rail shows and the line the transcript keeps.

use norte_code_wire::payload::{ChildSessionStarted, ChildSessionUpdated};
use norte_code_wire::{ChildState, ServerEventKind};
use terminalui::Tree;

use crate::app::event_fold::runtime::fold_runtime_event;
use crate::session_state::SubagentRow;
use crate::ui;
use crate::ui_model::UiModel;

fn folded(kind: &norte_code_client::ReceivedKind) -> (UiModel, Tree) {
    let mut model = UiModel::detached();
    model.tab = crate::ui_model::Tab::Chat;
    let mut tree = ui::build_tree(&model);
    fold_runtime_event(kind, &mut tree, &mut model);
    (model, tree)
}

fn started(id: &str, task: &str) -> norte_code_client::ReceivedKind {
    ServerEventKind::ChildSessionStarted(ChildSessionStarted {
        child_session_id: id.to_owned(),
        agent_id: "explorer".to_owned(),
        tool_call_id: "call-1".to_owned(),
        lifetime: norte_code_wire::ChildLifetime::Turn,
        task_summary: task.to_owned(),
    })
}

fn updated(id: &str, state: ChildState, summary: Option<&str>) -> norte_code_client::ReceivedKind {
    ServerEventKind::ChildSessionUpdated(ChildSessionUpdated {
        child_session_id: id.to_owned(),
        state,
        phase: None,
        reason: norte_code_wire::ChildStateReason::TurnFinished,
        result: summary
            .map(|summary| serde_json::json!({ "status": "completed", "summary": summary })),
        output_schema_valid: None,
    })
}

#[test]
fn a_started_child_appears_once_even_when_announced_twice() {
    let (mut model, _) = folded(&started("child-12345678", "read the parser"));
    fold_runtime_event(
        &started("child-12345678", "read the parser"),
        &mut Tree::new(terminalui::node("stream", ui::Transcript::new())),
        &mut model,
    );
    assert_eq!(
        model.session().subagents,
        vec![SubagentRow {
            session: "child-12345678".to_owned(),
            agent: Some("explorer".to_owned()),
            title: Some("read the parser".to_owned()),
            state: ChildState::Running,
            phase: None,
        }]
    );
}

#[test]
fn an_update_changes_its_row_and_keeps_the_others() {
    let (mut model, mut tree) = folded(&started("child-a", "first"));
    fold_runtime_event(&started("child-b", "second"), &mut tree, &mut model);
    fold_runtime_event(
        &updated("child-a", ChildState::Failed, Some("could not read")),
        &mut tree,
        &mut model,
    );
    let rows = &model.session().subagents;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].state, ChildState::Failed);
    assert_eq!(rows[1].state, ChildState::Running);
}

#[test]
fn an_update_for_an_unseen_child_adds_it() {
    let (model, _) = folded(&updated("child-c", ChildState::Idle, Some("done")));
    assert_eq!(
        model.session().subagents,
        vec![SubagentRow {
            session: "child-c".to_owned(),
            agent: None,
            title: Some("done".to_owned()),
            state: ChildState::Idle,
            phase: None,
        }]
    );
}

#[test]
fn a_terminal_child_leaves_one_line_in_the_transcript() {
    let (_, mut tree) = folded(&started("child-12345678", "read the parser"));
    let mut model = UiModel::detached();
    fold_runtime_event(
        &updated("child-12345678", ChildState::Failed, Some("missing file")),
        &mut tree,
        &mut model,
    );
    // A repeated terminal update is not a second line.
    fold_runtime_event(
        &updated("child-12345678", ChildState::Failed, Some("missing file")),
        &mut tree,
        &mut model,
    );
    let transcript = tree.find::<ui::Transcript>("stream").expect("stream");
    let notices: Vec<_> = transcript
        .items()
        .iter()
        .filter_map(|item| match item {
            ui::Item::Notice { text, tone } => Some((text.as_str(), *tone)),
            _ => None,
        })
        .collect();
    assert_eq!(
        notices,
        vec![("subagent child-12 failed · missing file", ui::Tone::Error)]
    );
}

#[test]
fn a_phase_update_reaches_its_row_and_an_older_one_does_not_erase_it() {
    let (mut model, mut tree) = folded(&started("child-p", "work"));
    let with_phase = ServerEventKind::ChildSessionUpdated(ChildSessionUpdated {
        child_session_id: "child-p".to_owned(),
        state: ChildState::Running,
        phase: Some(norte_code_wire::Phase::Running),
        reason: norte_code_wire::ChildStateReason::PhaseChanged,
        result: None,
        output_schema_valid: None,
    });
    fold_runtime_event(&with_phase, &mut tree, &mut model);
    assert_eq!(
        model.session().subagents[0].phase,
        Some(norte_code_wire::Phase::Running)
    );
    // An event without a phase (a result, an older host) keeps what is known.
    fold_runtime_event(
        &updated("child-p", ChildState::Running, None),
        &mut tree,
        &mut model,
    );
    assert_eq!(
        model.session().subagents[0].phase,
        Some(norte_code_wire::Phase::Running)
    );
}
