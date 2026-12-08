use serde_json::json;

use norte_code_protocol::config::{Agent, ServiceConfig};

use super::{agent_at_mut, default_agent_id, find_agent_index};

fn service(default_agent: &str, ids: &[&str]) -> ServiceConfig {
    ServiceConfig {
        default_agent: default_agent.to_owned(),
        agents: ids
            .iter()
            .map(|id| Agent {
                id: (*id).to_owned(),
                ..Agent::default()
            })
            .collect(),
        ..ServiceConfig::default()
    }
}

#[test]
fn an_out_of_range_agent_index_is_an_error() {
    let mut root = json!({ "agents": [{ "id": "main" }] });

    assert!(agent_at_mut(&mut root, 1).is_err());
}

#[test]
fn a_missing_agent_id_is_an_error() {
    let configured = service("main", &["main"]);

    assert!(find_agent_index(&configured, Some("other")).is_err());
    assert_eq!(find_agent_index(&configured, Some("main")), Ok(0));
}

#[test]
fn a_single_agent_is_the_default() {
    assert_eq!(
        default_agent_id(&service("", &["only"])),
        Some("only".to_owned())
    );
    assert_eq!(default_agent_id(&service("", &["one", "two"])), None);
    assert_eq!(
        default_agent_id(&service("two", &["one", "two"])),
        Some("two".to_owned())
    );
}
