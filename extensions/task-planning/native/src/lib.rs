//! Trusted, same-build native adapter. All checklist behavior lives in the portable crate.
use norte_code_extension_task_planning::TaskPlanning;
use norte_code_plugin_host::{ExtensionPlugin, export_plugin};

export_plugin!(ExtensionPlugin::new(TaskPlanning));
