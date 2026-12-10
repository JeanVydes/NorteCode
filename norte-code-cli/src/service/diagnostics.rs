use super::{http_get, logfile_path, pid_alive, probe, read_pidfile, service_url, state_dir};
use crate::output;
use std::fs;

pub(crate) fn logs(args: &[String]) -> Result<(), String> {
    let follow = args
        .iter()
        .any(|a| a == "--live" || a == "-f" || a == "--follow");
    let line_count = args
        .iter()
        .zip(args.iter().skip(1))
        .find(|(flag, _)| flag.as_str() == "--lines" || flag.as_str() == "-n")
        .and_then(|(_, count)| count.parse::<usize>().ok())
        .unwrap_or(200)
        .max(1);
    output::print_heading(if follow {
        "service logs (live)"
    } else {
        "service logs"
    });
    let path = logfile_path();
    if !path.exists() {
        println!("  {} no log file at {}", output::muted("○"), path.display());
        return Ok(());
    }
    let raw = fs::read_to_string(&path).map_err(|e| format!("{e}"))?;
    let lines: Vec<&str> = raw.lines().collect();
    let tail = lines
        .get(lines.len().saturating_sub(line_count)..)
        .unwrap_or_default();
    if tail.is_empty() {
        println!("  {} log is empty", output::muted("○"));
    } else {
        output::print_kv("log file", &path.display().to_string());
        output::print_kv("lines", &format!("{}", lines.len()));
        if follow {
            output::print_kv("mode", "following (Ctrl+C to stop)");
        }
        println!();
        for line in tail {
            print_log_line(line);
        }
    }
    if !follow {
        return Ok(());
    }
    let mut offset = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    loop {
        std::thread::sleep(std::time::Duration::from_millis(300));
        let new_size = match fs::metadata(&path) {
            Ok(m) => m.len(),
            Err(_) => continue,
        };
        if new_size < offset {
            offset = 0;
        }
        if new_size > offset {
            let mut file = match fs::File::open(&path) {
                Ok(f) => f,
                Err(_) => continue,
            };
            use std::io::{Read, Seek, SeekFrom};
            let _ = file.seek(SeekFrom::Start(offset));
            let mut buf = String::new();
            if file.read_to_string(&mut buf).is_ok() {
                for line in buf.lines() {
                    print_log_line(line);
                }
                offset = new_size;
            }
        }
    }
}

fn print_log_line(line: &str) {
    if line.contains("error") || line.contains("panic") || line.contains("ERROR") {
        println!("  {}", output::red(line));
    } else if line.contains("warn") || line.contains("WARN") {
        println!("  {}", output::warn(line));
    } else {
        println!("  {}", output::muted(line));
    }
}

