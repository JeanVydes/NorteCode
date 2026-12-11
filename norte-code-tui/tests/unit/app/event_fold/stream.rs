//! The delegation rows and the shell console a tool event produces.

use norte_code_wire::ServerEventKind;
use norte_code_wire::events::{ToolFinishedEvent, ToolStartedEvent};
use serde_json::json;
use terminalui::Tree;

use super::fold_tool_event;
fn fold_turn_event(
    kind: &norte_code_client::ReceivedKind,
    tree: &mut Tree,
    model: &mut UiModel,
    commands: &mut Option<tokio::sync::mpsc::Sender<crate::client::UiCommand>>,
) {
    let id = raep_types::TurnId::new("opaque-turn").expect("fixture ID");
    super::fold_turn_event(kind, Some(&id), tree, model, commands);
}
use crate::ui;
use crate::ui_model::UiModel;

fn started(tool: &str, arguments: serde_json::Value) -> norte_code_client::ReceivedKind {
    ServerEventKind::ToolStarted(ToolStartedEvent {
        turn: Some(1),
        call_id: "call-1".to_owned(),
        tool: tool.to_owned(),
        arguments: Some(arguments),
        source: None,
        origin: None,
    })
}

fn folded(kind: &norte_code_client::ReceivedKind) -> (UiModel, Tree) {
    let mut model = UiModel::detached();
    model.tab = crate::ui_model::Tab::Chat;
    let mut tree = ui::build_tree(&model);
    let mut commands = None;
    fold_tool_event(kind, &mut tree, &mut model, &mut commands);
    (model, tree)
}

fn tool_target(tree: &mut Tree) -> Option<String> {
    let transcript = tree.find_mut::<ui::Transcript>("stream").expect("stream");
    transcript.items().iter().find_map(|item| match item {
        ui::Item::Tool { target, .. } => target.clone(),
        _ => None,
    })
}

#[test]
fn spawn_agent_row_names_the_profile_and_the_task() {
    let (_, mut tree) = folded(&started(
        "spawn_agent",
        json!({"agent_id": "explorer", "task": "find the caller\nand report"}),
    ));

    assert_eq!(
        tool_target(&mut tree).as_deref(),
        Some("explorer · find the caller")
    );
}

#[test]
fn spawn_agent_row_falls_back_to_the_default_agent() {
    let (_, mut tree) = folded(&started("spawn_agent", json!({"task": "do it"})));

    assert_eq!(
        tool_target(&mut tree).as_deref(),
        Some("norte-code · do it")
    );
}

#[test]
fn message_agent_row_names_the_child_and_the_first_line() {
    let (_, mut tree) = folded(&started(
        "message_agent",
        json!({"child_session_id": "child-1", "content": "keep going\nmore"}),
    ));

    assert_eq!(
        tool_target(&mut tree).as_deref(),
        Some("child-1 · keep going")
    );
}

#[test]
fn message_agent_row_reads_text_parts() {
    let (_, mut tree) = folded(&started(
        "message_agent",
        json!({"child_session_id": "child-1", "content": [{"type": "text", "text": "hello"}]}),
    ));

    assert_eq!(tool_target(&mut tree).as_deref(), Some("child-1 · hello"));
}

#[test]
fn wait_agent_row_names_only_the_child() {
    let (_, mut tree) = folded(&started(
        "wait_agent",
        json!({"child_session_id": "child-1"}),
    ));

    assert_eq!(tool_target(&mut tree).as_deref(), Some("child-1"));
}

#[test]
fn a_shell_call_shows_its_command_before_it_finishes() {
    let (_, mut tree) = folded(&started("shell", json!({"script": "cargo test"})));

    let transcript = tree.find_mut::<ui::Transcript>("stream").expect("stream");
    let console = transcript
        .items()
        .iter()
        .find_map(|item| match item {
            ui::Item::Tool { console, .. } => console.as_ref(),
            _ => None,
        })
        .expect("console");
    assert_eq!(console.command, "cargo test");
}

