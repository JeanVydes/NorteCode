//! Service lifecycle: spawn, stop, restart, status, catalog, config.

use std::fs;
use std::io::Write;

use std::thread;
use std::time::{Duration, Instant};

use norte_code_config::cli_runtime::CliRuntimeConfig;

mod config_page;
mod diagnostics;
mod process;
mod server;
mod status;

pub(crate) use config_page::config;
pub(crate) use diagnostics::{doctor, logs};
use process::worker_count;
#[cfg(test)]
use process::{cmdline_is_service, process_state_is_alive, worker_count_from};
use process::{
    find_service_pid, logfile_path, pid_alive, pidfile_path, pidfile_service_pid, read_pidfile,
    recent_log, spawn_daemon, state_dir, stop_service_process,
};
pub(crate) use server::{ServeArgs, serve};
pub(crate) use status::status;

#[cfg(test)]
#[path = "../tests/unit/local_serve.rs"]
mod serve_args;

#[cfg(test)]
#[path = "../tests/unit/service.rs"]
mod tests;

use crate::output;

fn runtime_config() -> CliRuntimeConfig {
    let fallback = CliRuntimeConfig::default();
    let Some(path) = norte_code_config::user_cli_path() else {
        return fallback;
    };
    let Ok(raw) = fs::read_to_string(&path) else {
        return fallback;
    };
    let config = match serde_json::from_str::<CliRuntimeConfig>(&raw) {
        Ok(config) => config,
        Err(error) => {
            eprintln!(
                "  warning: could not parse client runtime config at {}: {error}; using defaults",
                path.display()
            );
            return fallback;
        }
    };
    if let Err(error) = config.validate() {
        eprintln!(
            "  warning: invalid client runtime config at {}: {error}; using defaults",
            path.display()
        );
        return fallback;
    }
    config
}

/// Read only the user's file. Display-only callers tolerate absent or unreadable settings.
pub(crate) fn user_cli_text() -> String {
    norte_code_config::user_cli_path()
        .and_then(|path| fs::read_to_string(path).ok())
        .unwrap_or_default()
}

pub(crate) fn user_settings(text: &str) -> serde_json::Value {
    serde_json::from_str(text).unwrap_or_default()
}

pub(crate) fn service_url() -> String {
    user_settings(&user_cli_text())
        .get("service_url")
        .and_then(|v| v.as_str())
        .unwrap_or("http://127.0.0.1:8787")
        .to_owned()
}

pub(crate) fn probe(url: &str) -> bool {
    let Ok(endpoint) = crate::connection::endpoint() else {
        return false;
    };
    if url != service_url() {
        return false;
    }
    probe_endpoint(endpoint)
}

fn probe_endpoint(endpoint: raep_net::Endpoint) -> bool {
    let Ok(endpoint) = endpoint.with_limits(raep_net::Limits {
        connect_timeout: Duration::from_secs(3),
        io_timeout: Duration::from_secs(5),
        ..Default::default()
    }) else {
        return false;
    };
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return false;
    };
    runtime.block_on(async {
        tokio::time::timeout(
            Duration::from_secs(5),
            norte_code_client::prompt::discover(
                &endpoint,
                norte_code_client::prompt::Binding::HttpSse,
            ),
        )
        .await
        .is_ok_and(|result| result.is_ok())
    })
}

// A failed authenticated probe is not authority to spawn another process.
// The lifecycle setting belongs to the user, never the workspace.
fn local_settings(config: &norte_code_config::CliConfig) -> Result<(), &'static str> {
    if config.service_type != norte_code_config::ServiceType::Local {
        return Err("a remote service cannot be managed by this CLI");
    }
    Ok(())
}

fn launch_endpoint(
    config: &norte_code_config::CliConfig,
) -> Result<raep_net::Endpoint, &'static str> {
    local_settings(config)?;
    crate::connection::endpoint_for(config)
}

