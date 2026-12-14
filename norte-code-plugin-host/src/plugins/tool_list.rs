//! Tools from one resolved set of plugin residents.
use super::{AnyFunction, Arc, Plugins};
impl Plugins {
    pub(crate) fn session_tools_named(
        &self,
    ) -> Result<Vec<(String, norte_code_plugin_api::SessionToolContribution)>, String> {
        let mut tools = Vec::new();
        for plugin in &self.loaded {
            let name = plugin.name();
            let declared = plugin
                .read()
                .session_tools()
                .map_err(|err| format!("invalid model tool from {name}: {err}"))?;
            tools.extend(declared.into_iter().map(|tool| (name.to_owned(), tool)));
        }
        Ok(tools)
    }

    /// Every tool paired with the name of the plugin that declared it.
    #[must_use]
    pub fn tools_named(&self) -> Vec<(String, Arc<dyn AnyFunction>)> {
        self.loaded
            .iter()
            .flat_map(|plugin| {
                let name = plugin.name().to_owned();
                plugin
                    .read()
                    .tools()
                    .into_iter()
                    .map(move |tool| (name.clone(), tool))
            })
            .collect()
    }
}
