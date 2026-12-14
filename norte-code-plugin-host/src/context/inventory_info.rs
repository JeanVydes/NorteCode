//! Public inventory of installed and packaged plugin contributions.
use super::PluginHostAdapter;

impl PluginHostAdapter {
    /// Disk installation/physical residency and *currently available* artifacts.
    #[must_use]
    pub fn plugin_info(&self) -> Vec<norte_code_wire::PluginInfo> {
        let mut rows = crate::plugin_info();
        let Some(registry) = self.registry.get() else {
            return rows;
        };
        let active = registry.current();
        rows.extend(registry.bundles.available.iter().map(|id| {
            let name = id.as_str().to_owned();
            let enabled = active.permits.contains_key(&name);
            norte_code_wire::PluginInfo {
                name,
                enabled,
                loaded: enabled,
                load_error: None,
                source: None,
                package: None,
                tools: Vec::new(),
                commands: Vec::new(),
                widgets: Vec::new(),
            }
        }));
        let widgets = &active.widgets;
        for row in &mut rows {
            let owner = registry
                .inventory
                .libraries
                .iter()
                .find(|(_, l)| {
                    std::path::Path::new(&l.file)
                        .file_stem()
                        .and_then(|f| f.to_str())
                        == Some(&row.name)
                })
                .map(|(n, _)| n.as_str())
                .or_else(|| {
                    registry
                        .bundles
                        .available
                        .get(&norte_code_wire::PluginId::new(&row.name))
                        .map(norte_code_wire::PluginId::as_str)
                });
            row.tools.clear();
            row.widgets.clear();
            row.commands.clear();
            if let Some(owner) = owner.filter(|n| active.permits.contains_key(*n)) {
                row.tools = active
                    .publication
                    .tools
                    .origins
                    .iter()
                    .filter(|(_, o)| o.as_str() == owner)
                    .map(|(n, _)| n.clone())
                    .chain(
                        active
                            .publication
                            .scoped_tools
                            .iter()
                            .filter(|offer| offer.manifest.plugin.as_str() == owner)
                            .map(|offer| offer.tool.name.as_str().to_owned()),
                    )
                    .collect();
                row.widgets = widgets
                    .iter()
                    .filter(|w| w.key.plugin == owner)
                    .cloned()
                    .collect();
                row.commands = active
                    .commands
                    .commands()
                    .filter(|c| c.plugin == owner)
                    .map(crate::offerings::command_info)
                    .collect();
            } else if row.enabled && row.load_error.is_none() {
                row.load_error = Some("restart required to load this native plugin".to_owned());
            }
        }
        rows
    }
}
