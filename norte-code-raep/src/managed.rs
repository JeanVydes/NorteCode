use crate::{
    HostConfig, build_runtime, host, load_catalog, load_plugins_for_host, runtime, runtime_parts,
    storage,
};
use norte_code_agent::ModelFactory;
use norte_code_config::{
    ServiceConfig, ensure_user_service_config, project_config_path, user_config_path,
};
use norte_code_core::catalog::ensure_catalog_files;
use norte_code_plugin_host::{BundledInventory, PluginPublication, plugins::Plugins};
use norte_code_wire::catalog::{Models, Providers};
use std::sync::Arc;

pub(super) async fn prepare_host_with(
    backend: storage::Backend,
    factory: Arc<dyn ModelFactory>,
    data_dir: Option<&std::path::Path>,
    register: fn(&mut Plugins) -> BundledInventory,
) -> Result<(runtime::AgentRuntime, HostConfig, storage::Storage), Box<dyn std::error::Error>> {
    if backend != storage::Backend::Sqlite {
        return Err(
            "the daemon requires atomic session ownership and a durable SQLite journal".into(),
        );
    }
    let principals = runtime_parts::auth_principals()?;
    let workspace = std::env::current_dir()?.canonicalize()?;
    tracing::info!(workspace = %workspace.display(), "starting RAEP service");
    let project = project_config_path(&workspace);
    ensure_user_service_config()?;
    let mut service_config = ServiceConfig::load(user_config_path().as_deref(), Some(&project))?;
    service_config.agents = runtime_parts::install_file_key_store(service_config.agents);
    let agent = service_config.default_agent()?;
    let agent_id = agent.id.clone();
    let raep_limits = service_config.raep_limits;
    tracing::info!(
        default_agent = %agent_id,
        agents = service_config.agents.len(),
        "service configuration loaded"
    );
    let (publication, plugin_host) =
        load_plugins_for_host(register, &service_config.plugin_composition)?;
    let PluginPublication {
        tools: plugin_tools,
        catalogue: offered,
        ..
    } = publication;
    let created = ensure_catalog_files()?;
    if created.providers || created.models {
        eprintln!(
            "created the default server catalogue; edit providers.json and models.json if needed"
        );
    }
    let catalog = load_catalog().map_err(|error| {
        tracing::error!(%error, "provider catalogue could not be loaded");
        error
    })?;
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
    let startup_recipes =
        (!service_config.fixed_recipes.is_empty()).then(|| service_config.clone());
    let agent_count = service_config.agents.len();
    let mut runtime = build_runtime(runtime_parts::RuntimeParts {
        workspace,
        default_agent: agent,
        factory,
        profiles: service_config.agents,
        tool_policy: service_config.tool_policy,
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
    let mut host_config = HostConfig::from_limits(agent_id, &raep_limits);
    host_config.auth_principals = principals;
    host_config.allowed_origins = runtime_parts::allowed_origins();
    let service = &runtime.service;
    service.configure_job_limits(
        host_config.max_concurrent_jobs,
        host_config.job_output_retention_s,
    );
    service.configure_subagent_limit(host_config.max_concurrent_subagents_global);
    host::bind_plugins(service, plugin_host.clone())?;
    runtime.reads = plugin_host.public_state_reads().into();
    if let Some(config) = startup_recipes {
        service.publish_startup_recipe_config(config)?;
    }
    Ok((runtime, host_config, storage))
}
