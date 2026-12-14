//! A foreground service uses the same production entry as the managed daemon.
use super::cmdline_is_service;
use crate::{Cli, Command, ServiceCommand};
use clap::Parser;

#[test]
fn one_service_entry_without_protocol_or_seed_selectors() {
    let base = ["norte", "service", "serve"];
    let cli = Cli::try_parse_from(base).expect("managed daemon arguments");
    assert!(matches!(
        cli.command,
        Some(Command::Service {
            command: ServiceCommand::Serve(_)
        })
    ));
    for removed in [&["--provision"][..], &["--local-raep2", "private.json"][..]] {
        assert!(Cli::try_parse_from(base.into_iter().chain(removed.iter().copied())).is_err());
    }
    assert!(Cli::try_parse_from(["norte", "tui", "--local-raep2", "client.json"]).is_err());
    assert!(Cli::try_parse_from(["norte", "tui"]).is_err());
    assert!(Cli::try_parse_from(["norte", "--force"]).is_err());
    assert!(Cli::try_parse_from(["norte", "--session-id", "existing", "-p", "hello"]).is_ok());
    let Err(no_args) = Cli::try_parse_from(["norte"]) else {
        panic!("bare launch must not start a service");
    };
    assert_eq!(
        no_args.kind(),
        clap::error::ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
    );
}

#[test]
fn lifecycle_does_not_claim_an_explicit_foreground_instance() {
    assert!(cmdline_is_service(
        &["norte", "service", "serve"].map(str::to_owned)
    ));
    let explicit = ["norte", "service", "serve", "--bind", "127.0.0.1:0"];
    assert!(Cli::try_parse_from(explicit).is_ok());
    assert!(!cmdline_is_service(&explicit.map(str::to_owned)));
}
