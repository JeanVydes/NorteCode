//! Resolve a child result by its durable turn.
use super::{Service, SessionKey};
/// Read the head attested by this turn's terminal checkpoint. A relative offset
/// into the current projected transcript ceases to name a message after compaction.
pub(super) async fn assistant_response_for_turn(
    service: &Service,
    child: &SessionKey,
    turn: u64,
) -> Result<String, crate::ServiceError> {
    let head = service
        .sessions
        .read(child, |r| {
            r.durable
                .turn_boundaries
                .iter()
                .rev()
                .find(|b| b.turn == turn)
                .and_then(|b| b.head)
        })
        .flatten()
        .ok_or_else(|| {
            crate::ServiceError::History(format!(
                "missing committed head for child {child} turn {turn}"
            ))
        })?;
    let node = service.store.node(head).await?;
    Ok(if node.message.role == norte::Role::Assistant {
        node.message.text()
    } else {
        String::new()
    })
}
