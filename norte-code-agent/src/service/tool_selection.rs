//! Freezes the tool policy of a configuration into a session.
pub(super) use norte_code_core::tool_selection::ToolSelection;

pub(super) fn configured(config: &norte_code_config::ToolsConfig) -> ToolSelection {
    let mut selection = ToolSelection::default();
    selection.restrict(&config.enabled, &config.disabled);
    selection
}
