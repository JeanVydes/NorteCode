//! Service lifecycle: spawn, stop, restart, status, catalog, config.

use std::fs;
use std::io::Write;
use std::net::TcpStream;
use std::thread;
use std::time::{Duration, Instant};

use norte_code_config::cli_runtime::CliRuntimeConfig;

mod config_page;
mod diagnostics;
#[cfg(all(unix, feature = "local-raep2"))]
mod local;
#[cfg(all(unix, feature = "local-raep2"))]
pub(crate) use local::client::local_prompt;
#[cfg(not(all(unix, feature = "local-raep2")))]
pub(crate) fn local_prompt(_: &std::path::Path) -> Result<(), String> {
    Err("this build does not support the isolated local RAEP 2 prompt".into())
}

mod process;
mod server;
mod status;
mod tui;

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
pub use tui::prepare_for_tui;
#[cfg(test)]
use tui::restart_local;
pub(crate) use tui::stop_after_tui;

#[cfg(test)]
#[path = "../tests/unit/local_serve.rs"]
mod local_tests;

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

/// Read only the user's file. Legacy callers tolerate absent or unreadable settings.
pub(crate) fn user_cli_text() -> String {
    norte_code_config::user_cli_path()
        .and_then(|path| fs::read_to_string(path).ok())
        .unwrap_or_default()
}

pub(crate) fn user_settings(text: &str) -> serde_json::Value {
    serde_json::from_str(text).unwrap_or_default()
}

pub(crate) fn legacy_connection(settings: &serde_json::Value) -> (String, String) {
    let url = settings
        .get("service_url")
        .and_then(|v| v.as_str())
        .unwrap_or("http://127.0.0.1:8787");
    let token = settings
        .get("service_auth")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    (url.to_owned(), token.to_owned())
}

pub(crate) fn service_url() -> String {
    legacy_connection(&user_settings(&user_cli_text())).0
}

/// The bearer token `cli.json` holds, empty when there is none.
pub(crate) fn service_auth() -> String {
    legacy_connection(&user_settings(&user_cli_text())).1
}

/// The agent `cli.json` attaches as.
pub(crate) fn agent_id() -> String {
    let mut agent = "norte-code".to_owned();
    if let Some(path) = norte_code_config::user_cli_path()
        && let Ok(raw) = fs::read_to_string(&path)
        && let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw)
        && let Some(id) = value.get("agent_id").and_then(|v| v.as_str())
    {
        id.clone_into(&mut agent);
    }
    agent
}

pub(crate) fn probe(url: &str) -> bool {
    let Ok(client) = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(5))
        .build()
    else {
        return false;
    };
    let endpoint = format!("{}/raep/v1/health/live", url.trim_end_matches('/'));
    #[derive(serde::Deserialize)]
    struct Health {
        status: String,
    }
    client.get(endpoint).send().is_ok_and(|response| {
        response.status().is_success()
            && response
                .json::<Health>()
                .is_ok_and(|body| body.status == "live")
    })
}

pub(crate) fn up() -> Result<(), String> {
    let lifecycle = &runtime_config().service_lifecycle;
    if cfg!(debug_assertions) {
        println!(
            "  warning: using a debug binary; build with `cargo build --release -p norte-code-cli` for lower memory use"
        );
    }
    let url = service_url();
    if probe(&url) {
        println!(
            "  {} service already running at {}",
            output::ok("✓"),
            output::bold(&url)
        );
        return Ok(());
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
        if probe(&url) {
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

pub(crate) fn down() -> Result<(), String> {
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

fn http_get(url: &str) -> Option<String> {
    use std::io::{Read, Write};
    let (host, _path) = if let Some(rest) = url.strip_prefix("http://") {
        let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
        (host.to_owned(), format!("/{}", path))
    } else if let Some(rest) = url.strip_prefix("https://") {
        let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
        (host.to_owned(), format!("/{}", path))
    } else {
        return None;
    };
    let host = if host.contains(':') {
        host
    } else {
        format!("{host}:80")
    };
    let mut stream =
        TcpStream::connect_timeout(&host.parse().ok()?, Duration::from_millis(500)).ok()?;
    let request_path = if url.contains("/raep/") {
        let idx = url.find("/raep/").unwrap_or(0);
        url[idx..].to_owned()
    } else {
        "/".to_owned()
    };
    let request =
        format!("GET {request_path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).ok()?;
    let mut stream = stream;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(2000)));
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    loop {
        match stream.read(&mut tmp) {
            Ok(0) | Err(_) => break,
            Ok(n) => buf.extend_from_slice(tmp.get(..n)?),
        }
    }
    let text = String::from_utf8_lossy(&buf).to_string();
    // Strip headers.
    text.split_once("\r\n\r\n")
        .map(|(_, body)| body.to_owned())
        .or_else(|| text.split_once("\n\n").map(|(_, body)| body.to_owned()))
}
