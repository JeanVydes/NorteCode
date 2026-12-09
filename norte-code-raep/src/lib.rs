//! RAEP server integration for Norte Code.
//!
//! This crate is the server-side migration boundary. It owns no model,
//! tool, session or persistence policy: those remain in
//! [`norte_code_agent::Service`]. It translates RAEP frames into the existing
//! Norte Code service protocol and translates service events back into RAEP
//! envelopes for any client transport.

#![forbid(unsafe_code)]

pub mod bundle;
mod host;
mod http;
mod payloads;
mod query;
pub mod runtime;
mod runtime_parts;

pub use host::stores::{ArtifactStore, BlobArtifactStore};
pub use host::{HostConfig, HostError, NorteCodeRaepHost};
pub use http::router;
pub mod storage;

/// Extensions owned by the `NorteCode` server.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NorteCodeExtension {
    /// Carries a complete `NorteCode` [`norte_code_wire::ClientRequest`].
    Command,
    /// Carries service telemetry.
    Telemetry,
    /// Carries service tool and rule state.
    ToolList,
    /// Carries plugin lifecycle data.
    Plugin,
}

impl NorteCodeExtension {
    /// Returns the namespaced wire name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Command => "norte_code.command",
            Self::Telemetry => "norte_code.telemetry",
            Self::ToolList => "norte_code.tool_list",
            Self::Plugin => "norte_code.plugin",
        }
    }
}

use std::{
    collections::{BTreeMap, HashMap},
    net::SocketAddr,
    sync::Arc,
};

use norte_code_agent::{DEFAULT_SYSTEM_PROMPT, ModelSpec, Service, VendorModels};
use norte_code_config::{
    Agent, ServiceConfig, ensure_user_service_config, project_config_path, user_config_path,
};
use norte_code_core::catalog::{Catalog, CatalogError, ensure_catalog_files, load_catalog_files};
use norte_code_plugin_host::plugins::{Catalogue, Plugins};
use norte_code_plugin_host::{PluginHostAdapter, load_plugins};
use norte_code_plugin_host::{PluginTools, capture};

/// Wires the 0600 `secrets.json` into every agent's config so a key the
/// client writes there is usable on the host.
fn install_file_key_store(agents: Vec<Agent>) -> Vec<Agent> {
    agents
        .into_iter()
        .map(|mut agent| {
            agent.keys = Some(std::sync::Arc::new(norte_code_config::keys::FileKeyStore));
            agent
        })
        .collect()
}
use norte_code_wire::catalog::{Models, Providers};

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
        default_agent,
        profiles: agents,
        catalog,
        store: session_store,
        blobs,
        directory,
        plugin_catalogue,
        plugin_tools,
        max_queued_inputs,
    } = parts;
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
        .iter()
        .cloned()
        .map(|agent| (agent.id.clone(), agent))
        .collect();
    let default = default_agent.id.clone();
    let service = Arc::new(
        Service::with_directory(
            default_agent,
            Arc::clone(&catalog),
            default_spec,
            Arc::new(VendorModels),
            session_store,
            blobs,
            directory,
            DEFAULT_SYSTEM_PROMPT,
        )
        .await?,
    )
    .with_agent_profiles(profiles.clone());
    service.set_plugin_catalogue(
        plugin_catalogue.providers.clone(),
        plugin_catalogue.models.clone(),
    );
    service.set_plugin_tools(plugin_tools.functions.clone());
    service.set_plugin_tool_origins(plugin_tools.origins.clone());
    service.install_subagent_runner();
    if max_queued_inputs > 0 {
        service.configure_input_limit(max_queued_inputs);
    }
    Ok(crate::runtime::AgentRuntime::new(
        service, profiles, default,
    )?)
}

fn load_catalog(offered: Catalogue) -> Result<Catalog, Box<dyn std::error::Error>> {
    match load_catalog_files() {
        Ok(catalog) => Ok(catalog),
        Err(_error) if !offered.providers.is_empty() && !offered.models.is_empty() => {
            Ok(Catalog::new(
                Providers {
                    providers: offered.providers,
                },
                Models {
                    models: offered.models,
                },
            )?)
        }
        Err(CatalogError::NoProviders { .. } | CatalogError::NoModels { .. })
            if offered.providers.is_empty() && offered.models.is_empty() =>
        {
            eprintln!("catalogue is empty; install a catalogue plugin before starting a session");
            Ok(Catalog::default())
        }
        Err(error) => Err(error.into()),
    }
}

fn load_plugins_for_host() -> (Arc<Plugins>, PluginTools, Arc<PluginHostAdapter>) {
    let plugin_host = PluginHostAdapter::new();
    let mut plugins = Plugins::new();
    load_plugins(&mut plugins, |name| plugin_host.context(name));
    let plugins = Arc::new(plugins);
    let widgets = plugins.widget_registrations();
    plugin_host.install_plugins(Arc::clone(&plugins), &widgets);
    let plugin_tools = capture(&plugins, widgets);
    (plugins, plugin_tools, plugin_host)
}

fn allowed_origins() -> Vec<String> {
    std::env::var("NORTE_CODE_ALLOWED_ORIGINS").map_or_else(
        |_| HostConfig::default().allowed_origins,
        |origins| {
            origins
                .split(',')
                .map(str::trim)
                .filter(|origin| !origin.is_empty())
                .map(str::to_owned)
                .collect()
        },
    )
}

/// Runs the RAEP server process until it is asked to stop.
///
/// The address is the one [`run_server_at`] gets, from `--bind` or the
/// environment.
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

