use super::{
    AuthError, Authentication, Authenticator, Authorization, Authorizer, BoxFuture,
    ExistingSessions, Principal, ResourceRef, RuntimeError, Scope, ScopeCheck, SessionAccess,
    StandardScope, SubjectId, valid_bearer,
};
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
                (Scope::Standard(StandardScope::Discover), ResourceRef::Server, Some(id)) => {
                    self.managed()
                        && self.known(principal)
                        && super::reads::matches_id(self, id, None)
                }
                (Scope::Extension(name), ResourceRef::Session(id), Some(contract)) => {
                    self.managed()
                        && name == &contract.name
                        && self.exists(principal, id).await?
                        // The server may return an existing receipt without invoking the handler.
                        && super::reads::matches_id(self, contract, Some(id))
                }
                (Scope::Standard(StandardScope::Discover), ResourceRef::Server, None) => {
                    self.known(principal)
                }
                (Scope::Standard(StandardScope::Control), ResourceRef::Agent(agent), None) => {
                    self.managed()
                        && self.known(principal)
                        && self.service.configured_profile(agent.as_str()).is_some()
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
