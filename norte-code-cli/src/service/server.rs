//! One process entry point and runtime, with explicit standalone selection.
use super::{runtime_config, worker_count};
use norte_code_raep::storage::Backend;
use std::{net::SocketAddr, path::PathBuf};

/// Arguments shared by explicit foreground serving and the legacy launcher.
#[derive(clap::Args)]
pub(crate) struct ServeArgs {
    /// Listener address. The managed service alone supports NORTE_CODE_BIND or the default address.
    #[arg(long, value_name = "ADDR")]
    pub(super) bind: Option<SocketAddr>,
    /// Storage kind: sqlite (managed default), jsonl or memory.
    #[arg(long, value_name = "KIND")]
    pub(super) backend: Option<Backend>,
    /// Base directory under which the service's norte-code directory resides.
    #[arg(long, value_name = "DIR")]
    pub(super) data_dir: Option<PathBuf>,
    /// Reopen one isolated root with a private snapshot, or supply a seed with --provision.
    #[arg(long, value_name = "SNAPSHOT", requires_all = ["bind", "backend", "data_dir"])]
    pub(crate) local_raep2: Option<PathBuf>,
    /// Create a fresh isolated root and client.json under an empty private base.
    #[arg(long, requires = "local_raep2")]
    pub(super) provision: bool,
}

/// Use one runtime for the selected server. An unavailable explicit mode
/// is an error, never an invitation to run the managed server instead.
pub(crate) fn serve(args: ServeArgs) -> Result<(), String> {
    let local = args.local_raep2.is_some();
    if args.provision && !local {
        return Err("provision requires an explicit local RAEP 2 seed".into());
    }
    #[cfg(not(all(unix, feature = "local-raep2")))]
    if local {
        return Err("this build does not support the isolated local RAEP 2 host".into());
    }
    let mut builder = tokio::runtime::Builder::new_multi_thread();
    if local {
        builder.worker_threads(2);
    } else {
        init_logging();
        builder.worker_threads(worker_count(&runtime_config().service_lifecycle));
    }
    let runtime = builder
        .enable_all()
        .build()
        .map_err(|_| "could not start the runtime")?;
    #[cfg(all(unix, feature = "local-raep2"))]
    if let Some(path) = &args.local_raep2 {
        return runtime
            .block_on(super::local::run(path, &args))
            .map_err(String::from);
    }
    runtime
        .block_on(norte_code_raep::run_server_at_with_distribution(
            args.bind,
            args.backend.unwrap_or_default(),
            args.data_dir.as_deref(),
            crate::distribution::register,
        ))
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
