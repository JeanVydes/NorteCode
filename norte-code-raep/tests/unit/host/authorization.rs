//! What a principal is allowed to do, and what a host must never print.

use super::HostConfig;
use crate::NorteCodeRaepHost;
use norte_code_agent::Service;
use std::sync::Arc;

fn host(auth_principals: &[(&str, &str)]) -> NorteCodeRaepHost {
    let service = Arc::new(
        Service::new(
            norte_code_config::Config::default(),
            Arc::new(norte_code_core::catalog::Catalog::default()),
            None,
            Arc::new(norte_code_agent::VendorModels),
            Arc::new(norte_code_store_memory::InMemoryStore::new()),
            Arc::new(norte::InMemoryBlobStore::new()),
            "system",
        )
        .expect("service"),
    );
    NorteCodeRaepHost::new(
        service,
        HostConfig {
            auth_principals: auth_principals
                .iter()
                .map(|(token, principal)| ((*token).to_owned(), (*principal).to_owned()))
                .collect(),
            ..HostConfig::default()
        },
        Arc::new(norte_code_store_memory::MemoryReplayJournal::new(64 * 1024)),
    )
    .expect("host")
}

#[test]
fn only_the_admin_principal_administers_an_authenticated_host() {
    let host = host(&[("token-a", "alice"), ("token-admin", "admin")]);
    assert!(host.is_administrator("admin"));
    assert!(!host.is_administrator("alice"));
    assert!(!host.is_administrator("anonymous"));
}

#[test]
fn an_unauthenticated_host_has_one_trust_domain() {
    let host = host(&[]);
    assert!(
        host.is_administrator("anyone"),
        "a local host has no one to distinguish"
    );
}

#[test]
fn a_host_configs_debug_output_never_shows_a_token() {
    let config = HostConfig {
        auth_token: Some("legacy-token".to_owned()),
        auth_principals: [("secret-token-a".to_owned(), "alice".to_owned())]
            .into_iter()
            .collect(),
        ..HostConfig::default()
    };
    let printed = format!("{config:?}");
    assert!(!printed.contains("secret-token-a"), "{printed}");
    assert!(!printed.contains("legacy-token"), "{printed}");
    assert!(printed.contains("redacted"), "{printed}");
}
