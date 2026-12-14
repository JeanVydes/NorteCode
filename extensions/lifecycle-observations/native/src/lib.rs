//! Same-build native package for public lifecycle metrics.
norte_code_plugin_host::export_plugin!(norte_code_plugin_host::ExtensionPlugin::new(
    &norte_code_extension_lifecycle_observations::LifecycleObservations
));
