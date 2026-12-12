//! Dry-run a declared candidate; do not inspect libraries, grant access or contact the service.
use norte_code_config::{
    ServiceConfig, project_config_path, read_plugin_manifest, user_config_path,
};
use norte_code_wire::plugin_manifest::{MAX_PLUGIN_MANIFESTS, resolve};
use std::path::PathBuf;

pub(super) fn run(files: &[PathBuf], agent: Option<&str>) -> Result<(), String> {
    let root = std::env::current_dir().map_err(|e| e.to_string())?;
    let user = user_config_path().ok_or("could not resolve user service.json")?;
    let service = ServiceConfig::check_sources(Some(&user), Some(&project_config_path(&root)))
        .map_err(|e| e.to_string())?;
    let agent = agent.unwrap_or(&service.default_agent);
    let profile = service
        .agents
        .iter()
        .find(|a| a.id == agent)
        .ok_or("no configured agent with this ID")?;
    if files.len() > MAX_PLUGIN_MANIFESTS {
        return Err("too many candidate manifest files".into());
    }
    let manifests = files
        .iter()
        .map(|p| read_plugin_manifest(p).map_err(|e| format!("{}: {e}", p.display())))
        .collect::<Result<Vec<_>, _>>()?;
    let graph = resolve(&manifests, &service.plugin_composition).map_err(|e| e.to_string())?;
    println!("Candidate order for profile {agent} (no plugin loaded; not an invocation grant):");
    for (i, id) in graph.order.iter().enumerate() {
        let manifest = manifests
            .iter()
            .find(|m| &m.plugin == id)
            .ok_or("unresolved manifest owner")?;
        let allowed: Vec<_> = manifest
            .capabilities
            .iter()
            .filter(|&&c| norte_code_config::allows_capability(&profile.plugins, id, c))
            .collect();
        let denied: Vec<_> = manifest
            .capabilities
            .iter()
            .filter(|&&c| !norte_code_config::allows_capability(&profile.plugins, id, c))
            .collect();
        println!(
            "  {}. {id}: profile allows {}; not granted {}",
            i.saturating_add(1),
            serde_json::to_string(&allowed).map_err(|e| e.to_string())?,
            serde_json::to_string(&denied).map_err(|e| e.to_string())?
        );
    }
    for (key, id) in graph.strategies {
        println!("  strategy {key}: {id}");
    }
    Ok(())
}
