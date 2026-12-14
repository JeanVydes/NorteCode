//! Production composition. The journal, session directory, graph and ownership
//! index originate from a single exclusive store, never independently opened.
use super::{
    JOURNAL,
    access::{ExistingSessions, Target},
    compose,
    executions::Readers,
    http,
};
use crate::{HostConfig, runtime::AgentRuntime, shutdown, storage::Storage};
use std::{net::SocketAddr, sync::Arc};
use tokio::net::TcpListener;

pub(crate) async fn serve(
    listener: TcpListener,
    address: SocketAddr,
    runtime: AgentRuntime,
    config: HostConfig,
    storage: Storage,
) -> Result<(), Box<dyn std::error::Error>> {
    let app = managed(address, &runtime, config, storage).await?;
    if let Some(path) = std::env::var_os("NORTE_CODE_READY_FILE") {
        ready(std::path::Path::new(&path), address)?;
    }
    tracing::info!(%address, "RAEP server listening");
    shutdown::serve(listener, app, runtime.service, shutdown::shutdown_signal()).await
}

// Tests supply the listener and every dependency. Do not read the process's
// ready-file setting, publish a server address, or install signal handlers.
#[cfg(test)]
pub(crate) async fn managed_router(
    listener: &TcpListener,
    runtime: &AgentRuntime,
    config: HostConfig,
    storage: Storage,
) -> Result<axum::Router, Box<dyn std::error::Error>> {
    let address = listener.local_addr()?;
    if !address.ip().is_loopback() {
        return Err("test listener must use loopback".into());
    }
    managed(address, runtime, config, storage).await
}

async fn managed(
    address: SocketAddr,
    runtime: &AgentRuntime,
    config: HostConfig,
    storage: Storage,
) -> Result<axum::Router, Box<dyn std::error::Error>> {
    let store = storage
        .sqlite
        .ok_or("missing durable session creation store")?;
    let readers = Readers::default();
    let journal = store
        .open_session_journal_observing_terminals(JOURNAL, readers.observer())
        .await?;
    let config = Arc::new(config);
    let policy = ExistingSessions::new(
        runtime,
        config.clone(),
        storage.uploads,
        Target::Managed(store),
    )?;
    let app = compose(
        runtime,
        policy,
        Some(journal),
        readers,
        #[cfg(test)]
        None,
    )?;
    http::managed(app, address, &config)
}

// Publish by linking a complete sibling, never by opening or replacing the
// destination. An existing name (including a symlink) must fail startup.
fn ready(path: &std::path::Path, address: SocketAddr) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let tmp = path.with_file_name(format!(".norte-ready-{}", uuid::Uuid::new_v4()));
    let mut file = options.open(&tmp)?;
    let result = (|| {
        write!(file, "{address}")?;
        file.sync_all()?;
        std::fs::hard_link(&tmp, path)
    })();
    drop(file);
    std::fs::remove_file(tmp)?;
    result
}
