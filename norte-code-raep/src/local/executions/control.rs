//! Execution control is authorized only by the test binding: RAEP serializes controller replacement with reservation,
//! not with the later runtime call. An already admitted signal may therefore
//! race takeover. `InvocationContext` has no attachment generation to recheck.
//! Replay of a cancellation receipt is limited to this volatile RAEP journal.
use super::{Executions, Retained};
use norte_code_wire::SessionKey;
use raep_ports::{
    Authorization, Authorizer, BoxFuture, InvocationContext, RuntimeError, ScopeCheck,
    SessionAccess,
};
use raep_types_v2::{ExecutionId, Principal, ResourceRef, Scope, StandardScope};
use std::sync::Arc;

impl Executions {
    // The only index is the one populated by the host's acceptance callback.
    // No map guard survives the ownership check or the call into the host.
    pub(super) async fn owned(
        &self,
        principal: &Principal,
        execution: &ExecutionId,
    ) -> Result<Option<Arc<Retained>>, RuntimeError> {
        let retained = match self.lookup(execution) {
            Ok(Some(bound)) if &bound.principal == principal => bound,
            Ok(_) | Err(RuntimeError::InvalidIdentifier) => return Ok(None),
            Err(error) => return Err(error),
        };
        Ok(self
            .sessions
            .exists(principal, &retained.session)
            .await?
            .then_some(retained))
    }

    // Only the volatile test fixture exercises cancellation races. Local
    // reopening must not expose execution control or replay such a request.
    fn permits_control(&self) -> bool {
        !self.sessions.is_restricted_root()
    }

    pub(super) async fn request_cancel(
        &self,
        ctx: &InvocationContext,
        execution: &ExecutionId,
    ) -> Result<(), RuntimeError> {
        if !self.permits_control() {
            return Err(RuntimeError::Unsupported);
        }
        if !matches!(ctx.key().resource(), ResourceRef::Execution(id) if id == execution) {
            return Err(RuntimeError::NotFound);
        }
        let bound = self
            .owned(ctx.principal(), execution)
            .await?
            .ok_or(RuntimeError::NotFound)?;
        let session = SessionKey::new(bound.session.as_str());
        if !self
            .service
            .request_observed_cancel(&session, &bound.reader)
        {
            return Err(RuntimeError::Conflict {
                reason: "execution is not running".into(),
            });
        }
        // Only a request receipt. Settlement still comes from the host reader.
        Ok(())
    }
}

impl Authorizer for Executions {
    type Error = RuntimeError;

    fn authorize<'a>(
        &'a self,
        principal: &'a Principal,
        check: &'a ScopeCheck,
    ) -> BoxFuture<'a, Result<Authorization, Self::Error>> {
        // No extension contract. Steer shares this scope, but this router
        // negotiates no Steering capability and installs no steering port.
        let ScopeCheck {
            scope: Scope::Standard(StandardScope::Control),
            resource: ResourceRef::Execution(execution),
            operation: None,
        } = check
        else {
            return self.sessions.authorize(principal, check);
        };
        Box::pin(async move {
            Ok(
                if self.permits_control() && self.owned(principal, execution).await?.is_some() {
                    Authorization::Allowed
                } else {
                    Authorization::Denied {
                        reason: "access denied".into(),
                    }
                },
            )
        })
    }
}
