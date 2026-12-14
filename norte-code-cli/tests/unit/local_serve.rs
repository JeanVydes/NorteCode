//! Only an explicit foreground invocation can choose the isolated host.
use super::{ServeArgs, cmdline_is_service, serve};
use crate::{Cli, Command, ServiceCommand};
use clap::Parser;

fn parse(args: &[&str]) -> Option<ServeArgs> {
    let cli = Cli::try_parse_from(
        ["norte", "service", "serve"]
            .into_iter()
            .chain(args.iter().copied()),
    )
    .ok()?;
    match cli.command? {
        Command::Service {
            command: ServiceCommand::Serve(options),
        } => Some(options),
        _ => None,
    }
}

const SELECTED: &[&str] = &[
    "--local-raep2",
    "relative.json",
    "--bind",
    "127.0.0.1:0",
    "--backend",
    "sqlite",
    "--data-dir",
    "/private/data",
];

#[test]
fn local_host_has_no_implicit_selection_or_listener_defaults() {
    let normal = parse(&[]).expect("managed serve");
    assert!(normal.local_raep2.is_none());
    assert!(!normal.provision);
    assert!(parse(&["--provision"]).is_none());
    let mut fresh = SELECTED.to_vec();
    fresh.push("--provision");
    assert!(parse(&fresh).expect("explicit seed").provision);
    fresh.push("--provision");
    assert!(parse(&fresh).is_none());
    assert!(parse(&["--local-raep2", "snapshot"]).is_none());
    for absent in ["--bind", "--backend", "--data-dir"] {
        let partial = SELECTED
            .chunks_exact(2)
            .filter(|pair| pair.first() != Some(&absent))
            .flatten()
            .copied()
            .collect::<Vec<_>>();
        assert!(parse(&partial).is_none());
    }
    for pair in SELECTED.chunks_exact(2) {
        let mut repeated = SELECTED.to_vec();
        repeated.extend_from_slice(pair);
        assert!(parse(&repeated).is_none());
    }
}

#[test]
fn unavailable_build_or_relative_snapshot_fails_before_loading_any_settings() {
    let options = parse(SELECTED).expect("explicit standalone selection");
    assert!(options.local_raep2.is_some());
    let error = serve(options).expect_err("must not try a managed server");
    #[cfg(all(unix, feature = "local-raep2"))]
    assert!(error.contains("absolute paths"));
    #[cfg(not(all(unix, feature = "local-raep2")))]
    assert!(error.contains("does not support"));
}

#[test]
fn managed_lifecycle_never_claims_a_standalone_process() {
    let managed = ["norte", "service", "serve"].map(str::to_owned);
    assert!(cmdline_is_service(&managed));
    for extra in [
        &["--local-raep2", "private.json"][..],
        &["--local-raep2=private.json"][..],
    ] {
        let mut args = managed.to_vec();
        args.extend(extra.iter().copied().map(str::to_owned));
        assert!(!cmdline_is_service(&args));
    }
}

#[test]
fn terminal_raep_is_explicit_and_has_no_root_or_headless_selector() {
    for args in [&["norte"][..], &["norte", "tui"], &["norte", "-p", "hello"]] {
        let args = Cli::try_parse_from(args).expect("existing entry");
        assert!(!matches!(
            args.command,
            Some(Command::Tui {
                local_raep2: Some(_)
            })
        ));
    }
    let selected = Cli::try_parse_from(["norte", "tui", "--local-raep2=/private/client.json"])
        .expect("explicit terminal entry");
    assert!(matches!(
        selected.command,
        Some(Command::Tui { local_raep2: Some(path) })
            if path == std::path::Path::new("/private/client.json")
    ));
    for invalid in [
        &["norte", "--local-raep2", "snapshot"][..],
        &["norte", "tui", "--local-raep2"],
        &["norte", "tui", "--local-raep2=a", "--local-raep2=b"],
    ] {
        assert!(Cli::try_parse_from(invalid).is_err());
    }
}

#[test]
fn terminal_entry_refuses_relative_snapshot_without_opening_a_screen() {
    let error = super::local_prompt(std::path::Path::new("relative-private-snapshot"))
        .expect_err("must never open a terminal");
    assert!(!error.contains("relative-private-snapshot"));
    #[cfg(not(all(unix, feature = "local-raep2")))]
    assert!(error.contains("does not support"));
}
