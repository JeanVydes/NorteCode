//! Two independent headless CLI processes, one managed SQLite session.
use super::{Result, TITLE, driver, provider, text};
use norte_code_client::prompt::{Binding, ExistingTextSession};
use norte_code_wire::{HistoryItemKind, HistoryPageRequest};
use raep_types_v2::SessionId;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{net::TcpListener, time::timeout};

const FIRST: &str = "keep marker café-71";
const ANSWER: &str = "stored marker café-71";
const SECOND: &str = "read the previous marker";
const FINAL: &str = "recalled café-71";

#[derive(Default)]
struct Conversation {
    requests: usize,
    titles: usize,
}

impl Conversation {
    fn reply(&mut self, input: &Value) -> Result<(Value, &'static str)> {
        let messages = input["messages"].as_array().ok_or("missing messages")?;
        let turns = messages
            .iter()
            .filter(|m| m["role"] == "user" || m["role"] == "assistant")
            .map(|m| Ok((m["role"].as_str().ok_or("role")?, text(&m["content"])?)))
            .collect::<Result<Vec<_>>>()?;
        if messages.iter().any(|m| {
            m["role"] == "system" && text(&m["content"]).is_ok_and(|s| s.trim() == TITLE.trim())
        }) {
            self.titles = self.titles.checked_add(1).ok_or("title overflow")?;
            assert_eq!(self.titles, 1, "duplicate title inference");
            let expected = format!("<first_user_message>\n{FIRST}\n</first_user_message>");
            assert_eq!(turns, [("user", expected.as_str())]);
            return Ok((json!({"content":"Marker recall"}), "stop"));
        }
        self.requests = self.requests.checked_add(1).ok_or("request overflow")?;
        let answer = match self.requests {
            1 => {
                assert_eq!(turns, [("user", FIRST)]);
                ANSWER
            }
            2 => {
                assert_eq!(
                    turns,
                    [("user", FIRST), ("assistant", ANSWER), ("user", SECOND)]
                );
                FINAL
            }
            _ => return Err("unexpected repeated interactive inference".into()),
        };
        Ok((json!({"content":answer}), "stop"))
    }
}

#[tokio::test]
async fn two_process_prompts_share_one_committed_session_without_resubmission() -> Result<()> {
    timeout(Duration::from_secs(60), exercise(false)).await?
}

#[tokio::test]
async fn metadata_after_dialogue_ack_matches_committed_session() -> Result<()> {
    timeout(Duration::from_secs(60), exercise(true)).await?
}

async fn exercise(dialogue_read: bool) -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let config = json!({"version":1,"default_agent":"norte-code","agents":[{
        "id":"norte-code","name":"Fixture","default_provider":"fixture","default_model":"replayed",
        "max_iterations":4,"retry":{"max_attempts":0},"tools":{"enabled":[]}
    }]});
    let home = driver::Home::new(listener.local_addr()?, &config)?;
    let mut witness = Conversation::default();
    let commands = async {
        let host = home.start().await?;
        let key = home.prompt("norte-code", FIRST, ANSWER).await?;
        let endpoint = home.endpoint()?;
        let session = SessionId::new(&key).map_err(|_| "invalid creation receipt")?;
        let first = home.confirmed_position(&session)?;
        let fresh = driver::Home::new(listener.local_addr()?, &config)?;
        home.expect_replay_gap(&fresh, &key).await?;
        assert_eq!(home.confirmed_position(&session)?, first);
        let dialogue = if dialogue_read {
            use raep_types_v2::ContentPart;
            let mut dialogue =
                ExistingTextSession::restore(endpoint, Binding::HttpSse, session, Some(first));
            dialogue
                .send_with_application(SECOND, |reply| async move {
                    reply.value.content.as_slice() == [ContentPart::Text(FINAL.to_owned())]
                })
                .await?;
            dialogue
        } else {
            home.resume_prompt(&key, SECOND, FINAL).await?;
            let second = home.confirmed_position(&session)?;
            assert_eq!(second.stream, first.stream);
            assert!(second.sequence > first.sequence);
            ExistingTextSession::restore(endpoint, Binding::HttpSse, session, Some(second))
        };
        let info = dialogue.session_info().await?;
        assert_eq!(info.provider.as_deref(), Some("fixture"));
        assert_eq!(info.model.as_deref(), Some("replayed"));
        assert_eq!(info.session.as_str(), key);
        let page = dialogue
            .history_page(HistoryPageRequest {
                limit: 100,
                before_turn_id: None,
            })
            .await?;
        assert!(!page.has_more && !page.earlier_history_unavailable);
        let messages: Vec<_> = page
            .items
            .iter()
            .filter(|item| {
                matches!(
                    item.kind,
                    HistoryItemKind::User | HistoryItemKind::Assistant
                )
            })
            .map(|item| (item.kind, item.content.as_str()))
            .collect();
        assert_eq!(
            messages,
            [
                (HistoryItemKind::User, FIRST),
                (HistoryItemKind::Assistant, ANSWER),
                (HistoryItemKind::User, SECOND),
                (HistoryItemKind::Assistant, FINAL),
            ]
        );
        driver::stop(host).await
    };
    tokio::select! {
        result=provider::serve(&listener,|request|witness.reply(request))=>return result,
        result=commands=>result?,
    }
    assert_eq!((witness.requests, witness.titles), (2, 1));
    Ok(())
}
