//! A tool observation reports neither an approval grant nor the private result.
use super::interactive_echo;
use crate::service::{InputIdentity, TurnFact};
use std::time::Duration;
use tokio::{sync::oneshot, time::timeout};

#[tokio::test]
async fn managed_tool_cycle_preserves_approval_and_retains_only_status() {
    for allow in [true, false] {
        timeout(Duration::from_secs(5), async {
            let service = interactive_echo();
            let key = service.start_session(Some("named".into())).await.unwrap();
            let mut updates = service.watch_approvals(&key).unwrap();
            let (tx, rx) = oneshot::channel();
            let identity = InputIdentity {
                issuer: "controller".into(),
                invocation: "one".into(),
                fingerprint: [3; 32],
            };
            service
                .submit_session_input(key.clone(), "run".into(), identity, move |_, reader| {
                    assert!(tx.send(reader).is_ok());
                })
                .await
                .unwrap();
            let reader = rx.await.unwrap();
            updates.recv().await.unwrap();
            let pending = service.pending_approvals(&key).unwrap();
            assert_eq!(pending.len(), 1);
            let request = &pending[0];
            service
                .resolve_approval(&key, request.id, allow, "controller")
                .unwrap();

            let mut cursor = None;
            let mut calls = Vec::new();
            let mut text = String::new();
            let mut finished = false;
            while let Some((next, fact)) = reader.next(cursor).await.unwrap() {
                assert!(reader.next(cursor).await.unwrap() == Some((next, fact.clone())));
                cursor = Some(next);
                match fact {
                    TurnFact::ToolStarted(call) => calls.push((call, None)),
                    TurnFact::ToolSettled { call, is_error } => calls.push((call, Some(is_error))),
                    TurnFact::Text { text: part, .. } => text.push_str(&part),
                    TurnFact::Finished {
                        committed,
                        error,
                        cancelled,
                        ..
                    } => {
                        finished = committed && error.is_none() && !cancelled;
                    }
                    TurnFact::Started(_)
                    | TurnFact::Phase(_)
                    | TurnFact::Opened(_)
                    | TurnFact::Closed(_) => {}
                }
            }
            assert_eq!(calls, [(request.call, None), (request.call, Some(!allow))]);
            assert_eq!(text, "done");
            assert!(finished);
            service.shutdown().await.unwrap();
        })
        .await
        .expect("inert echo settles");
    }
}
