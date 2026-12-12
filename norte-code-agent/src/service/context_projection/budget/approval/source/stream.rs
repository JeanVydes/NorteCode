use super::E;
use futures_util::StreamExt as _;
use norte::{FinishReason, ModelStream, StreamEvent};
pub(super) async fn collect(mut stream: ModelStream, limit: usize) -> Result<String, E> {
    let mut text = String::new();
    let mut complete = false;
    while let Some(event) = stream.next().await {
        match event.map_err(|_| E::Unavailable)? {
            StreamEvent::TextStart { index: 0 } if text.is_empty() && !complete => {}
            StreamEvent::TextDelta {
                index: 0,
                text: delta,
            } if !complete => {
                if delta.len() > limit.saturating_sub(text.len()) {
                    return Err(E::TooLarge);
                }
                text.push_str(&delta);
            }
            StreamEvent::ResponseMetadata { .. } | StreamEvent::Usage(_) => {}
            StreamEvent::Finish(FinishReason::Stop) if !complete => complete = true,
            _ => return Err(E::Invalid),
        }
    }
    if !complete || text.trim().is_empty() {
        return Err(E::Unavailable);
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn run(events: Vec<StreamEvent>) -> ModelStream {
        Box::pin(futures_util::stream::iter(events.into_iter().map(Ok)))
    }
    fn delta(t: &str) -> StreamEvent {
        StreamEvent::TextDelta {
            index: 0,
            text: t.into(),
        }
    }
    #[tokio::test]
    async fn only_complete_bounded_plain_text_can_become_a_proposal() {
        let end = StreamEvent::Finish(FinishReason::Stop);
        for events in [
            vec![delta("partial")],
            vec![delta("ok"), StreamEvent::Finish(FinishReason::Length)],
            vec![delta("a"), end.clone(), delta("post-end")],
            vec![delta(" "), end.clone()],
        ] {
            assert!(collect(run(events), 20).await.is_err());
        }
        assert_eq!(
            collect(run(vec![delta("é"), end.clone()]), 1).await,
            Err(E::TooLarge)
        );
        assert_eq!(collect(run(vec![delta("é"), end]), 2).await, Ok("é".into()));
    }
}
