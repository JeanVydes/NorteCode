//! A tool registry may be built before the host is installed; this weak port
//! acquires only the child-run operation for the actual duration of its call.
use super::delegation::ports::{Binding, connected};
use super::subagents::{SubagentOutcome, SubagentRequest, SubagentRunner};
use std::sync::Arc;

#[async_trait::async_trait]
impl SubagentRunner for Binding<dyn SubagentRunner> {
    async fn run(
        self: Arc<Self>,
        request: SubagentRequest,
        cancel: Arc<norte::Cancellation>,
    ) -> SubagentOutcome {
        let Some(host) = connected(&self) else {
            return SubagentOutcome {
                text: "subagent: no runner installed".into(),
                is_error: true,
                child: None,
                output_schema_valid: None,
            };
        };
        host.run(request, cancel).await
    }
}