#[test]
fn a_finished_shell_call_keeps_its_console() {
    let (_, mut tree) = folded(&started("shell", json!({"script": "echo hi"})));
    let mut model = UiModel::detached();
    model.tab = crate::ui_model::Tab::Chat;
    let mut commands = None;
    fold_tool_event(
        &ServerEventKind::ToolFinished(ToolFinishedEvent {
            turn: Some(1),
            call_id: "call-1".to_owned(),
            tool: "shell".to_owned(),
            is_error: false,
            output: Some("hi".to_owned()),
            error: None,
            truncated: false,
            detached: false,
            duration_ms: 0,
        }),
        &mut tree,
        &mut model,
        &mut commands,
    );

    let transcript = tree.find_mut::<ui::Transcript>("stream").expect("stream");
    let console = transcript
        .items()
        .iter()
        .find_map(|item| match item {
            ui::Item::Tool { console, .. } => console.as_ref(),
            _ => None,
        })
        .expect("console");
    assert_eq!(console.command, "echo hi");
}

#[test]
fn expanding_a_shell_event_reveals_its_full_script_without_output() {
    use ratatui::{buffer::Buffer, layout::Rect};
    use terminalui::{Theme, node};

    let script = "printf '%s' first-argument-that-exceeds-the-header-width\n    printf second-line";
    let arguments = crate::shell::ShellArgs {
        script: Some(script.to_owned()),
        ..Default::default()
    };
    let event = started("shell", serde_json::to_value(arguments).unwrap());
    let mut model = UiModel::detached();
    model.tab = crate::ui_model::Tab::Chat;
    let mut tree = Tree::new(node("stream", ui::Transcript::new()));
    let mut commands = None;
    fold_tool_event(&event, &mut tree, &mut model, &mut commands);

    let area = Rect::new(0, 0, 36, 12);
    let theme = Theme::default();
    let mut buffer = Buffer::empty(area);
    tree.render(area, &mut buffer, &theme);
    assert!(
        tree.find_mut::<ui::Transcript>("stream")
            .unwrap()
            .toggle_tool_at(0)
    );

    let mut buffer = Buffer::empty(area);
    tree.render(area, &mut buffer, &theme);
    let rows = (0..area.height)
        .map(|y| {
            (0..area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect::<Vec<_>>();
    assert!(
        rows.iter()
            .any(|row| row.trim_start().starts_with("$ printf"))
    );
    assert!(rows.iter().any(|row| row.contains("the-header-width")));
    assert!(
        rows.iter()
            .any(|row| row.contains("    printf second-line"))
    );
}

#[test]
fn a_stopped_turn_marks_its_running_tools_interrupted_and_says_so() {
    use norte_code_wire::events::TurnStopped;
    use terminalui::Tree;

    use crate::ui::ToolState;

    let mut model = UiModel::detached();
    model.tab = crate::ui_model::Tab::Chat;
    let mut tree = Tree::new(terminalui::node("stream", ui::Transcript::new()));
    let mut commands = None;
    fold_tool_event(
        &started("shell", json!({"script": "sleep 5"})),
        &mut tree,
        &mut model,
        &mut commands,
    );
    let stopped = ServerEventKind::TurnStopped(TurnStopped {
        turn: None,
        reason: "cancelled".to_owned(),
    });
    fold_turn_event(&stopped, &mut tree, &mut model, &mut commands);

    let transcript = tree.find::<ui::Transcript>("stream").expect("stream");
    let (state, console_running) = transcript
        .items()
        .iter()
        .find_map(|item| match item {
            ui::Item::Tool { state, console, .. } => Some((
                *state,
                console.as_ref().is_some_and(|console| console.is_running()),
            )),
            _ => None,
        })
        .expect("tool row");
    assert_eq!(state, ToolState::Interrupted, "never answered is not done");
    assert!(!console_running, "the console stops claiming to be live");
    assert!(transcript.items().iter().any(|item| matches!(
        item,
        ui::Item::Notice { text, .. } if text == "turn stopped · cancelled"
    )));
}

#[test]
fn a_turn_phase_replaces_the_idle_phase_left_from_attach() {
    use crate::ui_model::TurnState;
    use norte_code_wire::TurnPhaseName;
    use norte_code_wire::events::{TurnPhase, TurnStarted};

    let mut model = UiModel::detached();
    model.session_mut().session_phase = Some(norte_code_wire::Phase::Idle);
    let mut tree = Tree::new(terminalui::node("stream", ui::Transcript::new()));
    let mut commands = None;

    fold_turn_event(
        &ServerEventKind::TurnStarted(TurnStarted { turn: Some(1) }),
        &mut tree,
        &mut model,
        &mut commands,
    );
    assert_eq!(model.session().session_phase, None);
    assert_eq!(model.session().turn, TurnState::Connecting);

    fold_turn_event(
        &ServerEventKind::TurnPhase(TurnPhase {
            turn: Some(1),
            phase: TurnPhaseName::Started,
        }),
        &mut tree,
        &mut model,
        &mut commands,
    );
    assert_eq!(model.session().turn, TurnState::Connecting);

    fold_turn_event(
        &ServerEventKind::TurnPhase(TurnPhase {
            turn: Some(1),
            phase: TurnPhaseName::CallingProvider,
        }),
        &mut tree,
        &mut model,
        &mut commands,
    );
    assert_eq!(model.session().turn, TurnState::Thinking);
}

#[test]
fn ownership_is_targeted_and_queued_input_does_not_steal_the_running_turn() {
    use crate::ui_model::SessionAttachmentState;
    use norte_code_wire::{AttachmentStateEvent, InputAccepted, TurnStarted, TurnStopped};
    use raep_types::AttachMode;
    let mut model = UiModel::detached();
    model.focus_session(&norte_code_wire::SessionKey::new("s"));
    model.session_mut().attachment = SessionAttachmentState::Attached;
    let mut tree = ui::build_tree(&model);
    let state = |id: &str, mode, revoked| {
        ServerEventKind::AttachmentState(AttachmentStateEvent {
            client_id: Some(id.into()),
            mode,
            revoked,
            active_turn: None,
        })
    };
    assert!(!model.session().can_write());
    fold_turn_event(
        &state("ours", AttachMode::Controller, false),
        &mut tree,
        &mut model,
        &mut None,
    );
    assert!(model.session().can_write());
    fold_turn_event(
        &state("other", AttachMode::Observer, true),
        &mut tree,
        &mut model,
        &mut None,
    );
    assert!(model.session().can_write());
    fold_turn_event(
        &state("ours", AttachMode::Observer, true),
        &mut tree,
        &mut model,
        &mut None,
    );
    assert!(!model.session().can_write());
    fold_turn_event(
        &state("other", AttachMode::Controller, false),
        &mut tree,
        &mut model,
        &mut None,
    );
    assert!(model.session().observer());
    fold_turn_event(
        &state("ours", AttachMode::Controller, false),
        &mut tree,
        &mut model,
        &mut None,
    );
    fold_turn_event(
        &ServerEventKind::TurnStarted(TurnStarted { turn: Some(4) }),
        &mut tree,
        &mut model,
        &mut None,
    );
    fold_turn_event(
        &ServerEventKind::InputAccepted(InputAccepted {
            turn_id: "turn_5".into(),
            queued: true,
        }),
        &mut tree,
        &mut model,
        &mut None,
    );
    fold_turn_event(
        &ServerEventKind::TurnStopped(TurnStopped {
            turn: Some(3),
            reason: "late".into(),
        }),
        &mut tree,
        &mut model,
        &mut None,
    );
    assert_eq!(
        model.session().active_turn.as_ref().map(|t| t.id.as_str()),
        Some("opaque-turn")
    );
    fold_turn_event(
        &ServerEventKind::TurnStopped(TurnStopped {
            turn: Some(4),
            reason: "cancelled".into(),
        }),
        &mut tree,
        &mut model,
        &mut None,
    );
    fold_turn_event(
        &ServerEventKind::TurnStarted(TurnStarted { turn: Some(4) }),
        &mut tree,
        &mut model,
        &mut None,
    );
    assert!(model.session().active_turn.is_none());
}

#[test]
fn metadata_only_call_does_not_invent_target_diff_or_delegated_agent() {
    for tool in ["spawn_agent", "edit", "shell"] {
        let kind = ServerEventKind::ToolStarted(ToolStartedEvent {
            turn: Some(1),
            call_id: "call-1".into(),
            tool: tool.into(),
            arguments: None,
            source: None,
            origin: None,
        });
        let (_, mut tree) = folded(&kind);
        assert!(tree.find_mut::<ui::Transcript>("stream").unwrap().items().iter().any(|i| matches!(i,
            ui::Item::Tool { name, target:None, diff:None, console:None, meta:Some(note),.. }
            if name==tool && note=="arguments private"
        )));
    }
}
