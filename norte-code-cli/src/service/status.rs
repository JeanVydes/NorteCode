use crate::output;

use super::{
    find_service_pid, logfile_path, pidfile_path, pidfile_service_pid, probe, service_url,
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
        output::print_kv("pidfile", &pidfile_path().display().to_string());
        output::print_kv("log", &logfile_path().display().to_string());
    } else {
        output::print_kv("liveness", &output::red("unreachable or unauthorized"));
        output::print_kv("readiness", &output::red("unreachable or unauthorized"));
        output::print_kv("hint", &output::muted("run `norte service up`").clone());
    }
}
