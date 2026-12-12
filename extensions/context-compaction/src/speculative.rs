//! Detached validation and explicit one-use application of a bounded proposal.
use norte_code_plugin_api::{
    ActionContribution, CommandArgument, CommandName, CommandSpec, ExtensionError, SessionAction,
    SessionOperations,
};
use std::sync::Arc;
#[derive(Clone, Copy)]
enum Action {
    Prepare,
    Apply,
    Cancel,
}
#[async_trait::async_trait]
impl SessionAction for Action {
    async fn run(
        &self,
        args: &[String],
        ops: &dyn SessionOperations,
    ) -> Result<String, ExtensionError> {
        let port = ops.context_projection()?;
        if matches!(self, Self::Prepare) {
            let p = match super::activate::proposal(args, ops).await? {
                Ok(p) => p,
                Err(message) => return Ok(message),
            };
            let ticket = port.prepare(p).await?;
            return Ok(format!("Accepted checkpoint preparation {ticket}."));
        }
        let [ticket] = args else {
            return Err(ExtensionError::Invalid);
        };
        let ticket = ticket.parse().map_err(|_| ExtensionError::Invalid)?;
        if matches!(self, Self::Cancel) {
            port.cancel_prepared(ticket).await?;
            return Ok("Cancelled checkpoint preparation.".into());
        }
        Ok(match port.apply_prepared(ticket).await? {
            None => "Checkpoint preparation is still pending.".into(),
            Some(revision) => format!("Activated prepared context revision {revision}."),
        })
    }
}
pub(super) fn actions() -> Vec<ActionContribution> {
    [
        (
            Action::Prepare,
            "context-prepare",
            "Prepare a bounded model-request checkpoint without activating it.",
            "visible-bytes",
            false,
        ),
        (
            Action::Apply,
            "context-apply",
            "Apply a prepared checkpoint after revalidating the source and grants.",
            "ticket",
            true,
        ),
        (
            Action::Cancel,
            "context-cancel",
            "Discard a pending or ready checkpoint without applying it.",
            "ticket",
            true,
        ),
    ]
    .into_iter()
    .filter_map(|(action, name, description, argument, required)| {
        Some(ActionContribution {
            command: CommandSpec {
                name: CommandName::new(name).ok()?,
                description: description.into(),
                arguments: vec![CommandArgument {
                    name: argument.into(),
                    description: argument.into(),
                    required,
                    choices: vec![],
                }],
            },
            action: Arc::new(action),
        })
    })
    .collect()
}
