//! Every command completes from a fixed vocabulary.

use super::{Live, suggestions};

fn completions(input: &str) -> Vec<String> {
    suggestions(input, None, &[], &[], &[], &Live::default())
        .into_iter()
        .map(|candidate| candidate.completion)
        .collect()
}

#[test]
fn compact_set_offers_its_settings_and_their_values() {
    assert!(completions("/compact set ").contains(&"/compact set threshold".to_owned()));
    assert_eq!(
        completions("/compact set trigger "),
        vec!["/compact set trigger idle", "/compact set trigger eager"]
    );
    assert_eq!(
        completions("/compact set enabled f"),
        vec!["/compact set enabled false"]
    );
}

#[test]
fn agent_offers_its_actions_and_switches() {
    let actions = completions("/agent ");
    for action in [
        "approve",
        "deny",
        "forget",
        "mcp",
        "workspace",
        "sandbox",
        "network",
    ] {
        assert!(
            actions.contains(&format!("/agent {action}")),
            "missing {action}: {actions:?}"
        );
    }
    assert_eq!(
        completions("/agent sandbox "),
        vec!["/agent sandbox on", "/agent sandbox off"]
    );
    assert_eq!(
        completions("/agent network o"),
        vec!["/agent network on", "/agent network off"]
    );
}

#[test]
fn a_word_outside_the_vocabulary_completes_to_nothing() {
    assert_eq!(completions("/agent nonsense "), Vec::<String>::new());
    assert_eq!(completions("/compact set nonsense "), Vec::<String>::new());
}

#[test]
fn approve_and_mcp_complete_with_the_live_names() {
    let tools = vec!["read".to_owned(), "shell".to_owned()];
    let servers = vec!["browser".to_owned()];
    let live = Live {
        tools: &tools,
        servers: &servers,
    };
    let complete = |input: &str| {
        suggestions(input, None, &[], &[], &[], &live)
            .into_iter()
            .map(|candidate| candidate.completion)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        complete("/agent approve "),
        vec!["/agent approve read", "/agent approve shell"]
    );
    assert_eq!(complete("/agent deny sh"), vec!["/agent deny shell"]);
    assert_eq!(complete("/agent mcp "), vec!["/agent mcp browser"]);
}
