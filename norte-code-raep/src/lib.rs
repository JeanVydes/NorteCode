//! Single RAEP 2 composition for the configured Norte Code runtime.
//! Service owns execution; the upstream protocol server owns both network carriers.
#![forbid(unsafe_code)]

pub mod bundle;
mod host;
mod local;
mod managed;
pub mod runtime;
mod runtime_parts;
mod shutdown;
pub mod storage;
pub use host::HostConfig;

#[cfg(test)]
#[path = "../tests/raep_interop/mod.rs"]
mod raep_interop;

use std::{collections::BTreeMap, net::SocketAddr, sync::Arc};

use norte_code_agent::{DEFAULT_SYSTEM_PROMPT, ModelFactory, ModelSpec, Service, VendorModels};
use norte_code_config::Agent;
use norte_code_core::catalog::{Catalog, models_path, providers_path};
use norte_code_plugin_host::plugins::Plugins;
use norte_code_plugin_host::{BundledInventory, PluginPublication};
use norte_code_plugin_host::{PluginHostAdapter, load_plugins};

/// Builds the one runtime a host serves, from the configured agent profiles.
///
/// The default profile is the service's own configuration and its model is
/// what a new session opens on; every profile is registered so a session can
/// name it. One service serves them all: sessions, turns and jobs are shared,
/// and a profile is only the configuration a session runs under.
async fn build_runtime(
    parts: runtime_parts::RuntimeParts<'_>,
) -> Result<crate::runtime::AgentRuntime, Box<dyn std::error::Error>> {
    let runtime_parts::RuntimeParts {
        workspace,
        default_agent,
        factory,
        profiles: agents,
        tool_policy,
        catalog,
        store: session_store,
        blobs,
        directory,
        plugin_catalogue,
        plugin_tools,
        max_queued_inputs,
    } = parts;
    let file_catalog = Arc::clone(&catalog);
    let mut effective = catalog.as_ref().clone();
    for skipped in effective.extend(
        plugin_catalogue.providers.providers.clone(),
        plugin_catalogue.models.models.clone(),
    ) {
        eprintln!("warning: {skipped}");
    }
    let catalog = Arc::new(effective);
    let default_spec = match (
        default_agent.default_provider.as_deref(),
        default_agent.default_model.as_deref(),
    ) {
        (Some(provider), Some(model)) => {
            match ModelSpec::from_catalog(&default_agent, &catalog, provider, model, None) {
                Ok(spec) => Some(spec),
                // A configured default that the catalogue no longer carries must
                // not abort startup; config reload already treats it as a warning.
                Err(error) => {
                    eprintln!(
                        "norte-code: default provider/model not in catalogue for agent `{}`: {error}",
                        default_agent.id
                    );
                    None
                }
            }
        }
        (None, None) => None,
        _ => {
            return Err(format!(
                "agent `{}` must set both default_provider and default_model",
                default_agent.id
            )
            .into());
        }
    };
    let profiles: BTreeMap<String, Agent> = agents
        .into_iter()
        .map(|agent| (agent.id.clone(), agent))
        .collect();
    let default = default_agent.id.clone();
    let service = Arc::new(
        Box::pin(Service::with_workspace_directory(
            (default_agent, profiles, tool_policy),
            Arc::clone(&catalog),
            default_spec,
            factory,
            session_store,
            blobs,
            directory,
            DEFAULT_SYSTEM_PROMPT,
            workspace,
        ))
        .await?,
    );
    service.initialize_plugin_resources(
        file_catalog,
        plugin_tools.functions.clone(),
        plugin_tools.origins.clone(),
        plugin_catalogue.providers.clone(),
        plugin_catalogue.models.clone(),
    )?;
    service.install_subagent_runner();
    if max_queued_inputs > 0 {
        service.configure_input_limit(max_queued_inputs);
    }
    Ok(crate::runtime::AgentRuntime::from_service(
        service, default,
    )?)
}

