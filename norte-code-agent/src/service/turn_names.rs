//! A public turn id is an opaque address; the runtime number is only an ordinal.
//! Persist it on the same intent and terminal boundary that certify the turn.
use super::{EventStream, Service, ServiceError};
use norte_code_core::session_stats::{PublicTurnId, TurnBoundary};
use norte_code_wire::{ClientRequest, ClientRequestKind, SessionKey};
use std::sync::Arc;

pub(crate) struct TurnOrigin {
    pub(in crate::service) request: u64,
    pub(in crate::service) name: Option<PublicTurnId>,
    pub(in crate::service) pending_report: Option<String>,
    pub(in crate::service) window: Option<Arc<super::turn::observations::Window>>,
}

impl From<u64> for TurnOrigin {
    fn from(request: u64) -> Self {
        Self {
            request,
            name: None,
            pending_report: None,
            window: None,
        }
    }
}

impl From<(u64, Option<PublicTurnId>)> for TurnOrigin {
    fn from((request, name): (u64, Option<PublicTurnId>)) -> Self {
        Self {
            request,
            name,
            pending_report: None,
            window: None,
        }
    }
}

impl TurnOrigin {
    pub(in crate::service) fn for_report(request: u64, report: Option<String>) -> Self {
        Self {
            request,
            name: None,
            pending_report: report,
            window: None,
        }
    }

    /// Called under the actual session admission: another turn may have consumed
    /// the report while this one waited. In that case there is no new turn at all.
    pub(in crate::service) fn needed(&self, service: &Service, key: &SessionKey) -> bool {
        self.pending_report.as_ref().is_none_or(|id| {
            service
                .sessions
                .read(key, |r| service.steering.is_pending(r.id(), id))
                .unwrap_or(false)
        })
    }
}

fn legacy_number(id: &str) -> Option<u64> {
    let raw = id.strip_prefix("turn_").unwrap_or(id);
    let number: u64 = raw.parse().ok()?;
    (raw == number.to_string()).then_some(number)
}

fn matches(boundary: &TurnBoundary, id: &str) -> bool {
    boundary.public_id.as_ref().map_or_else(
        || legacy_number(id) == Some(boundary.turn),
        |name| name.as_str() == id,
    )
}

/// Read persisted names first. The numeric compatibility cursor is meaningful
/// only for an explicitly unnamed historical row, never as a second live ID.
fn resolve<'a>(
    id: &str,
    rows: impl Iterator<Item = (u64, Option<&'a PublicTurnId>)>,
) -> Option<u64> {
    let legacy = legacy_number(id);
    let mut fallback = None;
    for (number, name) in rows {
        match name {
            Some(name) if name.as_str() == id => return Some(number),
            None if Some(number) == legacy => fallback = Some(number),
            _ => {}
        }
    }
    fallback
}

pub(in crate::service) fn select_public_id(
    prior: &[TurnBoundary],
    archived: &[norte_code_core::session_stats::RewoundItem],
    turn: u64,
    requested: Option<PublicTurnId>,
) -> Result<PublicTurnId, ServiceError> {
    let occupied = |id: &str| {
        prior.iter().any(|b| matches(b, id))
            || archived.iter().any(|item| {
                item.public_id.as_ref().map_or_else(
                    || legacy_number(id) == Some(item.turn),
                    |name| name.as_str() == id,
                )
            })
    };
    if let Some(requested) = requested {
        return if occupied(requested.as_str()) {
            Err(ServiceError::History(
                "turn id already used in this session".into(),
            ))
        } else {
            Ok(requested)
        };
    }
    let mut candidate = format!("turn_{turn}");
    while occupied(&candidate) {
        candidate = uuid::Uuid::new_v4().to_string();
    }
    PublicTurnId::new(candidate).map_err(|error| ServiceError::History(error.to_string()))
}

impl Service {
    /// Executes a command without a caller-supplied turn identity.
    ///
    /// # Errors
    /// Returns the admission or dispatch failure of the underlying command.
    pub async fn submit(
        self: &Arc<Self>,
        request: ClientRequest,
    ) -> Result<EventStream, ServiceError> {
        self.dispatch_request(request, None).await
    }

    /// Admits one client input with its public identity as part of the durable turn intent.
    ///
    /// # Errors
    /// Rejects non-input commands, reused identities, or normal admission failures.
    pub async fn submit_named_input(
        self: &Arc<Self>,
        request: ClientRequest,
        id: PublicTurnId,
    ) -> Result<EventStream, ServiceError> {
        if !matches!(request.kind, ClientRequestKind::SendMessage { .. }) {
            return Err(ServiceError::Unsupported(
                "only a new input can name its turn",
            ));
        }
        self.dispatch_request(request, Some(id)).await
    }

    /// Looks up an actual ordinal solely within the named session's live or terminal records.
    pub fn public_turn_id(&self, key: &SessionKey, turn: u64) -> Option<PublicTurnId> {
        self.sessions
            .read(key, |r| {
                if r.durable.pending_terminal_turn == Some(turn) {
                    return r.durable.pending_public_id.clone();
                }
                let v = &r.durable.turn_boundaries;
                if let Some(b) = v
                    .get(v.partition_point(|b| b.turn < turn))
                    .filter(|b| b.turn == turn)
                {
                    return b
                        .public_id
                        .clone()
                        .or_else(|| PublicTurnId::new(format!("turn_{turn}")).ok());
                }
                r.durable
                    .rewound_history
                    .iter()
                    .find(|item| item.turn == turn)
                    .and_then(|item| {
                        item.public_id
                            .clone()
                            .or_else(|| PublicTurnId::new(format!("turn_{turn}")).ok())
                    })
            })
            .flatten()
    }

    /// Resolves the identity of an archived turn only for explicit rewind-inclusive history.
    pub fn archived_turn_number(&self, key: &SessionKey, id: &str) -> Option<u64> {
        self.sessions
            .read(key, |r| {
                resolve(
                    id,
                    r.durable
                        .rewound_history
                        .iter()
                        .map(|row| (row.turn, row.public_id.as_ref())),
                )
            })
            .flatten()
    }

    /// Resolves a public name for a retained, completed turn. Only old, explicitly
    /// unnamed boundaries recognize the historical turn-number cursor.
    pub fn history_turn_number(&self, key: &SessionKey, id: &str) -> Option<u64> {
        self.sessions
            .read(key, |r| {
                resolve(
                    id,
                    r.durable
                        .turn_boundaries
                        .iter()
                        .map(|row| (row.turn, row.public_id.as_ref())),
                )
            })
            .flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixed_history_prefers_an_exact_modern_name_over_an_old_cursor() {
        let numeric = PublicTurnId::new("1").expect("public ID");
        assert_eq!(
            resolve("1", [(1, None), (2, Some(&numeric))].into_iter()),
            Some(2)
        );
        assert_eq!(
            resolve("turn_1", [(1, None), (2, Some(&numeric))].into_iter()),
            Some(1)
        );
    }
}
