//! Checked access to one invocation's request context, never a raw SDK layer.
use super::{ExtensionError, Operations, PluginCapability};
use norte_code_plugin_api::context_projection::{
    ContextProjectionPort, ProjectionProposal, ScopedContextSnapshot,
};
use std::sync::Arc;

impl Operations<'_> {
    fn check_context(&self) -> Result<(), ExtensionError> {
        self.check(Some(PluginCapability::ReadHistory))?;
        self.check(Some(PluginCapability::ReadContext))
    }
}

#[async_trait::async_trait]
impl ContextProjectionPort for Operations<'_> {
    async fn snapshot(&self) -> Result<ScopedContextSnapshot, ExtensionError> {
        self.charge()?;
        self.check_context()?;
        let epoch = self.generation.epoch().ok_or(ExtensionError::Revoked)?;
        let snap = self
            .service
            .context_snapshot(&self.session, &self.owner, epoch)
            .await?;
        self.check_context()?;
        Ok(snap)
    }
    async fn activate(&self, proposal: ProjectionProposal) -> Result<u64, ExtensionError> {
        self.charge()?;
        self.check_context()?;
        self.check(Some(PluginCapability::ActivateContext))?;
        let epoch = self.generation.epoch().ok_or(ExtensionError::Revoked)?;
        let generation = self.generation.clone();
        let weak = Arc::downgrade(&self.service);
        let (key, owner, revision) = (self.session.clone(), self.owner.clone(), self.revision);
        let current = Arc::new(move || {
            let permit = generation.admit().ok()?;
            weak.upgrade()
                .is_some_and(|service| {
                    [
                        PluginCapability::ReadHistory,
                        PluginCapability::ReadContext,
                        PluginCapability::ActivateContext,
                    ]
                    .into_iter()
                    .all(|c| service.permits_extension_operation(&key, &owner, c, revision))
                })
                .then_some(permit)
        });
        self.service
            .activate_context(
                &self.session,
                &self.owner,
                epoch,
                proposal,
                || {
                    self.check_context()?;
                    self.admit(Some(PluginCapability::ActivateContext))
                },
                current,
            )
            .await
    }
}
