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
    database: Option<std::path::PathBuf>,
    data_dir: Option<std::path::PathBuf>,
) -> Result<(), String> {
    let (database, data_dir) = data_location(database, data_dir);
    init_logging();
    let lifecycle = &runtime_config().service_lifecycle;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(worker_count(lifecycle))
        .enable_all()
        .build()
        .map_err(|e| format!("could not start the runtime: {e}"))?;
    runtime
        .block_on(async {
            norte_code_raep::run_server_at_with_data(bind, database.as_deref(), data_dir.as_deref())
                .await
        })
        .map_err(|e| format!("{e}"))
}

/// Points the service at the chosen database.
///
/// The path is passed on to the RAEP server rather than set as a variable:
/// the binary forbids `unsafe`, and changing the environment is unsafe on this
/// edition because another thread could be reading it. `--database` wins over
/// `--data-dir`, since a file is more specific than the directory around it.
fn data_location(
    database: Option<std::path::PathBuf>,
    data_dir: Option<std::path::PathBuf>,
) -> (Option<std::path::PathBuf>, Option<std::path::PathBuf>) {
    match database {
        Some(path) => (Some(path), None),
        None => (None, data_dir),
    }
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
