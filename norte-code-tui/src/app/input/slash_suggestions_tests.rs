//! Every command completes from a fixed vocabulary.

use super::suggestions;

fn completions(input: &str) -> Vec<String> {
    suggestions(input, None, &[], &[], &[])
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
