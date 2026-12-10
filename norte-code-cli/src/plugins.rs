#![allow(clippy::all, clippy::pedantic)]

//! Plugin management subcommands: `norte service plugins …`.

use clap::Subcommand;

use norte_code_plugin_host as plugin_manager;

mod live;
#[derive(clap::Args)]
pub(crate) struct Options {
    /// Administer the configured running host instead of editing local installation files.
    #[arg(long, global = true)]
    live: bool,
    #[command(subcommand)]
    command: Option<Command>,
}
pub(crate) fn dispatch(options: Options) -> std::process::ExitCode {
    let result = if options.live {
        live::run(options.command.unwrap_or(Command::List))
    } else {
        run(options.command)
    };
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{} {error}", crate::output::red("✗"));
            std::process::ExitCode::FAILURE
        }
    }
}

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Show installed plugins.
    List,
    /// Install a plugin from a git repository.
    Add {
        /// Repository URL.
        url: String,
        /// Install a single workspace package.
        #[arg(long)]
        package: Option<String>,
        /// Install every plugin package in the workspace.
        #[arg(long)]
        all: bool,
    },
    /// Remove an installed plugin.
    Remove {
        /// Plugin name.
        name: String,
    },
    /// Disable a plugin.
    Disable {
        /// Plugin name.
        name: String,
    },
    /// Enable a plugin.
    Enable {
        /// Plugin name.
        name: String,
    },
}

pub(crate) fn run(command: Option<Command>) -> Result<(), String> {
    match command.unwrap_or(Command::List) {
        Command::List => list(),
        Command::Add {
            url,
            package,
            all: _,
        } => add(&url, package.as_deref()),
        Command::Remove { name } => remove(&name),
        Command::Disable { name } => set_enabled(&name, false),
        Command::Enable { name } => set_enabled(&name, true),
    }
}

fn list() -> Result<(), String> {
    let info = plugin_manager::plugin_info();
    let sources = plugin_manager::recorded_sources();
    let dir = plugin_manager::plugin_dir();

    println!(
        "  {}  {}",
        crate::output::bold("plugins"),
        crate::output::muted(&dir.display().to_string())
    );
    if info.is_empty() {
        println!("  {} no plugins installed", crate::output::muted("○"));
        return Ok(());
    }
    for plugin in &info {
        let marker = if plugin.enabled {
            crate::output::ok("●")
        } else {
            crate::output::muted("○")
        };
        let state = if plugin.enabled {
            crate::output::ok("enabled")
        } else {
            crate::output::muted("disabled")
        };
        println!(
            "  {}  {}  {}",
            marker,
            crate::output::accent(&plugin.name),
            state
        );
        if let Some((url, package)) = sources.get(&plugin.name) {
            let extra = match package {
                Some(package) => format!("{url}  (package {package})"),
                None => url.clone(),
            };
            println!("       {}", crate::output::muted(&extra));
        }
    }
    Ok(())
}

fn add(url: &str, package: Option<&str>) -> Result<(), String> {
    let progress = |index: usize, total: usize, label: &str| {
        println!("  [{} / {}] {}", index, total, crate::output::muted(label));
    };

    let stems = if let Some(package) = package {
        vec![plugin_manager::install_plugin(
            url,
            Some(package),
            &progress,
        )?]
    } else {
        plugin_manager::install_all_plugins(url, &progress)?
    };

    println!(
        "  {} installed: {}",
        crate::output::ok("✓"),
        stems.join(", ")
    );
    println!(
        "  {} restart the service to load them: `norte service restart`",
        crate::output::muted("→")
    );
    Ok(())
}

fn remove(name: &str) -> Result<(), String> {
    plugin_manager::remove_plugin(name)?;
    println!(
        "  {} removed {}",
        crate::output::ok("✓"),
        crate::output::accent(name)
    );
    println!(
        "  {} restart the service: `norte service restart`",
        crate::output::muted("→")
    );
    Ok(())
}

fn set_enabled(name: &str, enabled: bool) -> Result<(), String> {
    plugin_manager::set_plugin_enabled(name, enabled)?;
    let verb = if enabled { "enabled" } else { "disabled" };
    println!(
        "  {} {} {}",
        crate::output::ok("✓"),
        verb,
        crate::output::accent(name)
    );
    println!(
        "  {} restart the service: `norte service restart`",
        crate::output::muted("→")
    );
    Ok(())
}
