//! Trusted deployment adapter. The strategy uses only the portable public API.
norte_code_plugin_host::export_plugin!(norte_code_plugin_host::ExtensionPlugin::new(
    &norte_code_extension_context_compaction::ContextCompaction
));
