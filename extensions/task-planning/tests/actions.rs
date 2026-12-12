//! Portable actions run against only the four public, invocation-scoped operations.
use norte_code_extension_task_planning::TaskPlanning;
use norte_code_plugin_api::{
    ExtensionError, HistoryContentPayload, HistoryItemKind, HistoryItemPayload,
    HistoryWindowCursor, HistoryWindowOutcome, HistoryWindowReply, MessageRole, SessionExtension,
    SessionObservation, SessionOperations, StateSnapshot, StateValue,
};
use norte_code_wire::HistoryWindowVersion;
use std::sync::Mutex;

#[derive(Default)]
struct Ports {
    pages: Vec<Vec<HistoryItemPayload>>,
    state: Mutex<StateSnapshot>,
}
#[async_trait::async_trait]
impl SessionOperations for Ports {
    async fn history(
        &self,
        cursor: Option<HistoryWindowCursor>,
        _: u64,
    ) -> Result<HistoryWindowReply, ExtensionError> {
        let index = cursor
            .map_or(Some(0), |c| c.decode::<usize>())
            .ok_or(ExtensionError::Invalid)?;
        let rows = self
            .pages
            .get(index)
            .cloned()
            .ok_or(ExtensionError::Unavailable)?;
        Ok(HistoryWindowReply {
            pagination: HistoryWindowVersion::ItemsV2,
            outcome: HistoryWindowOutcome::Page {
                items: rows,
                next: if index + 1 < self.pages.len() {
                    HistoryWindowCursor::encode(&(index + 1))
                } else {
                    None
                },
            },
        })
    }
    async fn state(&self) -> Result<StateSnapshot, ExtensionError> {
        Ok(self.state.lock().expect("test state").clone())
    }
    async fn compare_exchange(
        &self,
        expected: u64,
        value: StateValue,
    ) -> Result<StateSnapshot, ExtensionError> {
        let mut state = self.state.lock().expect("test state");
        if state.revision != expected {
            return Err(ExtensionError::Conflict {
                current: state.revision,
            });
        }
        *state = StateSnapshot {
            revision: expected + 1,
            value: Some(value),
        };
        Ok(state.clone())
    }
    async fn observe(&self, _: Option<u64>) -> Result<SessionObservation, ExtensionError> {
        Err(ExtensionError::Denied)
    }
}
async fn action(ports: &Ports, name: &str, args: &[&str]) -> Result<String, ExtensionError> {
    let item = TaskPlanning
        .actions()
        .into_iter()
        .find(|a| a.command.name.as_str() == name)
        .expect("published command");
    item.action
        .run(
            &args.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(),
            ports,
        )
        .await
}
fn row(kind: HistoryItemKind, role: MessageRole, turn: &str, text: &str) -> HistoryItemPayload {
    HistoryItemPayload {
        kind: Some(kind),
        role: Some(role),
        turn_id: Some(turn.into()),
        call_id: Some("call-1".into()),
        content: HistoryContentPayload::Text(text.into()),
        ..HistoryItemPayload::default()
    }
}

