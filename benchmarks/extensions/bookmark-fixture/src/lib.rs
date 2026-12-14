//! Independently built extension. Only the last line knows about native loading.
mod bookmark;

use norte_code_plugin_api::{
    ActionContribution, CommandArgument, CommandName, CommandSpec, ContributionKind,
    ExtensionError, PluginCapability, PluginId, PluginManifest, SessionExtension,
    SessionToolContribution,
};
use std::sync::Arc;

const ID: &str = "public-bookmark";
const STATUS: &str = "bookmark-status";
struct Fixture;

impl SessionExtension for Fixture {
    fn manifest(&self) -> PluginManifest {
        use PluginCapability::{
            ObserveSession, ReadHistory, ReadState, RunSessionTool, WriteState,
        };
        let mut manifest = PluginManifest::new(PluginId::new(ID));
        manifest.capabilities.extend([
            ReadHistory,
            ObserveSession,
            ReadState,
            WriteState,
            RunSessionTool,
        ]);
        manifest
            .contributions
            .insert("tool.bookmark_read".into(), ContributionKind::Strategy);
        manifest.contributions.insert(
            format!("session.public-read.{STATUS}"),
            ContributionKind::Observation,
        );
        manifest
    }

    fn session_tools(&self) -> Result<Vec<SessionToolContribution>, ExtensionError> {
        Ok(vec![SessionToolContribution::typed::<
            bookmark::ReadBookmark,
            _,
        >(
            "bookmark_read",
            "Read the current session bookmark at an expected revision.",
            bookmark::Bookmark,
        )?])
    }

    fn actions(&self) -> Vec<ActionContribution> {
        let Ok(name) = CommandName::new(ID) else {
            return Vec::new();
        };
        let args = [
            (
                "action",
                "Record a bookmark or read the current one.",
                true,
                vec!["save".into(), "get".into()],
            ),
            (
                "revision",
                "Expected state revision for a save.",
                false,
                vec![],
            ),
        ];
        let arguments = args
            .into_iter()
            .map(|(name, description, required, choices)| CommandArgument {
                name: name.into(),
                description: description.into(),
                required,
                choices,
            })
            .collect();
        let Ok(status) = CommandName::new(STATUS) else {
            return Vec::new();
        };
        vec![
            ActionContribution {
                command: CommandSpec {
                    name: status,
                    description: "Read bookmark presence and revision without its contents.".into(),
                    arguments: Vec::new(),
                },
                action: Arc::new(Status),
            },
            ActionContribution {
                command: CommandSpec {
                    name,
                    description: "Bookmark public history in the current session.".into(),
                    arguments,
                },
                action: Arc::new(bookmark::Bookmark),
            },
        ]
    }
}

norte_code_plugin_host::export_plugin!(norte_code_plugin_host::ExtensionPlugin::new(&Fixture));

struct Status;
#[async_trait::async_trait]
impl norte_code_plugin_api::SessionAction for Status {
    async fn run(
        &self,
        arguments: &[String],
        ops: &dyn norte_code_plugin_api::SessionOperations,
    ) -> Result<String, ExtensionError> {
        if !arguments.is_empty() {
            return Err(ExtensionError::Invalid);
        }
        let snapshot = ops.state().await?;
        Ok(format!(
            "bookmark revision={} present={}",
            snapshot.revision,
            snapshot.value.is_some()
        ))
    }
}
