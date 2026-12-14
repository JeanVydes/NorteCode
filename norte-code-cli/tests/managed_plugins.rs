//! First managed slice of `review_tools.py`. This exercises static profile gates,
//! not consent challenges, live replacement or the full skills matrix.
#![cfg(target_os = "linux")]
#[path = "managed_plugins/bookmark.rs"]
mod bookmark;
#[path = "managed_plugins/cli_turns.rs"]
mod cli_turns;
#[path = "managed_plugins/driver.rs"]
mod driver;
#[path = "managed_plugins/provider.rs"]
mod provider;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    time::Duration,
};
use tokio::{net::TcpListener, time::timeout};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const TITLE: &str = include_str!("../../norte-code-prompts/prompts/session_title.md");
const FIXTURE: &str = "fixture-value-237adc";
const CASES: [(&str, &str, &str, bool); 4] = [
    ("norte-code", "control write", "write", true),
    ("review", "restricted write", "write", false),
    ("review", "review read", "read", true),
    ("review-deny", "host deny", "read", false),
];

fn profile(id: &str) -> Value {
    let approvals = if id == "review-deny" {
        json!({"allow":["write"],"deny":["read"]})
    } else {
        json!({"allow":["read","write"]})
    };
    let plugins = if id == "norte-code" {
        json!({})
    } else {
        json!({"review-tools":{"capabilities":["restrict_tools"]}})
    };
    json!({"id":id,"name":id,"default_provider":"fixture","default_model":"replayed",
        "max_iterations":4,"retry":{"max_attempts":0},"approvals":approvals,"plugins":plugins,
        "tools":{"enabled":["read","write"]}})
}

fn text(value: &Value) -> Result<&str> {
    value
        .as_str()
        .or_else(|| value.get(0)?.get("text")?.as_str())
        .ok_or_else(|| "not a text request".into())
}

#[derive(Default)]
struct Witness {
    rounds: BTreeMap<String, usize>,
    titles: BTreeSet<String>,
}

impl Witness {
    fn reply(&mut self, payload: &Value) -> Result<(Value, &'static str)> {
        let messages = payload["messages"].as_array().ok_or("no history")?;
        let user = text(
            &messages
                .iter()
                .find(|m| m["role"] == "user")
                .ok_or("missing user")?["content"],
        )?;
        if messages.iter().any(|m| {
            m["role"] == "system" && text(&m["content"]).is_ok_and(|s| s.trim() == TITLE.trim())
        }) {
            let prompt = user
                .strip_prefix("<first_user_message>\n")
                .and_then(|s| s.strip_suffix("\n</first_user_message>"))
                .ok_or("unexpected title prompt")?;
            assert!(CASES.iter().any(|case| case.1 == prompt));
            assert!(self.titles.insert(prompt.to_owned()), "duplicate title");
            return Ok((json!({"content":"Review workspace"}), "stop"));
        }
        let &(agent, _, tool, allowed) = CASES
            .iter()
            .find(|case| case.1 == user)
            .ok_or("unexpected interactive request")?;
        let offered: BTreeSet<_> = payload["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|entry| {
                entry
                    .pointer("/function/name")
                    .and_then(Value::as_str)
                    .ok_or("tool missing name")
            })
            .collect::<std::result::Result<_, _>>()?;
        assert_eq!(offered.contains("write"), agent == "norte-code");
        assert_eq!(offered.contains("read"), agent != "review-deny");
        let last = messages.last().ok_or("empty history")?;
        let round = self.rounds.entry(user.to_owned()).or_default();
        *round = round.checked_add(1).ok_or("round count overflow")?;
        if *round == 1 {
            assert_eq!(last["role"], "user");
            // The same synthetic call is attempted even when not advertised.
            let args = if tool == "write" {
                json!({"path":"review.txt","content":"permitted","overwrite":true})
            } else {
                json!({"path":"fixture.txt"})
            };
            return Ok((
                json!({"tool_calls":[{"index":0,"id":"bench-call","type":"function",
                "function":{"name":tool,"arguments":args.to_string()}}]}),
                "tool_calls",
            ));
        }
        assert_eq!(*round, 2);
        assert_eq!(last["role"], "tool");
        assert_eq!(last["tool_call_id"], "bench-call");
        let result = last["content"].to_string();
        assert_eq!(result.to_lowercase().contains("denied"), !allowed);
        assert_eq!(result.contains(FIXTURE), allowed && tool == "read");
        Ok((json!({"content":"finished"}), "stop"))
    }
}

#[tokio::test]
async fn managed_cli_enforces_review_restrictions_and_independent_host_denial() -> Result<()> {
    timeout(Duration::from_secs(90), exercise()).await?
}

async fn exercise() -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let config = json!({"version":1,"default_agent":"norte-code","plugin_composition":{"bundled":["review-tools"]},
        "agents":[profile("norte-code"),profile("review"),profile("review-deny")]});
    let home = driver::Home::new(listener.local_addr()?, &config)?;
    fs::write(home.work().join("fixture.txt"), FIXTURE)?;
    let target = home.work().join("review.txt");
    let mut witness = Witness::default();
    let commands = async {
        let host = home.start().await?;
        let mut sessions = BTreeSet::new();
        for (agent, prompt, tool, allowed) in CASES {
            assert!(!target.try_exists()?);
            let key = home.prompt(agent, prompt, "finished").await?;
            assert!(sessions.insert(key));
            if allowed && tool == "write" {
                assert_eq!(fs::read_to_string(&target)?.trim_end(), "permitted");
                fs::remove_file(&target)?;
            } else {
                assert!(!target.try_exists()?);
            }
        }
        driver::stop(host).await
    };
    tokio::select! {
        result=provider::serve(&listener,|request|witness.reply(request))=>return result,
        result=commands=>result?,
    }
    assert_eq!(witness.titles.len(), CASES.len());
    for (_, prompt, _, _) in CASES {
        assert_eq!(witness.rounds.get(prompt), Some(&2));
    }
    Ok(())
}