pub(crate) fn up() -> Result<(), String> {
    let config = crate::connection::settings()?;
    let endpoint = launch_endpoint(&config)?;
    let lifecycle = &runtime_config().service_lifecycle;
    if cfg!(debug_assertions) {
        println!(
            "  warning: using a debug binary; build with `cargo build --release -p norte-code-cli` for lower memory use"
        );
    }
    let url = config.service_url;
    if probe_endpoint(endpoint.clone()) {
        println!(
            "  {} service already running at {}",
            output::ok("✓"),
            output::bold(&url)
        );
        return Ok(());
    }
    if pidfile_service_pid().is_some() {
        return Err("managed service already exists but authenticated discovery failed; check credentials and service status".into());
    }
    let log = logfile_path();
    let pid = spawn_daemon().map_err(|e| format!("{e}; check {}", log.display()))?;
    let _ = fs::write(pidfile_path(), pid.to_string());

    // Animated wait for readiness.
    let mut frames = output::spinner_frames().iter().copied().cycle();
    let start = Instant::now();
    let timeout = Duration::from_millis(lifecycle.startup_wait_ms);
    let poll_interval = Duration::from_millis(lifecycle.startup_poll_ms);
    let mut ready = false;
    let mut child_exited = false;
    while start.elapsed() < timeout {
        print!(
            "\r  {} starting norte-code service … {}",
            frames.next().unwrap_or(' '),
            output::dim(&format!("{}s", start.elapsed().as_secs()))
        );
        let _ = std::io::stdout().flush();
        if probe_endpoint(endpoint.clone()) {
            ready = true;
            break;
        }
        if !pid_alive(pid as i32) {
            child_exited = true;
            break;
        }
        thread::sleep(poll_interval);
    }
    // Clear the spinner line.
    print!("\r\x1b[2K");
    let _ = std::io::stdout().flush();

    if !ready {
        stop_service_process(pid as i32, lifecycle);
        if read_pidfile() == Some(pid as i32) {
            let _ = fs::remove_file(pidfile_path());
        }
        let detail = recent_log(&log, 20);
        let reason = if child_exited {
            "server process exited before becoming ready".to_owned()
        } else {
            format!(
                "server did not become ready within {}ms",
                timeout.as_millis()
            )
        };
        return Err(if detail.is_empty() {
            format!("{reason}; check {}", log.display())
        } else {
            format!("{reason}; recent log from {}:\n{detail}", log.display())
        });
    }
    println!(
        "  {} service up — {} (pid {})",
        output::ok("✓"),
        output::bold(&url),
        pid
    );
    println!("  {} log: {}", output::muted("→"), log.display());
    Ok(())
}

pub(crate) fn restart() -> Result<(), String> {
    // Validate the replacement endpoint before disturbing a live process.
    launch_endpoint(&crate::connection::settings()?)?;
    restart_local(&service_url(), down, probe, up)
}

fn restart_local(
    url: &str,
    stop: impl FnOnce() -> Result<(), String>,
    is_running: impl FnOnce(&str) -> bool,
    start: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    stop()?;
    if is_running(url) {
        return Err(format!(
            "service at {url} is still running; cannot start a service for this workspace"
        ));
    }
    start()
}

pub(crate) fn down() -> Result<(), String> {
    local_settings(&crate::connection::settings()?)?;
    let lifecycle = &runtime_config().service_lifecycle;
    let url = service_url();
    let pid = pidfile_service_pid().or_else(find_service_pid);
    if !probe(&url) && pid.is_none() {
        println!("  {} service is not running", output::muted("○"));
        let _ = fs::remove_file(pidfile_path());
        return Ok(());
    }
    let Some(pid) = pid else {
        return Err("service is up but no PID could be found — kill it manually".to_owned());
    };

    stop_service_process(pid, lifecycle);
    let _ = fs::remove_file(pidfile_path());
    println!("  {} service down", output::ok("✓"));
    Ok(())
}
