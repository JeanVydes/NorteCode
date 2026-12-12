//! Independently built extension. Only the last line knows about native loading.
mod bookmark;

use norte_code_plugin_api::{
    ActionContribution, CommandArgument, CommandName, CommandSpec, PluginCapability, PluginId,
    PluginManifest, SessionExtension,
};
use std::sync::Arc;

const ID: &str = "public-bookmark";
struct Fixture;

impl SessionExtension for Fixture {
    fn manifest(&self) -> PluginManifest {
        use PluginCapability::{ObserveSession, ReadHistory, ReadState, WriteState};
        let mut manifest = PluginManifest::new(PluginId::new(ID));
        manifest
            .capabilities
            .extend([ReadHistory, ObserveSession, ReadState, WriteState]);
        manifest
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
        vec![ActionContribution {
            command: CommandSpec {
                name,
                description: "Bookmark public history in the current session.".into(),
                arguments,
            },
            action: Arc::new(bookmark::Bookmark),
        }]
    }
}

norte_code_plugin_host::export_plugin!(norte_code_plugin_host::ExtensionPlugin::new(Fixture));
