//! A lost caller reply must not enqueue another input, even after SQLite reopen.
use super::*;
use crate::service::model_tools::BoundSessionOperations;
use norte_code_plugin_api::{
    PluginCapability,
    supervision::{SupervisedJobs, WorkMessage},
};
const FOLLOWUP: &str = "a later child answer";
const PENDING: &str = "still queued at restart";
fn undrained() -> WorkMessage {
    WorkMessage::new(WorkKey::new("message_2").unwrap(), PENDING.to_owned()).unwrap()
}

fn port(
    host: &Arc<Service>,
    parent: &SessionKey,
    owner: &PluginId,
    grant: bool,
) -> BoundSessionOperations<'static> {
    BoundSessionOperations::new(
        host.clone(),
        parent.clone(),
        owner.clone(),
        Box::new(move |cap| {
            if cap == Some(PluginCapability::SuperviseJobs)
                || (grant && cap == Some(PluginCapability::MessageChildWork))
            {
                Ok(Box::new(()))
            } else {
                Err(ExtensionError::Denied)
            }
        }),
        None,
    )
}
fn message(text: &str) -> WorkMessage {
    WorkMessage::new(WorkKey::new("message_1").unwrap(), text.to_owned()).unwrap()
}
pub(super) async fn one_followup(
    host: &Arc<Service>,
    parent: &SessionKey,
    owner: &PluginId,
    key: &WorkKey,
    child: &SessionKey,
    fork: &SessionKey,
) {
    let foreign = PluginId::new("foreign");
    for denied in [
        port(host, parent, owner, false),
        port(host, parent, &foreign, true),
        port(host, fork, owner, true),
    ] {
        assert!(matches!(
            denied.message(key, message(FOLLOWUP)).await,
            Err(ExtensionError::Denied)
        ));
    }
    let sender = port(host, parent, owner, true);
    let mut events = host.delegation_rx_take().expect("real delivery boundary");
    // The host was already producing events before we subscribed: drain the original task's
    // terminal receipt first so it cannot be mistaken for the follow-up settlement.
    tokio::time::timeout(Duration::from_secs(6), async {
        loop {
            let e = events.recv().await.expect("initial child's publication");
            if let ServerEventKind::ChildSessionUpdated(update) = e.kind
                && e.session.as_ref() == Some(parent)
                && update.child_session_id == child.as_str()
                && update.reason == norte_code_wire::ChildStateReason::TurnFinished
                && let Some(output) = update.result
            {
                assert_eq!(output["summary"].as_str(), Some("done"));
                break;
            }
        }
    })
    .await
    .expect("initial publication bounded");
    // Both requests may reach admission before the sender observes either acknowledgement.
    let (a, b) = tokio::join!(
        sender.message(key, message(FOLLOWUP)),
        sender.message(key, message(FOLLOWUP))
    );
    a.expect("first admission");
    b.expect("duplicate gets the same admission");
    let expected = format!("Message from delegator:\n{FOLLOWUP}");
    super::super::expect_queue_completions(
        &mut events,
        parent,
        child,
        std::slice::from_ref(&expected),
    )
    .await;
    assert!(matches!(
        sender.message(key, message("different")).await,
        Err(ExtensionError::Invalid)
    ));
    // Model the crash window without a clock race: the worker owns the running slot when
    // admission commits, but it disappears before it can drain the next accepted message.
    assert!(host.children.set_running(parent, child));
    sender
        .message(key, undrained())
        .await
        .expect("admitted to occupied FIFO");
    assert_eq!(
        host.children
            .pending_messages(parent, child)
            .into_iter()
            .map(norte_code_core::supervised_work::QueuedMessage::into_text)
            .collect::<Vec<_>>(),
        vec![format!("Message from delegator:\n{PENDING}")]
    );
}
pub(super) async fn retry_after_restart(
    host: &Arc<Service>,
    parent: &SessionKey,
    owner: &PluginId,
    key: &WorkKey,
    child: &SessionKey,
) {
    let sender = port(host, parent, owner, true);
    let mut events = host.delegation_rx_take().expect("reopened event receiver");
    let queued = format!("Message from delegator:\n{PENDING}");
    assert_eq!(
        host.children
            .pending_messages(parent, child)
            .into_iter()
            .map(norte_code_core::supervised_work::QueuedMessage::into_text)
            .collect::<Vec<_>>(),
        vec![queued.clone()]
    );
    sender
        .message(key, undrained())
        .await
        .expect("retry wakes the existing FIFO");
    super::super::expect_queue_completions(
        &mut events,
        parent,
        child,
        std::slice::from_ref(&queued),
    )
    .await;
    sender
        .message(key, message(FOLLOWUP))
        .await
        .expect("lost response retry after reopening");
    assert!(matches!(
        sender
            .message(key, message("conflict after reopening"))
            .await,
        Err(ExtensionError::Invalid)
    ));
    let expected = format!("Message from delegator:\n{FOLLOWUP}");
    super::super::history::durable_deliveries(host, child, &[expected, queued]).await;
    assert_eq!(
        host.children
            .pending_messages(parent, child)
            .into_iter()
            .map(norte_code_core::supervised_work::QueuedMessage::into_text)
            .collect::<Vec<_>>(),
        Vec::<String>::new()
    );
}
