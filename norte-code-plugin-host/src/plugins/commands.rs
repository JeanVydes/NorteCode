//! Both legacy and scoped commands resolve the same registered owner and validate arguments.
use super::{CommandExecutionError, CommandName, CommandRegistry, Plugins, Resident};
impl Plugins {
    pub(crate) fn manifests(
        &self,
    ) -> Result<
        std::collections::BTreeMap<String, std::sync::Arc<norte_code_plugin_api::PluginManifest>>,
        String,
    > {
        let mut manifests = std::collections::BTreeMap::new();
        for resident in &self.loaded {
            let declaration = resident.read().manifest();
            if declaration.plugin.as_str() != resident.name()
                || manifests
                    .insert(resident.name().to_owned(), std::sync::Arc::new(declaration))
                    .is_some()
            {
                return Err(format!(
                    "plugin declaration has mismatched or duplicate owner: {}",
                    resident.name()
                ));
            }
        }
        Ok(manifests)
    }

    pub(crate) fn ordered(&self, owners: &[norte_code_wire::PluginId]) -> Self {
        Self {
            loaded: owners
                .iter()
                .filter_map(|id| {
                    self.loaded
                        .iter()
                        .find(|entry| entry.name() == id.as_str())
                        .cloned()
                })
                .collect(),
        }
    }

    pub(crate) fn command_owner(
        &self,
        registry: &CommandRegistry,
        command: &CommandName,
        arguments: &[String],
    ) -> Result<&Resident, CommandExecutionError> {
        let registered = registry
            .get(command)
            .ok_or(CommandExecutionError::UnknownCommand)?;
        let plugin = registered
            .owner_index
            .and_then(|index| self.loaded.get(index))
            .or_else(|| {
                self.loaded
                    .iter()
                    .find(|plugin| plugin.name() == registered.plugin)
            })
            .ok_or(CommandExecutionError::UnknownCommand)?;
        let argument_count = arguments.len();
        if argument_count > registered.spec.arguments.len()
            || registered
                .spec
                .arguments
                .iter()
                .take(argument_count)
                .zip(arguments)
                .any(|(spec, value)| !spec.choices.is_empty() && !spec.choices.contains(value))
            || registered
                .spec
                .arguments
                .iter()
                .skip(argument_count)
                .any(|spec| spec.required)
        {
            return Err(CommandExecutionError::Rejected(
                "arguments do not match the registered command".to_owned(),
            ));
        }
        Ok(plugin)
    }
}
