//! The single entry point for Norte Code.
//!
//! `norte` prepares the local service and then opens the
//! terminal interface. `norte service …` manages the background server, and
//! `norte tui` only runs the terminal interface. Everything else is a thin
//! wrapper over the host's HTTP API.

#![forbid(unsafe_code)]
#![allow(clippy::all, clippy::pedantic)]

mod config;
mod mcps;
mod output;
mod plugins;
mod prompt;
mod providers;
mod service;
mod skill_install;
mod telemetry;
mod tui;

use clap::{Parser, Subcommand};
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "norte",
    version,
    about = "The single entry point for Norte Code"
)]
struct Cli {
    /// One prompt, printed and exit: no interface.
    #[arg(short = 'p', long = "prompt", value_name = "PROMPT")]
    prompt: Option<String>,
    /// With `--prompt`, print the transcript as JSON when the turn ends.
    #[arg(long, requires = "prompt")]
    transcript: bool,
    /// With `--prompt`, keep the session when the run ends.
    #[arg(long, requires = "prompt")]
    persists: bool,
    /// With `--prompt`, send to this session instead of creating one.
    #[arg(long, value_name = "SESSION", requires = "prompt")]
    session_id: Option<String>,
    /// With `--prompt`, print as the turn goes: tokens for the answer, one item
    /// per line for the transcript, one frame per line for the raw stream.
    #[arg(long, requires = "prompt")]
    stream: bool,
    /// With `--prompt`, print every RAEP frame as JSON.
    #[arg(long, requires = "prompt")]
    raw: bool,
    /// Give up after this many seconds without an event.
    ///
    /// The clock restarts on every event, so it bounds silence, not the whole
    /// run. Absent waits 300 seconds; `0` waits as long as it takes.
    #[arg(long, value_name = "SECONDS", requires = "prompt")]
    timeout: Option<u64>,
    /// With `--prompt`, run as this agent: it picks the agent of a new session
    /// and must match the agent of an existing one.
    #[arg(long, value_name = "AGENT", requires = "prompt")]
    agent: Option<String>,
    /// With `--prompt`, the reasoning setting: `auto`, `off`, an effort name,
    /// or `budget:<tokens>`.
    #[arg(long, value_name = "SETTING", requires = "prompt")]
    thinking: Option<String>,
    /// With `--prompt`, the provider to switch the session to, with `--model`.
    #[arg(long, value_name = "PROVIDER", requires = "prompt")]
    provider: Option<String>,
    /// With `--prompt`, the model to switch the session to.
    #[arg(long, value_name = "MODEL", requires = "prompt")]
    model: Option<String>,
    /// Take the running local service down before starting this one.
    ///
    /// Without it the service already running is reused, wherever it was
    /// started; with it, it is stopped and a new one starts in this directory.
    #[arg(long)]
    force: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run only the terminal interface.
    Tui,
    /// Manage the background service.
    Service {
        #[command(subcommand)]
        command: ServiceCommand,
    },
}

#[derive(Subcommand)]
enum ServiceCommand {
    /// Start the service detached.
    Up,
    /// Stop the running service.
    Down,
    /// Restart the service.
    Restart,
    /// Print service status.
    Status,
    /// Print the catalogue.
    Catalog,
    /// Print the service configuration.
    Config {
        #[command(subcommand)]
        command: Option<ConfigCommand>,
    },
    /// Print the service log.
    Logs {
        /// Follow new lines.
        #[arg(short = 'f', long = "follow", alias = "live")]
        follow: bool,
        /// Number of recent lines to show.
        #[arg(short = 'n', long = "lines", default_value_t = 200)]
        lines: usize,
    },
    /// Check paths, files and the service.
    Doctor,
    /// Manage plugins.
    Plugins {
        #[command(subcommand)]
        command: Option<plugins::Command>,
    },
    /// Manage providers.
    Providers {
        #[command(subcommand)]
        command: Option<providers::Command>,
    },
    /// Manage MCP servers.
    Mcps {
        #[command(subcommand)]
        command: Option<mcps::Command>,
    },
    /// Print the telemetry overview: totals, series and per-provider,
    /// model and session buckets.
    Telemetry(telemetry::OverviewArgs),
    /// Run the RAEP server in this process (internal).
    #[command(hide = true)]
    Serve {
        /// The address to listen on, such as `127.0.0.1:8799`; the
        /// `NORTE_CODE_BIND` variable or `127.0.0.1:8787` when omitted.
        #[arg(long, value_name = "ADDR")]
        bind: Option<std::net::SocketAddr>,
        /// Where state is kept: `sqlite`, `jsonl` or `memory`.
        #[arg(long, value_name = "KIND", default_value = "sqlite")]
        backend: norte_code_raep::storage::Backend,
        /// Store state under this directory instead of `$XDG_DATA_HOME`.
        /// `memory` ignores it.
        #[arg(long, value_name = "DIR")]
        data_dir: Option<std::path::PathBuf>,
    },
}

