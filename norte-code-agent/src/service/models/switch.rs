//! Applies a resolved model switch at an idle session boundary.

use super::{ModelSpec, Service, ServiceError, SessionKey};

impl Service {
    pub(super) async fn set_model_at(
        &self,
        key: &SessionKey,
        nid: norte::SessionId,
        spec: ModelSpec,
    ) -> Result<(), ServiceError> {
        let (current, _, phase) = self.require_record(key)?;
        if current != nid {
            return Err(ServiceError::SessionBusy);
        }
        if phase != norte_code_wire::Phase::Idle {
            return Err(ServiceError::Unsupported(
                "switch the model at a turn boundary",
            ));
        }
        let engine = self.engine(&spec, Some(key))?;
        if engine.session(nid).await?.phase != crate::runtime::Phase::Idle {
            return Err(ServiceError::Unsupported(
                "switch the model at a turn boundary",
            ));
        }
        {
            self.sessions.edit_route(key, nid, |record| {
                record.live.invalidate_summary_route();
                record.durable.spec = Some(spec);
                record.durable.model_selection =
                    norte_code_core::session_stats::ModelSelection::Pinned;
                record.durable.pending_model = None;
            })?;
        }
        self.persist(key).await
    }
}
