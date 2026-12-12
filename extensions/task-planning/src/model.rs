//! The model sees the same `todo` name and typed array as in historical transcripts.
//! The tool receives no storage handle, workspace, controller, or session selector.
use super::{SavedBoard, TOOL_NAME, TaskBoard};
use norte_code_plugin_api::{
    ExtensionError, SessionOperations, SessionToolContribution, SessionToolText, TypedSessionTool,
};

pub(super) struct ReplaceChecklist;

#[async_trait::async_trait]
impl TypedSessionTool<TaskBoard> for ReplaceChecklist {
    async fn run(
        &self,
        board: TaskBoard,
        session: &dyn SessionOperations,
    ) -> Result<SessionToolText, ExtensionError> {
        let current = session.state().await?;
        SavedBoard::decode(&current)?;
        let text = SessionToolText::new(board.fallback())?;
        session
            .compare_exchange(current.revision, SavedBoard::Board(board).value()?)
            .await?;
        Ok(text)
    }
}
pub(super) fn contribution() -> Result<SessionToolContribution, ExtensionError> {
    SessionToolContribution::typed::<TaskBoard, _>(
        TOOL_NAME,
        "Replace the session's checklist with the complete list of pending, in-progress and completed tasks.",
        ReplaceChecklist,
    )
}