/// Read, change and check `service.json`.
#[derive(Subcommand)]
enum ConfigCommand {
    /// Print one value by path, such as `agents.0.tools.disabled`.
    Get {
        /// The path to read.
        path: String,
    },
    /// Set values by path; the file is written only when it still loads.
    ///
    /// Each argument is `PATH=VALUE`, so a pair that is only valid together
    /// can be set in one call.
    Set {
        /// One or more `PATH=VALUE` assignments.
        #[arg(value_name = "PATH=VALUE", num_args = 1..)]
        assignments: Vec<String>,
    },
    /// Check that a file loads, without changing anything.
    Validate {
        /// The file to check; the user `service.json` when omitted.
        file: Option<std::path::PathBuf>,
    },
}

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e)
            if e.kind() == clap::error::ErrorKind::DisplayHelp
                || e.kind() == clap::error::ErrorKind::DisplayVersion =>
        {
            print!("{e}");
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("{} {}", output::red("✗"), e);
            return ExitCode::FAILURE;
        }
    };

    if let Err(error) = skill_install::sync() {
        eprintln!("norte: could not update the built-in skill: {error}");
        return ExitCode::FAILURE;
    }

    if let Some(prompt) = cli.prompt {
        let mode = if cli.raw {
            prompt::Mode::Raw
        } else if cli.transcript {
            prompt::Mode::Transcript
        } else {
            prompt::Mode::Answer
        };
        let options = prompt::Options {
            persists: cli.persists,
            session_id: cli.session_id,
            stream: cli.stream,
            timeout_s: cli.timeout,
            agent: cli.agent,
            thinking: cli.thinking,
            provider: cli.provider,
            model: cli.model,
        };
        return match prompt::run(&prompt, mode, &options) {
            Ok(()) => ExitCode::SUCCESS,
            Err(failure) => {
                eprintln!("{}", failure.to_json());
                ExitCode::FAILURE
            }
        };
    }
    match cli.command {
        None => {
            if let Err(error) = norte_code_tui::lifecycle::run_with_lifecycle(
                |active| service::prepare_for_tui(active, cli.force).map_err(std::io::Error::other),
                || {
                    if cli.force {
                        service::stop_after_tui().map_err(std::io::Error::other)
                    } else {
                        Ok(())
                    }
                },
            ) {
                eprintln!("{} {}", output::red("✗"), error);
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Some(Command::Tui) => match tui::run(cli.force) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{} {}", output::red("✗"), error);
                ExitCode::FAILURE
            }
        },
        Some(Command::Service { command }) => match command {
            ServiceCommand::Up => match service::up() {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("{} {}", output::red("✗"), error);
                    ExitCode::FAILURE
                }
            },
            ServiceCommand::Down => match service::down() {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("{} {}", output::red("✗"), error);
                    ExitCode::FAILURE
                }
            },
            ServiceCommand::Restart => match service::down().and_then(|()| service::up()) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("{} {}", output::red("✗"), error);
                    ExitCode::FAILURE
                }
            },
            ServiceCommand::Status => {
                service::status();
                ExitCode::SUCCESS
            }
            ServiceCommand::Catalog => match providers::run(None) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("{} {}", output::red("✗"), error);
                    ExitCode::FAILURE
                }
            },
            ServiceCommand::Config { command } => {
                let result = match command {
                    None => service::config(),
                    Some(ConfigCommand::Get { path }) => config::get(&path),
                    Some(ConfigCommand::Set { assignments }) => config::set(&assignments),
                    Some(ConfigCommand::Validate { file }) => {
                        config::validate_file(file.as_deref())
                    }
                };
                match result {
                    Ok(()) => ExitCode::SUCCESS,
                    Err(error) => {
                        eprintln!("{} {error}", output::red("✗"));
                        ExitCode::FAILURE
                    }
                }
            }
            ServiceCommand::Logs { follow, lines } => {
                let mut args = vec!["--lines".to_owned(), lines.to_string()];
                if follow {
                    args.push("--follow".to_owned());
                }
                match service::logs(&args) {
                    Ok(()) => ExitCode::SUCCESS,
                    Err(error) => {
                        eprintln!("{} {}", output::red("✗"), error);
                        ExitCode::FAILURE
                    }
                }
            }
            ServiceCommand::Doctor => match service::doctor() {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("{} {}", output::red("✗"), error);
                    ExitCode::FAILURE
                }
            },
            ServiceCommand::Plugins { command } => match plugins::run(command) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("{} {}", output::red("✗"), error);
                    ExitCode::FAILURE
                }
            },
            ServiceCommand::Providers { command } => match providers::run(command) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("{} {}", output::red("✗"), error);
                    ExitCode::FAILURE
                }
            },
            ServiceCommand::Mcps { command } => match mcps::run(command) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("{} {}", output::red("✗"), error);
                    ExitCode::FAILURE
                }
            },
            ServiceCommand::Telemetry(args) => match telemetry::run(&args) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("{} {}", output::red("✗"), error);
                    ExitCode::FAILURE
                }
            },
            ServiceCommand::Serve {
                bind,
                backend,
                data_dir,
            } => match service::serve(bind, backend, data_dir) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("{} {}", output::red("✗"), error);
                    ExitCode::FAILURE
                }
            },
        },
    }
}
