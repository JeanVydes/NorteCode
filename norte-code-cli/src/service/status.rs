use crate::output;

use super::{
    find_service_pid, http_get, logfile_path, pidfile_path, pidfile_service_pid, probe, service_url,
};

pub(crate) fn status() {
    let url = service_url();
    output::print_heading("norte-code service");
    output::print_kv("endpoint", &url);
    if let Some(pid) = pidfile_service_pid().or_else(find_service_pid) {
        output::print_kv("pid", &pid.to_string());
    } else {
        output::print_kv("pid", output::muted("(none)").as_str());
    }

    if probe(&url) {
        output::print_kv("liveness", &output::ok("live"));
        output::print_kv("readiness", &output::ok("ready"));
        // Show agent count + default agent from a quick health probe.
        if let Some(body) = http_get(&format!("{url}/raep/v1/health/ready"))
            && let Ok(json) = serde_json::from_str::<serde_json::Value>(&body)
        {
            if let Some(agent) = json.get("agent_id").and_then(|v| v.as_str()) {
                output::print_kv("default agent", agent);
            }
            if let Some(agents) = json.get("agents").and_then(serde_json::Value::as_u64) {
                output::print_kv("agents loaded", &agents.to_string());
            }
            if let Some(replay) = json.get("replay").and_then(serde_json::Value::as_bool) {
                output::print_kv("replay", if replay { "on" } else { "off" });
            }
        }
        output::print_kv("pidfile", &pidfile_path().display().to_string());
        output::print_kv("log", &logfile_path().display().to_string());
    } else {
        output::print_kv("liveness", &output::red("offline"));
        output::print_kv("readiness", &output::red("offline"));
        output::print_kv("hint", &output::muted("run `norte service up`").clone());
    }
}