pub(crate) fn doctor() -> Result<(), String> {
    output::print_heading("norte-code doctor");
    let mut ok_count = 0usize;
    let mut fail_count = 0usize;
    let mut warn_count = 0usize;

    macro_rules! check {
        ($label:expr, $cond:expr, $good:expr, $bad:expr) => {{
            if $cond {
                ok_count = ok_count.saturating_add(1);
                println!(
                    "  {}  {}  {}",
                    output::ok("✓"),
                    $label,
                    output::muted($good)
                );
            } else {
                fail_count = fail_count.saturating_add(1);
                println!(
                    "  {}  {}  {}",
                    output::red("✗"),
                    $label,
                    output::muted($bad)
                );
            }
        }};
    }

    // Paths
    let cfg_dir =
        norte_code_config::user_config_path().and_then(|p| p.parent().map(|p| p.to_path_buf()));
    output::print_heading("paths");
    if let Some(dir) = &cfg_dir {
        check!("config dir", dir.exists(), "found", "missing");
        output::print_kv("  config dir", &dir.display().to_string());
    } else {
        fail_count = fail_count.saturating_add(1);
        println!(
            "  {}  config dir  {}",
            output::red("✗"),
            output::muted("could not resolve (HOME?)")
        );
    }
    let state = state_dir();
    check!(
        "state dir",
        state.exists(),
        "found",
        "missing (will be created)"
    );
    output::print_kv("  state dir", &state.display().to_string());
    let data_base = std::env::var_os("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .map(|h| std::path::PathBuf::from(h).join(".local").join("share"))
        })
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    let data_dir = data_base.join("norte-code");
    check!(
        "data dir",
        data_dir.exists(),
        "found",
        "missing (will be created)"
    );
    output::print_kv("  data dir", &data_dir.display().to_string());

    // Files
    output::print_heading("files");
    let service_path = norte_code_config::user_config_path();
    match service_path {
        Some(p) if p.exists() => {
            ok_count = ok_count.saturating_add(1);
            println!(
                "  {}  service.json  {}",
                output::ok("✓"),
                output::muted(&p.display().to_string())
            );
            match norte_code_config::ServiceConfig::load(Some(&p), None) {
                Ok(cfg) => {
                    ok_count = ok_count.saturating_add(1);
                    println!(
                        "  {}  service.json parses  ({} agents)",
                        output::ok("✓"),
                        cfg.agents.len()
                    );
                }
                Err(e) => {
                    fail_count = fail_count.saturating_add(1);
                    println!("  {}  service.json parses  {}", output::red("✗"), e);
                }
            }
        }
        Some(p) => {
            fail_count = fail_count.saturating_add(1);
            println!(
                "  {}  service.json  missing at {}",
                output::red("✗"),
                p.display()
            );
        }
        None => {
            fail_count = fail_count.saturating_add(1);
            println!(
                "  {}  service.json  no config path resolvable",
                output::red("✗")
            );
        }
    }
    if let Some(p) = norte_code_config::user_cli_path() {
        if p.exists() {
            ok_count = ok_count.saturating_add(1);
            println!(
                "  {}  cli.json  {}",
                output::ok("✓"),
                output::muted(&p.display().to_string())
            );
        } else {
            warn_count = warn_count.saturating_add(1);
            println!(
                "  {}  cli.json  missing at {}",
                output::warn("!"),
                p.display()
            );
        }
    }
    let cat_dir = norte_code_core::catalog::catalog_dir();
    match cat_dir {
        Ok(dir) => {
            let prov = dir.join("providers.json");
            let models = dir.join("models.json");
            if prov.exists() && models.exists() {
                ok_count = ok_count.saturating_add(1);
                println!(
                    "  {}  catalogue files  {}",
                    output::ok("✓"),
                    output::muted(&dir.display().to_string())
                );
            } else {
                warn_count = warn_count.saturating_add(1);
                println!(
                    "  {}  catalogue files  missing in {}",
                    output::warn("!"),
                    dir.display()
                );
            }
        }
        Err(e) => {
            fail_count = fail_count.saturating_add(1);
            println!("  {}  catalogue dir  {}", output::red("✗"), e);
        }
    }

    // Service
    output::print_heading("service");
    let url = service_url();
    output::print_kv("endpoint", &url);
    if probe(&url) {
        ok_count = ok_count.saturating_add(1);
        println!("  {}  service up", output::ok("✓"));
        if let Some(body) = http_get(&format!("{url}/raep/v1/health/ready")) {
            if let Ok(json) = serde_json::from_str::<serde_json::Value>(&body) {
                if let Some(a) = json.get("agent_id").and_then(|v| v.as_str()) {
                    output::print_kv("  default agent", a);
                }
                if let Some(n) = json.get("agents").and_then(serde_json::Value::as_u64) {
                    output::print_kv("  agents loaded", &n.to_string());
                }
            }
        }
    } else {
        fail_count = fail_count.saturating_add(1);
        println!(
            "  {}  service offline  (run `norte service up`)",
            output::red("✗")
        );
    }
    if let Some(pid) = read_pidfile() {
        if pid_alive(pid) {
            ok_count = ok_count.saturating_add(1);
            println!("  {}  pidfile  {} (running)", output::ok("✓"), pid);
        } else {
            warn_count = warn_count.saturating_add(1);
            println!("  {}  pidfile  {} (stale)", output::warn("!"), pid);
        }
    } else {
        warn_count = warn_count.saturating_add(1);
        println!("  {}  pidfile  none", output::warn("!"));
    }

    // Summary
    output::print_heading("summary");
    println!(
        "  {} ok   {} warn   {} fail",
        output::ok(&ok_count.to_string()),
        output::warn(&warn_count.to_string()),
        output::red(&fail_count.to_string())
    );
    if fail_count > 0 {
        println!(
            "  {} fix the failures above before running `norte`",
            output::muted("→")
        );
    } else if warn_count > 0 {
        println!(
            "  {} warnings are usually harmless (missing optional files)",
            output::muted("→")
        );
    } else {
        println!("  {} everything looks good", output::ok("→"));
    }
    Ok(())
}
