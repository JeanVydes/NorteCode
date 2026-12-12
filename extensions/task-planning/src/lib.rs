//! A replaceable task board. All access is through an invocation supplied by the host.
#![forbid(unsafe_code)]
use norte_code_plugin_api::{
    ExtensionError, PluginCapability, PluginId, PluginManifest, SessionAction, SessionOperations,
    StateSnapshot, StateValue,
};
use norte_code_wire::{
    TodoInfo, TodoStatus,
    plugin_widgets::{Widget, WidgetView},
};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;

mod legacy;
mod model;
mod registration;
pub use registration::TaskPlanning;

/// Stable plugin name, not a session identifier or a grant.
pub const PLUGIN_ID: &str = "task-planning";
/// Model-facing checklist contribution. Historical tasks remain readable when it is disabled.
pub const TOOL_NAME: &str = "todo";
const SCHEMA: u32 = 1;

/// The whole list after an update; uses the same checklist element type as old sessions.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TaskBoard {
    /// Tasks in display order; an explicitly empty saved board supersedes old history.
    pub todos: Vec<TodoInfo>,
}

impl TaskBoard {
    /// The same text is used by a command, a prompt contributor and an unextended client.
    #[must_use]
    pub fn fallback(&self) -> String {
        if self.todos.is_empty() {
            return "(the task list is empty)".into();
        }
        let done = self
            .todos
            .iter()
            .filter(|t| t.status == TodoStatus::Completed)
            .count();
        let mut text = format!("{done}/{} done\n", self.todos.len());
        for t in &self.todos {
            let marker = match t.status {
                TodoStatus::Pending => "[ ]",
                TodoStatus::InProgress => "[~]",
                TodoStatus::Completed => "[x]",
            };
            let _ = writeln!(text, "{marker} {}", t.content);
        }
        text
    }
}

/// A neutral view and its text fallback always describe the same state snapshot.
fn presentation(message: String) -> norte_code_plugin_api::ActionOutput {
    // The fallback remains complete; duplicating a large checklist in a widget can exceed
    // the host's reply cap after the state mutation has already succeeded.
    let view = (message.len() <= 4096).then(|| WidgetView {
        title: Some("Tasks".into()),
        content: vec![Widget::List {
            items: message.lines().map(str::to_owned).collect(),
        }],
    });
    norte_code_plugin_api::ActionOutput {
        message,
        view,
        ..Default::default()
    }
}

/// Preserve a historical display verbatim: multiline task text cannot always be losslessly parsed.
#[derive(Deserialize, Serialize)]
#[serde(
    tag = "kind",
    content = "data",
    rename_all = "snake_case",
    deny_unknown_fields
)]
enum SavedBoard {
    Board(TaskBoard),
    Legacy(String),
}
impl SavedBoard {
    fn decode(snapshot: &StateSnapshot) -> Result<Option<Self>, ExtensionError> {
        let Some(value) = &snapshot.value else {
            return Ok(None);
        };
        if value.schema() != SCHEMA {
            return Err(ExtensionError::Invalid);
        }
        serde_json::from_slice(value.bytes())
            .map(Some)
            .map_err(|_| ExtensionError::Invalid)
    }
    fn value(&self) -> Result<StateValue, ExtensionError> {
        Ok(StateValue::new(
            SCHEMA,
            serde_json::to_vec(self).map_err(|_| ExtensionError::Invalid)?,
        )?)
    }
    fn fallback(self) -> String {
        match self {
            Self::Legacy(text) => text,
            Self::Board(board) => board.fallback(),
        }
    }
}
/// A scoped manifest: no authority to another plugin, session, tool result, or file.
#[must_use]
pub fn manifest() -> PluginManifest {
    let mut m = PluginManifest::new(PluginId::new(PLUGIN_ID));
    m.contributions.insert(
        "tasks.board".into(),
        norte_code_wire::plugin_manifest::ContributionKind::Strategy,
    );
    m.contributions.insert(
        format!("tool.{TOOL_NAME}"),
        norte_code_wire::plugin_manifest::ContributionKind::Strategy,
    );
    m.capabilities.extend([
        PluginCapability::ReadHistory,
        PluginCapability::ReadState,
        PluginCapability::WriteState,
        PluginCapability::RunSessionTool,
    ]);
    m
}

/// Display the current list and revision; never persist or grant access during a read.
pub struct ShowTasks;

#[async_trait::async_trait]
impl SessionAction for ShowTasks {
    async fn run(
        &self,
        args: &[String],
        ops: &dyn SessionOperations,
    ) -> Result<String, ExtensionError> {
        if !args.is_empty() {
            return Err(ExtensionError::Invalid);
        }
        let state = ops.state().await?;
        let text = match SavedBoard::decode(&state)? {
            Some(b) => b.fallback(),
            None => legacy::visible(ops)
                .await?
                .unwrap_or_else(|| TaskBoard::default().fallback()),
        };
        Ok(format!("revision {}\n{text}", state.revision))
    }

    async fn present(
        &self,
        args: &[String],
        ops: &dyn SessionOperations,
    ) -> Result<norte_code_plugin_api::ActionOutput, ExtensionError> {
        self.run(args, ops).await.map(presentation)
    }
}

/// Atomically replace the board. The caller must supply the revision shown by its last read.
pub struct SetTasks;

#[async_trait::async_trait]
impl SessionAction for SetTasks {
    async fn run(
        &self,
        args: &[String],
        ops: &dyn SessionOperations,
    ) -> Result<String, ExtensionError> {
        let [revision, document] = args else {
            return Err(ExtensionError::Invalid);
        };
        let expected = revision.parse().map_err(|_| ExtensionError::Invalid)?;
        if document.len() > norte_code_wire::plugin_state::MAX_PLUGIN_STATE_BYTES {
            return Err(ExtensionError::TooLarge);
        }
        let board: TaskBoard =
            serde_json::from_str(document).map_err(|_| ExtensionError::Invalid)?;
        let snapshot = ops.state().await?;
        if snapshot.revision != expected {
            return Err(ExtensionError::Conflict {
                current: snapshot.revision,
            });
        }
        // Never replace a newer or corrupt application schema just because its CAS number matches.
        SavedBoard::decode(&snapshot)?;
        let text = board.fallback();
        let saved = ops
            .compare_exchange(expected, SavedBoard::Board(board).value()?)
            .await?;
        Ok(format!("revision {}\n{text}", saved.revision))
    }

    async fn present(
        &self,
        args: &[String],
        ops: &dyn SessionOperations,
    ) -> Result<norte_code_plugin_api::ActionOutput, ExtensionError> {
        self.run(args, ops).await.map(presentation)
    }
}

/// Explicitly migrate only a confirmed legacy checklist into uninitialized namespaced state.
pub struct ImportTasks;
#[async_trait::async_trait]
impl SessionAction for ImportTasks {
    async fn run(
        &self,
        args: &[String],
        ops: &dyn SessionOperations,
    ) -> Result<String, ExtensionError> {
        if !args.is_empty() {
            return Err(ExtensionError::Invalid);
        }
        let state = ops.state().await?;
        if let Some(board) = SavedBoard::decode(&state)? {
            return Ok(format!("revision {}\n{}", state.revision, board.fallback()));
        }
        let Some(text) = legacy::visible(ops).await? else {
            return Ok("No historical checklist to import; no state was written.".into());
        };
        let saved = ops
            .compare_exchange(state.revision, SavedBoard::Legacy(text).value()?)
            .await?;
        Ok(format!(
            "Preserved the historical checklist at revision {}.",
            saved.revision
        ))
    }
}
