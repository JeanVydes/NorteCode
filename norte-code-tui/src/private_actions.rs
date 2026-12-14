//! Ephemeral, controller-bound mailbox. No ticket, arguments or results enter the transcript.
use crate::client::ClientEvent;
use norte_code_client::ApprovalReview;
use norte_code_wire::{PluginCommandCompleted, SessionKey};
use tokio::sync::mpsc;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Input {
    Run(String, Vec<String>),
    Choose(usize),
    Summary(String, String, u64, u64),
    Close,
}

pub(crate) enum Request {
    Invoke(String, Vec<String>),
    Summary(String, String, u64, u64),
    Choose(norte_code_wire::PresentationTicket),
}

/// Valid only while this particular authenticated attachment exists.
#[derive(Clone)]
pub(crate) struct Update {
    pub(crate) session: SessionKey,
    pub(crate) requests: mpsc::Sender<Request>,
    pub(crate) state: State,
}

#[derive(Clone)]
pub(crate) enum State {
    Ready,
    Completed(Box<PluginCommandCompleted>),
    Rejected,
    Notice(String),
}

impl std::fmt::Debug for Update {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PrivateAction(redacted)")
    }
}

pub(crate) async fn serve(
    review: &ApprovalReview,
    session: &SessionKey,
    events: &mpsc::Sender<ClientEvent>,
) {
    let (requests, mut rx) = mpsc::channel(1);
    let publish = |state| {
        events.send(ClientEvent::PrivateAction(Update {
            session: session.clone(),
            requests: requests.clone(),
            state,
        }))
    };
    if publish(State::Ready).await.is_err() {
        return;
    }
    while let Some(request) = rx.recv().await {
        let reply = match request {
            Request::Summary(action, source, total, output) => {
                let result = crate::private_review::summary(
                    review, session, events, &action, &source, total, output,
                )
                .await;
                if publish(result.map_or(State::Rejected, State::Notice))
                    .await
                    .is_err()
                {
                    break;
                }
                continue;
            }
            Request::Invoke(name, args) => review.run_plugin_action_result(&name, args).await,
            Request::Choose(ticket) => review.activate_plugin_action(ticket).await,
        };
        // Never log the raw service error, retry an uncertain mutation, or disclose arguments.
        let state = reply.map_or(State::Rejected, |v| State::Completed(Box::new(v)));
        if publish(state).await.is_err() {
            break;
        }
    }
}
