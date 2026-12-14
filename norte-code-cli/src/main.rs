//! The single entry point for Norte Code.
//!
//! `norte` prepares the local service and then opens the
//! terminal interface. `norte service …` manages the background server, and
//! `norte tui` only runs the terminal interface. Everything else is a thin
//! wrapper over the host's HTTP API.

#![forbid(unsafe_code)]
#![allow(clippy::all, clippy::pedantic)]

mod config;
mod distribution;
mod headless;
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
use config::ConfigCommand;
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "norte",
    version,
    about = "The single entry point for Norte Code"
)]
struct Cli {
    /// Run one prompt without the TUI; use -p - to read it from stdin.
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
    #[arg(short = 'a', long, value_name = "AGENT", requires = "prompt")]
    agent: Option<String>,
    #[command(flatten)]
    agent_source: headless::AgentSource,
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
    /// List agent IDs available to -a/--agent, without starting a session.
    Agents {
        /// Emit a JSON array of IDs instead of one ID per line.
        #[arg(long)]
        json: bool,
    },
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
    Plugins(plugins::Options),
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
    Serve(service::ServeArgs),
}

fn report(result: Result<(), String>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{} {}", output::red("✗"), error);
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let mut cli = match Cli::try_parse() {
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

    // A standalone host must not read client settings or install skills,
    // even for an unsupported build or an invalid invocation.
    let standalone = matches!(&cli.command, Some(Command::Service {
        command: ServiceCommand::Serve(args),
    }) if args.local_raep2.is_some());
    if standalone && (cli.force || cli.prompt.is_some()) {
        return report(Err(
            "local RAEP 2 cannot be combined with --force or --prompt".into(),
        ));
    }
    if let Some(prompt) = cli.prompt.take() {
        return headless::invoke(prompt, cli);
    }
    if !standalone
        && !matches!(
            &cli.command,
            Some(
                Command::Agents { .. }
                    | Command::Service {
                        command: ServiceCommand::Config {
                            command: Some(ConfigCommand::Validate { .. })
                        }
                    }
            )
        )
        && let Err(error) = skill_install::sync()
    {
        eprintln!("norte: could not update the built-in skill: {error}");
        return ExitCode::FAILURE;
    }

    match cli.command {
        Some(Command::Agents { json }) => headless::list(json),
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
            ServiceCommand::Up => report(service::up()),
            ServiceCommand::Down => report(service::down()),
            ServiceCommand::Restart => report(service::down().and_then(|()| service::up())),
            ServiceCommand::Status => {
                service::status();
                ExitCode::SUCCESS
            }
            ServiceCommand::Catalog => report(providers::run(None)),
            ServiceCommand::Config { command } => {
                let result = match command {
                    None => service::config(),
                    Some(ConfigCommand::Get { path }) => config::get(&path),
                    Some(ConfigCommand::Set { assignments }) => config::set(&assignments),
                    Some(ConfigCommand::Validate { file, workspace }) => {
                        config::validate_file(file.as_deref(), workspace.as_deref())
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
            ServiceCommand::Doctor => report(service::doctor()),
            ServiceCommand::Plugins(options) => plugins::dispatch(options),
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
            ServiceCommand::Serve(args) => report(service::serve(args)),
        },
    }
}
