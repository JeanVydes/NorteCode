//! Existing named sessions only. A remote lookup never creates a session,
//! claims an owner, activates an import or changes the host lifecycle.
use std::sync::Arc;

use norte_code_agent::Service;
use norte_code_core::uploads::UploadIndex;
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
    Root(SessionId, SubjectId),
    #[cfg(test)]
    Fixture,
}

pub(super) fn valid_bearer(credential: &str) -> bool {
    !credential.is_empty()
        && credential.len() <= 8192
        && credential.bytes().all(|b| b.is_ascii_graphic())
}

#[derive(Clone)]
pub(super) struct ExistingSessions {
    service: Arc<Service>,
    config: Arc<HostConfig>,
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
            config,
            uploads,
            target,
            agent,
        })
    }

    pub(super) fn is_restricted_root(&self) -> bool {
        matches!(self.target, Target::Root(..))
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
            && self.service.stored_agent_profile(key).flatten().as_deref()
                == Some(self.agent.as_str())
    }
}

impl AgentDiscovery for ExistingSessions {
    fn discover<'a>(&'a self, principal: &'a Principal) -> RuntimeFuture<'a, Vec<AgentDescriptor>> {
        Box::pin(async move {
            if !self.known(principal) {
                return Ok(Vec::new());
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
        _ctx: &'a InvocationContext,
        _agent: &'a AgentId,
    ) -> RuntimeFuture<'a, SessionId> {
        Box::pin(async { Err(RuntimeError::Unsupported) })
    }

    fn close<'a>(
        &'a self,
        _ctx: &'a InvocationContext,
        _session: &'a SessionId,
    ) -> RuntimeFuture<'a, ()> {
        Box::pin(async { Err(RuntimeError::Unsupported) })
    }
}

impl Authenticator for ExistingSessions {
    type Error = AuthError;

    fn authenticate<'a>(
        &'a self,
        credential: &'a str,
    ) -> BoxFuture<'a, Result<Authentication, Self::Error>> {
        Box::pin(async move {
            // Match the bearer bounds of the public RAEP network client. The HTTP
            // carrier has already parsed the scheme; the remaining bytes are exact.
            if !valid_bearer(credential) {
                return Err(AuthError::Invalid);
            }
            let name = self
                .config
                .auth_principals
                .get(credential)
                .ok_or(AuthError::Invalid)?;
            let subject = SubjectId::new(name.as_str()).map_err(|_| AuthError::Invalid)?;
            Ok(Authentication {
                principal: Principal {
                    subject,
                    tenant: None,
                },
                expires_at_millis: None,
            })
        })
    }

    fn refresh<'a>(
        &'a self,
        credential: &'a str,
    ) -> BoxFuture<'a, Result<Authentication, Self::Error>> {
        self.authenticate(credential)
    }
}

impl Authorizer for ExistingSessions {
    type Error = RuntimeError;

    fn authorize<'a>(
        &'a self,
        principal: &'a Principal,
        check: &'a ScopeCheck,
    ) -> BoxFuture<'a, Result<Authorization, Self::Error>> {
        Box::pin(async move {
            // RAEP checks the live attachment separately. A session scope does
            // not make unsupported host operations (e.g. close) executable.
            let allowed = match (&check.scope, &check.resource, &check.operation) {
                (Scope::Standard(StandardScope::Discover), ResourceRef::Server, None) => {
                    self.known(principal)
                }
                (
                    Scope::Standard(
                        StandardScope::Observe | StandardScope::Control | StandardScope::Interact,
                    ),
                    ResourceRef::Session(session),
                    None,
                ) => self.exists(principal, session).await?,
                _ => false,
            };
            Ok(if allowed {
                Authorization::Allowed
            } else {
                Authorization::Denied {
                    reason: "access denied".into(),
                }
            })
        })
    }
}
