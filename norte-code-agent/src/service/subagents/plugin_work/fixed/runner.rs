//! Bind one dispatch to the ordinary child runner; retire unused permission on drop.
use super::{Arc, Service, SubagentOutcome, SubagentRequest, SubagentRunner};
pub(super) struct FixedRunner {
    pub(super) service: Arc<Service>,
    pub(super) grant: crate::provider::NativeGrant,
}
impl Drop for FixedRunner {
    fn drop(&mut self) {
        self.grant.retire();
    }
}
#[async_trait::async_trait]
impl SubagentRunner for FixedRunner {
    async fn run(
        self: Arc<Self>,
        request: SubagentRequest,
        cancel: Arc<norte::Cancellation>,
    ) -> SubagentOutcome {
        self.service
            .clone()
            .run_admitted_child(request, cancel, Some(self.grant.clone()))
            .await
    }
}