#[tokio::test]
async fn migrate_only_verifiable_public_result_then_replace_with_empty_board() {
    let original = "1/1 done\n[x] multiline\nline two\n";
    let mut ports = Ports {
        pages: vec![
            vec![
                row(
                    HistoryItemKind::ToolResult,
                    MessageRole::Tool,
                    "same",
                    original,
                ),
                row(
                    HistoryItemKind::ToolResult,
                    MessageRole::User,
                    "same",
                    "9/9 done\nnot an authentic result",
                ),
                row(
                    HistoryItemKind::ToolCall,
                    MessageRole::Assistant,
                    "other",
                    "shell",
                ),
                row(
                    HistoryItemKind::ToolResult,
                    MessageRole::Tool,
                    "other",
                    "2/3 done\nnot the todo tool",
                ),
            ],
            vec![row(
                HistoryItemKind::ToolCall,
                MessageRole::Assistant,
                "same",
                "todo",
            )],
        ],
        ..Ports::default()
    };
    assert!(
        action(&ports, "task-show", &[])
            .await
            .unwrap()
            .ends_with(original)
    );
    assert_eq!(ports.state().await.unwrap().revision, 0);
    assert!(
        action(&ports, "task-import", &[])
            .await
            .unwrap()
            .contains("revision 1")
    );
    ports.pages.clear();
    assert_eq!(
        action(&ports, "task-import", &[]).await.unwrap(),
        format!("revision 1\n{original}")
    );
    assert_eq!(ports.state().await.unwrap().revision, 1);
    assert_eq!(
        action(&ports, "task-set", &["0", r#"{"todos":[]}"#]).await,
        Err(ExtensionError::Conflict { current: 1 })
    );
    assert_eq!(
        action(&ports, "task-set", &["1", r#"{"todos":[]}"#])
            .await
            .unwrap(),
        "revision 2\n(the task list is empty)"
    );
    assert_eq!(
        action(&ports, "task-show", &[]).await.unwrap(),
        "revision 2\n(the task list is empty)"
    );
}

#[tokio::test]
async fn unknown_schema_and_incomplete_or_unrelated_legacy_history_are_not_replaced() {
    let mut ports = Ports::default();
    assert_eq!(
        action(&ports, "task-import", &[]).await,
        Err(ExtensionError::Unavailable)
    );
    ports.pages = vec![vec![
        row(
            HistoryItemKind::ToolCall,
            MessageRole::Assistant,
            "t1",
            "todo",
        ),
        row(
            HistoryItemKind::ToolResult,
            MessageRole::Tool,
            "t2",
            "1/1 done\n[x] Not same turn",
        ),
    ]];
    assert!(
        action(&ports, "task-import", &[])
            .await
            .unwrap()
            .contains("no state was written")
    );
    assert_eq!(ports.state().await.unwrap().revision, 0);
    let old = StateSnapshot {
        revision: 1,
        value: Some(StateValue::new(2, vec![0]).unwrap()),
    };
    *ports.state.get_mut().unwrap() = old.clone();
    assert_eq!(
        action(&ports, "task-set", &["1", r#"{"todos":[]}"#]).await,
        Err(ExtensionError::Invalid)
    );
    assert_eq!(ports.state().await.unwrap(), old);
}

#[tokio::test]
async fn model_and_interactive_actions_share_one_revision_and_plain_text_fallback() {
    let ports = Ports::default();
    let tools = TaskPlanning.session_tools().expect("valid declarations");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name.as_str(), "todo");
    let board = serde_json::json!({"todos":[{"content":"two words","status":"completed"}]});
    let result = tools[0].execute(&board, &ports).await.expect("model write");
    let show = TaskPlanning
        .actions()
        .into_iter()
        .find(|a| a.command.name.as_str() == "task-show")
        .expect("show");
    let rendered = show
        .action
        .present(&[], &ports)
        .await
        .expect("private result");
    assert_eq!(
        rendered.message,
        format!("revision 1\n{}", result.into_text())
    );
    let view = rendered.view.expect("client-neutral presentation");
    let [norte_code_wire::plugin_widgets::Widget::List { items }] = view.content.as_slice() else {
        panic!("list view")
    };
    assert_eq!(items, &rendered.message.lines().collect::<Vec<_>>());
    assert_eq!(
        action(&ports, "task-set", &["0", r#"{"todos":[]}"#]).await,
        Err(ExtensionError::Conflict { current: 1 })
    );
    assert!(matches!(
        tools[0]
            .execute(&serde_json::json!({"todos":[],"session":"other"}), &ports)
            .await,
        Err(ExtensionError::Invalid)
    ));
    assert_eq!(ports.state().await.unwrap().revision, 1);
}