fn load_catalog() -> Result<Catalog, Box<dyn std::error::Error>> {
    Ok(Catalog::for_startup(&providers_path()?, &models_path()?)?)
}

fn load_plugins_for_host(
    register: fn(&mut Plugins) -> BundledInventory,
    policy: &norte_code_wire::plugin_manifest::CompositionPolicy,
) -> Result<(PluginPublication, Arc<PluginHostAdapter>), String> {
    let host = PluginHostAdapter::new();
    let mut plugins = Plugins::new();
    let bundled = register(&mut plugins);
    load_plugins(&mut plugins, |name| host.context(name));
    tracing::info!(plugins=?plugins.names(),"plugin loading complete");
    let widgets = plugins.widget_registrations();
    host.try_install_distribution(
        Arc::new(plugins),
        &widgets,
        policy,
        &bundled,
        policy.bundled.as_ref(),
    )?;
    Ok((host.initial_publication(), host))
}

/// Runs the server with the configured bind address.
///
/// # Errors
///
/// Returns an error when the server cannot start.
pub async fn run_server() -> Result<(), Box<dyn std::error::Error>> {
    run_server_at(None).await
}

/// Runs the RAEP server on `bind`, or on `NORTE_CODE_BIND`, or on the default.
///
/// # Errors
///
/// Returns an error when the address does not parse or cannot be bound.
pub async fn run_server_at(
    bind: Option<std::net::SocketAddr>,
) -> Result<(), Box<dyn std::error::Error>> {
    run_server_at_with_data(bind, storage::Backend::default(), None).await
}

/// Runs the server with the chosen storage adapter and optional data directory.
/// # Errors
///
/// Returns an error when the store cannot be opened, the router cannot be
/// built, or the address cannot be bound.
pub async fn run_server_at_with_data(
    bind: Option<std::net::SocketAddr>,
    backend: storage::Backend,
    data_dir: Option<&std::path::Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    run_server_with_factory(bind, backend, data_dir, Arc::new(VendorModels)).await
}

/// Runs the server with packaged extensions supplied by the executable.
/// # Errors
/// Returns the usual startup errors or an invalid distribution configuration.
pub async fn run_server_at_with_distribution(
    bind: Option<SocketAddr>,
    backend: storage::Backend,
    data_dir: Option<&std::path::Path>,
    register: fn(&mut Plugins) -> BundledInventory,
) -> Result<(), Box<dyn std::error::Error>> {
    serve_with_distribution(bind, backend, data_dir, Arc::new(VendorModels), register).await
}

/// Runs the same server with a host-supplied model factory (including observability).
///
/// # Errors
///
/// Returns startup, serving or storage errors just as [`run_server_at_with_data`] does.
pub async fn run_server_with_factory(
    bind: Option<SocketAddr>,
    backend: storage::Backend,
    data_dir: Option<&std::path::Path>,
    factory: Arc<dyn ModelFactory>,
) -> Result<(), Box<dyn std::error::Error>> {
    serve_with_distribution(bind, backend, data_dir, factory, |_| {
        BundledInventory::default()
    })
    .await
}

async fn serve_with_distribution(
    bind: Option<SocketAddr>,
    backend: storage::Backend,
    data_dir: Option<&std::path::Path>,
    factory: Arc<dyn ModelFactory>,
    register: fn(&mut Plugins) -> BundledInventory,
) -> Result<(), Box<dyn std::error::Error>> {
    let bind = match bind {
        Some(bind) => bind,
        None => std::env::var("NORTE_CODE_BIND")
            .unwrap_or_else(|_| "127.0.0.1:8787".to_owned())
            .parse::<SocketAddr>()?,
    };
    let listener = tokio::net::TcpListener::bind(bind).await?;
    let address = listener.local_addr()?;
    let (runtime, config, storage) =
        managed::prepare_host_with(backend, factory, data_dir, register).await?;
    let service = runtime.service.clone();
    let result = local::serve(listener, address, runtime, config, storage).await;
    if result.is_err() {
        service.shutdown().await?;
    }
    result
}
