use std::fs;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use norte_code_config::cli_runtime::ServiceLifecycleConfig;

/// Environment the daemon needs before glibc creates its per-thread arenas.
#[cfg(target_os = "linux")]
fn daemon_env_overrides() -> Vec<(&'static str, &'static str)> {
    vec![
        ("MALLOC_ARENA_MAX", "2"),
        ("MALLOC_TRIM_THRESHOLD_", "65536"),
    ]
}

#[cfg(not(target_os = "linux"))]
fn daemon_env_overrides() -> Vec<(&'static str, &'static str)> {
    Vec::new()
}

pub(super) fn worker_count_from(
    override_value: Option<&str>,
    available: usize,
    config: &ServiceLifecycleConfig,
) -> usize {
    let requested = override_value
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(config.tokio_workers);
    requested.clamp(1, available.max(1))
}

pub(super) fn worker_count(config: &ServiceLifecycleConfig) -> usize {
    let override_value = std::env::var("NORTE_CODE_TOKIO_WORKERS").ok();
    let available = thread::available_parallelism().map_or(1, |count| count.get());
    worker_count_from(override_value.as_deref(), available, config)
}

/// Where the service keeps its pid file and log: `XDG_STATE_HOME`, then `HOME`.
pub(super) fn state_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_STATE_HOME") {
        PathBuf::from(dir).join("norte-code")
    } else if let Some(home) = std::env::var_os("HOME") {
        PathBuf::from(home)
            .join(".local")
            .join("state")
            .join("norte-code")
    } else {
        PathBuf::from(".").join(".norte-code")
    }
}

pub(super) fn pidfile_path() -> PathBuf {
    state_dir().join("server.pid")
}

pub(super) fn logfile_path() -> PathBuf {
    state_dir().join("server.log")
}

/// Re-exec this binary in "serve" mode and return the child's PID.
///
/// The daemon is launched in a fresh session so it is not in this
/// process group and survives the terminal being closed.
pub(super) fn spawn_daemon() -> Result<u32, String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("could not resolve the current executable: {e}"))?;
    let state = state_dir();
    fs::create_dir_all(&state).map_err(|e| format!("could not create {}: {e}", state.display()))?;
    let log = logfile_path();
    let log_file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
        .map_err(|e| format!("could not open {}: {e}", log.display()))?;

    let mut cmd = Command::new(exe);
    for (key, value) in daemon_env_overrides() {
        cmd.env(key, value);
    }
    cmd.arg("service").arg("serve");
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::from(
        log_file.try_clone().map_err(|e| format!("{e}"))?,
    ));
    cmd.stderr(Stdio::from(log_file));
    #[cfg(unix)]
    cmd.process_group(0);

    let child = cmd
        .spawn()
        .map_err(|e| format!("failed to launch the server task: {e}"))?;
    Ok(child.id())
}

pub(super) fn read_pidfile() -> Option<i32> {
    let path = pidfile_path();
    let content = fs::read_to_string(&path).ok()?;
    content.trim().parse().ok()
}

pub(super) fn pid_alive(pid: i32) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .is_some_and(|stat| process_state_is_alive(&stat))
}

pub(super) fn process_state_is_alive(stat: &str) -> bool {
    stat.rsplit_once(") ")
        .and_then(|(_, details)| details.chars().next())
        .is_some_and(|state| !matches!(state, 'Z' | 'X'))
}

pub(super) fn recent_log(path: &std::path::Path, max_lines: usize) -> String {
    let Ok(contents) = fs::read_to_string(path) else {
        return String::new();
    };
    let lines: Vec<_> = contents.lines().rev().take(max_lines).collect();
    lines.into_iter().rev().collect::<Vec<_>>().join("\n")
}

/// Whether a process is the RAEP service daemon.
///
/// The daemon and the TUI share the `norte` binary and process name, so the
/// name alone cannot tell them apart. The daemon is the one launched with the
/// `service serve` arguments; matching those keeps a restart from killing the
/// TUI or another `norte` process.
fn process_cmdline(pid: i32) -> Option<Vec<String>> {
    let raw = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let args = raw
        .split(|byte| *byte == 0)
        .filter(|part| !part.is_empty())
        .map(|part| String::from_utf8_lossy(part).into_owned())
        .collect();
    Some(args)
}

/// Whether argument list `args` is the daemon, not the TUI or another binary.
pub(super) fn cmdline_is_service(args: &[String]) -> bool {
    // A foreground local host is not owned by the legacy daemon lifecycle,
    // including when the scanning binary lacks its compile-time feature.
    !args
        .iter()
        .any(|arg| arg == "--local-raep2" || arg.starts_with("--local-raep2="))
        && args.iter().any(|arg| arg == "serve")
        && args.iter().any(|arg| arg == "service")
}

fn is_service_process(pid: i32) -> bool {
    process_cmdline(pid).is_some_and(|args| cmdline_is_service(&args))
}

/// The PID of the running service daemon, found by its arguments.
pub(super) fn find_service_pid() -> Option<i32> {
    let entries = fs::read_dir("/proc").ok()?;
    for entry in entries.flatten() {
        let pid: i32 = match entry.file_name().to_string_lossy().parse() {
            Ok(pid) => pid,
            Err(_) => continue,
        };
        if is_service_process(pid) {
            return Some(pid);
        }
    }
    None
}

/// The PID the pidfile names, but only when it still points at the daemon.
pub(super) fn pidfile_service_pid() -> Option<i32> {
    read_pidfile().filter(|pid| is_service_process(*pid))
}

fn kill_pid(pid: i32, signal: i32) {
    // Use kill(2) via a tiny subprocess to avoid unsafe.
    let _ = Command::new("kill")
        .arg(format!("-{signal}"))
        .arg(pid.to_string())
        .status();
}

pub(super) fn stop_service_process(pid: i32, lifecycle: &ServiceLifecycleConfig) {
    if !pid_alive(pid) || !is_service_process(pid) {
        return;
    }

    kill_pid(pid, 15);
    let started = Instant::now();
    let budget = Duration::from_millis(lifecycle.stop_wait_ms);
    let poll_interval = Duration::from_millis(lifecycle.stop_poll_ms);
    while pid_alive(pid) && started.elapsed() < budget {
        thread::sleep(poll_interval);
    }
    if pid_alive(pid) && is_service_process(pid) {
        kill_pid(pid, 9);
        thread::sleep(Duration::from_millis(lifecycle.kill_settle_ms));
    }
}
