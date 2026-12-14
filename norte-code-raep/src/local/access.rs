//! Only explicit Create admits a new root. A lookup never creates a session,
//! claims an owner, activates an import or changes the host lifecycle.
use std::sync::Arc;

use norte_code_agent::Service;
use norte_code_agent::service::{CreateSessionError, InputIdentity};
use norte_code_core::{directory::SessionCreationStore, uploads::UploadIndex};
use norte_code_wire::SessionKey;
use raep_http::auth::AuthError;
use raep_ports::{
    AgentDiscovery, Authentication, Authenticator, Authorization, Authorizer, BoxFuture,
    InvocationContext, RuntimeError, RuntimeFuture, ScopeCheck, SessionAccess,
};
use raep_types::{
    AgentDescriptor, AgentId, Principal, ResourceRef, Scope, SessionId, StandardScope, SubjectId,
};
use raep_types_v2 as raep_types;

use crate::{HostConfig, runtime::AgentRuntime};

#[derive(Clone)]
pub(super) enum Target {
    Managed(Arc<dyn SessionCreationStore>),
    #[cfg(test)]
    Root(SessionId, SubjectId),
    #[cfg(test)]
    Fixture,
}

pub(crate) fn valid_bearer(credential: &str) -> bool {
    !credential.is_empty()
        && credential.len() <= 8192
        && credential.bytes().all(|b| b.is_ascii_graphic())
}

#[derive(Clone)]
pub(super) struct ExistingSessions {
    service: Arc<Service>,
    reads: Arc<[norte_code_plugin_host::PreparedAction]>,
    pub(super) config: Arc<HostConfig>,
    uploads: Arc<dyn UploadIndex>,
    agent: AgentId,
    target: Target,
}

impl ExistingSessions {
    pub(super) fn new(
        runtime: &AgentRuntime,
        config: Arc<HostConfig>,
        uploads: Arc<dyn UploadIndex>,
        target: Target,
    ) -> Result<Self, RuntimeError> {
        let agent =
            AgentId::new(runtime.default_agent()).map_err(|_| RuntimeError::InvalidIdentifier)?;
        if config.agent_id != agent.as_str() || runtime.service.config().id != agent.as_str() {
            return Err(RuntimeError::Conflict {
                reason: "default agent does not match the configured host".into(),
            });
        }
        Ok(Self {
            service: Arc::clone(&runtime.service),
            reads: runtime.reads.clone(),
            config,
            uploads,
            target,
            agent,
        })
    }

    pub(super) fn managed(&self) -> bool {
        matches!(self.target, Target::Managed(_))
    }

    pub(super) fn permits_control(&self) -> bool {
        match self.target {
            Target::Managed(_) => true,
            #[cfg(test)]
            Target::Root(..) => false,
            #[cfg(test)]
            Target::Fixture => true,
        }
    }

    // Authentication precedes this check. The owner index has no tenant
    // dimension, so a tenant-qualified identity can never match a bare name.
    pub(super) fn known(&self, principal: &Principal) -> bool {
        principal.tenant.is_none()
            && self
                .config
                .auth_principals
                .values()
                .any(|name| name == principal.subject.as_str())
    }

    fn visible_session(&self, key: &SessionKey) -> bool {
        // A custom definition can share the default profile's anchor without
        // being the public agent. Also exclude fixed work and suspended imports.
        self.service.config().id == self.agent.as_str()
            && !self.service.has_bound_agent_definition(key)
            && !self.service.has_fixed_execution_ceiling(key)
            && !self.service.session_imported_suspended(key)
            && self
                .service
                .stored_agent_profile(key)
                .flatten()
                .is_some_and(|id| {
                    if self.managed() {
                        self.service.configured_profile(&id).is_some()
                    } else {
                        id == self.agent.as_str()
                    }
                })
    }
}

impl AgentDiscovery for ExistingSessions {
    fn discover<'a>(&'a self, principal: &'a Principal) -> RuntimeFuture<'a, Vec<AgentDescriptor>> {
        Box::pin(async move {
            if !self.known(principal) {
                return Ok(Vec::new());
            }
            if self.managed() {
                return self.directory(principal).await;
            }
            let profile = self.service.config();
            if profile.id != self.agent.as_str() {
                return Ok(Vec::new());
            }
            Ok(vec![AgentDescriptor {
                id: self.agent.clone(),
                name: profile.name,
                description: None,
                resources: Vec::new(),
            }])
        })
    }
}

impl SessionAccess for ExistingSessions {
    fn exists<'a>(
        &'a self,
        principal: &'a Principal,
        session: &'a SessionId,
    ) -> RuntimeFuture<'a, bool> {
        Box::pin(async move {
            if !self.known(principal) {
                return Ok(false);
            }
            let eligible = match &self.target {
                Target::Managed(_) => true,
                #[cfg(test)]
                Target::Root(root, owner) => root == session && owner == &principal.subject,
                #[cfg(test)]
                Target::Fixture => true,
            };
            if !eligible {
                return Ok(false);
            }
            let owner = self
                .uploads
                .session_owner(session.as_str())
                .await
                .map_err(|_| RuntimeError::Failed {
                    message: "session ownership unavailable".into(),
                    retryable: false,
                })?;
            Ok(owner.as_deref() == Some(principal.subject.as_str())
                && self.visible_session(&SessionKey::new(session.as_str())))
        })
    }

    fn create<'a>(
        &'a self,
        ctx: &'a InvocationContext,
        agent: &'a AgentId,
    ) -> RuntimeFuture<'a, SessionId> {
        Box::pin(async move {
            let store = match &self.target {
                Target::Managed(store) => Some(store),
                #[cfg(test)]
                _ => None,
            }
            .ok_or(RuntimeError::Unsupported)?;
            if !self.known(ctx.principal())
                || !matches!(ctx.key().resource(), ResourceRef::Agent(bound) if bound == agent)
                || self.service.configured_profile(agent.as_str()).is_none()
            {
                return Err(RuntimeError::NotFound);
            }
            let identity = InputIdentity {
                issuer: ctx.principal().subject.as_str().to_owned(),
                invocation: ctx.invocation().as_str().to_owned(),
                fingerprint: *ctx.fingerprint().as_bytes(),
            };
            let key = self
                .service
                .start_owned_session(agent.as_str().to_owned(), identity, store.as_ref())
                .await
                .map_err(create_error)?;
            let id = SessionId::new(key.as_str()).map_err(|_| uncertain())?;
            if !self
                .exists(ctx.principal(), &id)
                .await
                .map_err(|_| uncertain())?
                || self.service.stored_agent_profile(&key).flatten().as_deref()
                    != Some(agent.as_str())
            {
                return Err(uncertain());
            }
            Ok(id)
        })
    }

    fn close<'a>(
        &'a self,
        _ctx: &'a InvocationContext,
        _session: &'a SessionId,
    ) -> RuntimeFuture<'a, ()> {
        Box::pin(async { Err(RuntimeError::Unsupported) })
    }
}

mod auth;

fn uncertain() -> RuntimeError {
    RuntimeError::OutcomeUnknown {
        message: "session creation requires reconciliation".into(),
    }
}

fn create_error(error: CreateSessionError) -> RuntimeError {
    match error {
        CreateSessionError::Conflict => RuntimeError::Conflict {
            reason: "session creation conflict".into(),
        },
        CreateSessionError::Denied => RuntimeError::NotFound,
        CreateSessionError::OutcomeUnknown => uncertain(),
        CreateSessionError::Capacity => RuntimeError::Failed {
            message: "session creation capacity unavailable".into(),
            retryable: false,
        },
    }
}

mod discovery;

mod history;
mod reads;
