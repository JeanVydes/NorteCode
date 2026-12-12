//! Independent action consumer. No service dependency and no executable or prompt argument.
use norte_code_plugin_api::{
    ActionContribution, CommandArgument, CommandName, CommandSpec, ExtensionError,
    PluginCapability, PluginId, PluginManifest, SessionAction, SessionExtension, SessionOperations,
    supervision::{RecipeId, WorkKey},
};
use std::sync::Arc;
struct Fixture;
const ID: &str = "fixture-recipe";
impl SessionExtension for Fixture {
    fn manifest(&self) -> PluginManifest {
        let mut m = PluginManifest::new(PluginId::new(ID));
        m.capabilities.insert(PluginCapability::SuperviseJobs);
        m
    }
    fn actions(&self) -> Vec<ActionContribution> {
        let Ok(name) = CommandName::new(ID) else {
            return vec![];
        };
        vec![ActionContribution {
            command: CommandSpec {
                name,
                description: "Request a fixed operator recipe.".into(),
                arguments: ["recipe", "key"]
                    .into_iter()
                    .map(|field| CommandArgument {
                        name: field.into(),
                        description: field.into(),
                        required: true,
                        choices: vec![],
                    })
                    .collect(),
            },
            action: Arc::new(Fixture),
        }]
    }
}
#[async_trait::async_trait]
impl SessionAction for Fixture {
    async fn run(
        &self,
        args: &[String],
        ops: &dyn SessionOperations,
    ) -> Result<String, ExtensionError> {
        let [recipe, key] = args else {
            return Err(ExtensionError::Invalid);
        };
        let result = ops
            .submit_fixed_recipe(&RecipeId::new(recipe.clone())?, &WorkKey::new(key.clone())?)
            .await?;
        Ok(format!("{result:?}"))
    }
}
norte_code_plugin_host::export_plugin!(norte_code_plugin_host::ExtensionPlugin::new(&Fixture));
