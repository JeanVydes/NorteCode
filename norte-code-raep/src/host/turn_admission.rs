use raep_types::Envelope;
use serde_json::Value;
use tokio::sync::oneshot;

use super::HostError;

type Outcome = Result<Vec<Envelope<Value>>, HostError>;

#[derive(Default)]
pub(crate) struct TurnAdmission(Option<oneshot::Sender<Outcome>>);

impl TurnAdmission {
    pub(crate) fn new(reply: oneshot::Sender<Outcome>) -> Self {
        Self(Some(reply))
    }

    pub(crate) fn accept(&mut self) {
        let _ = self.finish(Ok(Vec::new()));
    }

    // Once the HTTP reply has been sent, further failures belong on the stream.
    pub(crate) fn finish(&mut self, outcome: Outcome) -> Outcome {
        if let Some(reply) = self.0.take() {
            let _ = reply.send(outcome);
            Ok(Vec::new())
        } else {
            outcome
        }
    }
}
