use super::{runtime_config, worker_count};

/// Runs the RAEP server in this process. Used by the `service serve`
/// subcommand — the daemon is launched by `service up` as a fresh
/// session via this path.
///
/// # Errors
///
/// Returns an error when the server cannot bind or start.
pub fn serve(
    bind: Option<std::net::SocketAddr>,
    backend: norte_code_raep::storage::Backend,
    data_dir: Option<std::path::PathBuf>,
) -> Result<(), String> {
    init_logging();
    let lifecycle = &runtime_config().service_lifecycle;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(worker_count(lifecycle))
        .enable_all()
        .build()
        .map_err(|e| format!("could not start the runtime: {e}"))?;
    runtime
        .block_on(async {
            norte_code_raep::run_server_at_with_distribution(
                bind,
                backend,
                data_dir.as_deref(),
                crate::distribution::register,
            )
            .await
        })
        .map_err(|e| format!("{e}"))
}

fn init_logging() {
    use tracing_subscriber::EnvFilter;

    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,norte_code_agent=debug,norte_code_raep=debug"));
    if let Err(error) = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(true)
        .with_thread_ids(true)
        .try_init()
    {
        eprintln!("warning: could not initialize service logging: {error}");
    }
}
