//! The domain extension provides public declarations, never an agent/service handle.
use super::{ImportTasks, SetTasks, ShowTasks, manifest};
use norte_code_plugin_api::{
    ActionContribution, CommandArgument, CommandName, CommandSpec, PluginManifest, SessionAction,
    SessionExtension,
};
use std::sync::Arc;

/// Ready to register in either a compiled distribution or a trusted native packaging adapter.
pub struct TaskPlanning;
impl SessionExtension for TaskPlanning {
    fn manifest(&self) -> PluginManifest {
        manifest()
    }
    fn session_tools(
        &self,
    ) -> Result<
        Vec<norte_code_plugin_api::SessionToolContribution>,
        norte_code_plugin_api::ExtensionError,
    > {
        Ok(vec![super::model::contribution()?])
    }
    fn actions(&self) -> Vec<ActionContribution> {
        let make = |name: &str,
                    description: &str,
                    args: &[(&str, &str)],
                    action: Arc<dyn SessionAction>| {
            let name = CommandName::new(name).ok()?;
            Some(ActionContribution {
                command: CommandSpec {
                    name,
                    description: description.into(),
                    arguments: args
                        .iter()
                        .map(|(name, desc)| CommandArgument {
                            name: (*name).into(),
                            description: (*desc).into(),
                            required: true,
                            choices: Vec::new(),
                        })
                        .collect(),
                },
                action,
            })
        };
        [
            make(
                "task-show",
                "Show the current revision and checklist",
                &[],
                Arc::new(ShowTasks),
            ),
            make(
                "task-import",
                "Preserve the last visible legacy checklist before replacing it",
                &[],
                Arc::new(ImportTasks),
            ),
            make(
                "task-set",
                "Replace the checklist at its observed revision",
                &[
                    ("revision", "Revision from task-show"),
                    ("list", "JSON object containing the full todos array"),
                ],
                Arc::new(SetTasks),
            ),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}
