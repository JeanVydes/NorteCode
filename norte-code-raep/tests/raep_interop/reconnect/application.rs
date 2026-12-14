//! A held consumer must fence the terminal ACK, not the earlier assembler ACKs.
use super::{Binding, ContentPart, Control, Frame, Mark, Result, StreamPosition, Tap, consumer};
use norte_code_client::prompt::{PromptError, existing_text_at_with_application};
use raep_types_v2::{Message, Observed};
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::oneshot;

#[derive(Clone, Default)]
pub(super) struct Acks(Arc<Mutex<Vec<StreamPosition>>>);

impl Acks {
    // Record attempts before forwarding, including any that the router rejects.
    pub(super) fn observe(&self, frame: &Frame) -> bool {
        if let Frame::Control(control) = frame
            && let Control::Ack(ack) = &control.message
        {
            let mut log = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            assert!(log.len() < super::TRACE_LIMIT);
            log.push(ack.position.clone());
            return true;
        }
        false
    }

    fn positions(&self) -> Vec<StreamPosition> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

#[cfg(unix)]
impl Tap {
    // Observe both releases even if the notifications coalesce before polling.
    pub(in super::super) async fn wait_for_release(&self) -> Result<()> {
        loop {
            self.release.notified().await;
            let log = self.trace.lock().unwrap_or_else(PoisonError::into_inner);
            let [.., Mark::Completed(terminal, _), Mark::Released] = log.as_slice() else {
                continue;
            };
            let positions = self.acks.positions();
            let Some((last, prefix)) = positions.split_last() else {
                return Err("missing terminal ACK".into());
            };
            if last != terminal
                || prefix.iter().any(|p| {
                    p.stream != terminal.stream || p.sequence.get() >= terminal.sequence.get()
                })
            {
                return Err("wrong or repeated terminal ACK".into());
            }
            return Ok(());
        }
    }
}

fn pending(tap: &Tap, answer: &Observed<Message>) -> Result<(StreamPosition, Vec<StreamPosition>)> {
    let log = tap.trace.lock().unwrap_or_else(PoisonError::into_inner);
    let [
        ..,
        Mark::Closed(closed, execution, message),
        Mark::Completed(terminal, settled),
    ] = log.as_slice()
    else {
        return Err("expected a settled message before application".into());
    };
    assert_eq!(execution, settled);
    assert_eq!(execution, &answer.execution);
    assert_eq!(message, &answer.value.id);
    assert_eq!(
        answer.value.content.as_slice(),
        &[ContentPart::Text(consumer::REPLY.into())]
    );
    let positions = tap.acks.positions();
    assert_eq!(positions.last(), Some(closed));
    assert!(
        positions
            .iter()
            .all(|p| p.stream == terminal.stream && p.sequence.get() < terminal.sequence.get())
    );
    Ok((terminal.clone(), positions))
}

#[tokio::test]
async fn terminal_ack_requires_the_application_receipt_after_http_resume() -> Result<()> {
    for applied in [true, false] {
        let tap = Tap::default();
        super::super::run(
            consumer::Binding::HttpSse,
            async |endpoint, _, session| {
                let (present, ready) = oneshot::channel();
                let (release, decision) = oneshot::channel();
                let exchange = existing_text_at_with_application(
                    endpoint,
                    Binding::HttpSse,
                    session,
                    consumer::PROMPT,
                    move |answer| async move {
                        present.send(answer).is_ok() && decision.await.unwrap_or(false)
                    },
                );
                tokio::pin!(exchange);
                let answer = tokio::select! {
                    result = ready => result?,
                    _ = &mut exchange => return Err("exchange finished before application".into()),
                };
                let (terminal, mut expected) = pending(&tap, &answer)?;
                let requests = tap.requests();
                release
                    .send(applied)
                    .map_err(|_| "application receiver dropped")?;
                let result = exchange.await;
                if applied {
                    assert_eq!(result?, answer);
                    expected.push(terminal);
                } else {
                    assert_eq!(result, Err(PromptError::OutcomeUnknown));
                }
                assert_eq!(tap.acks.positions(), expected);
                // Only the terminal ACK (if applied) and final DELETE remain.
                assert_eq!(
                    tap.requests().checked_sub(requests),
                    Some(if applied { 2 } else { 1 })
                );
                let (execution, message) = tap.observed(session)?;
                assert_eq!(execution, answer.execution);
                assert_eq!(message, answer.value.id);
                Ok(message)
            },
            |app| tap.install(app),
        )
        .await?;
    }
    Ok(())
}