/// Runs the server, storing its state where the caller says.
///
/// `backend` picks the adapter (memory, SQLite or JSON Lines) and `data_dir`
/// the directory a durable one writes to. `data_dir` is only used when set, so
/// a caller that passes nothing gets the configured location.
///
/// # Errors
///
/// Returns an error when the store cannot be opened, the router cannot be
/// built, or the address cannot be bound.
pub async fn run_server_at_with_data(
    bind: Option<std::net::SocketAddr>,
    backend: storage::Backend,
    data_dir: Option<&std::path::Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    let app = prepare_router_with(backend, data_dir).await?;
    let bind = match bind {
        Some(bind) => bind,
        None => std::env::var("NORTE_CODE_BIND")
            .unwrap_or_else(|_| "127.0.0.1:8787".to_owned())
            .parse::<SocketAddr>()?,
    };
    let listener = tokio::net::TcpListener::bind(bind).await?;
    let actual_bind = listener.local_addr()?;
    if let Some(path) = std::env::var_os("NORTE_CODE_READY_FILE") {
        std::fs::write(&path, actual_bind.to_string())?;
    }
    tracing::info!(address = %actual_bind, "RAEP server listening");
    let served = axum::serve(listener, app).with_graceful_shutdown(shutdown_signal());
    served.await?;
    Ok(())
}
async fn prepare_router_with(
    backend: storage::Backend,
    data_dir: Option<&std::path::Path>,
) -> Result<axum::Router, Box<dyn std::error::Error>> {
    let workspace = std::env::current_dir()?;
    tracing::info!(workspace = %workspace.display(), "starting RAEP service");
    let project = project_config_path(&workspace);
    ensure_user_service_config()?;
    let service_config = ServiceConfig::load(user_config_path().as_deref(), Some(&project))?;
    let agent = service_config.default_agent()?;
    let agent_id = agent.id.clone();
    let raep_limits = service_config.raep_limits;
    tracing::info!(
        default_agent = %agent_id,
        agents = service_config.agents.len(),
        "service configuration loaded"
    );
    let (plugins, plugin_tools, plugin_host) = load_plugins_for_host();
    tracing::info!(plugins = ?plugins.names(), "plugin loading complete");
    let offered = plugins.catalogue();
    let created = ensure_catalog_files()?;
    if created.providers || created.models {
        eprintln!(
            "created the default server catalogue; edit providers.json and models.json if needed"
        );
    }
    let mut catalog = load_catalog(offered.clone()).map_err(|error| {
        tracing::error!(%error, "provider catalogue could not be loaded");
        error
    })?;
    for skipped in catalog.extend(offered.providers.clone(), offered.models.clone()) {
        eprintln!("warning: {skipped}");
    }
    tracing::info!(
        providers = catalog.providers().len(),
        models = catalog.all_models().len(),
        "provider catalogue loaded"
    );
    let catalog = Arc::new(catalog);
    let storage = storage::open(backend, data_dir).await?;
    let session_store = Arc::clone(&storage.store);
    let blobs = Arc::clone(&storage.blobs);
    let directory = Arc::clone(&storage.directory);
    let plugin_catalogue = runtime_parts::PluginCatalogue {
        providers: Providers {
            providers: offered.providers.clone(),
        },
        models: Models {
            models: offered.models.clone(),
        },
    };
    let agent_count = service_config.agents.len();
    let runtime = build_runtime(runtime_parts::RuntimeParts {
        default_agent: agent,
        profiles: install_file_key_store(service_config.agents),
        catalog,
        store: session_store,
        blobs: Arc::clone(&blobs),
        directory,
        plugin_catalogue: &plugin_catalogue,
        plugin_tools: &plugin_tools,
        max_queued_inputs: raep_limits.max_queued_inputs,
    })
    .await?;
    tracing::info!(agents = agent_count, "agent runtime initialized");
    let auth_principals = std::env::var("NORTE_CODE_AUTH_USERS")
        .ok()
        .map(|users| {
            users
                .split(',')
                .filter_map(|entry| {
                    let (token, principal) = entry.split_once('=')?;
                    if token.is_empty() || principal.is_empty() {
                        None
                    } else {
                        Some((token.to_owned(), principal.to_owned()))
                    }
                })
                .collect::<HashMap<_, _>>()
        })
        .unwrap_or_default();
    let mut host_config = HostConfig::from_limits(agent_id, &raep_limits);
    host_config.auth_token = std::env::var("NORTE_CODE_AUTH_TOKEN").ok();
    host_config.auth_principals = auth_principals;
    host_config.allowed_origins = allowed_origins();
    let upload_index = Arc::clone(&storage.uploads);
    let session_owners = upload_index.session_owners().await?;
    let artifact_store = Arc::new(BlobArtifactStore::new(blobs));
    let host = Arc::new(
        NorteCodeRaepHost::new(runtime, host_config, storage.replay)?
            .with_plugin_host(plugin_host)
            .with_artifact_store(artifact_store)
            .with_upload_index(upload_index),
    );
    host.bind_plugin_steering();
    host.restore_session_owners(session_owners).await;
    // The service's delegation events are emitted on their own broadcast;
    // this drain is what turns them into the standard RAEP frames on the
    // parent's stream (RFC 8.2.10).
    host.spawn_delegation_drain()?;
    Ok(router(host))
}

/// Stops the server when the process is asked to stop.
///
/// The terminal asks with `Ctrl+C` and `kill` asks with `SIGTERM`, and both
/// are handled here. Handling them matters for a server that was started in
/// the background: the shell leaves `SIGINT` ignored in a background job, so
/// without a handler of its own the server would ignore the signal that
/// usually stops it.
async fn shutdown_signal() {
    let interrupt = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            eprintln!("norte-code: could not listen for Ctrl+C: {error}");
        }
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(error) => {
                eprintln!("norte-code: could not listen for SIGTERM: {error}");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = interrupt => {}
        () = terminate => {}
    }
    eprintln!("norte-code: shutting down");
}
