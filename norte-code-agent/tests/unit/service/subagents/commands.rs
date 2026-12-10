//! A read-only tool can be wired to just one operation without constructing
//! an engine, accessing a provider or granting the ability to send commands.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Default)]
struct ReadOnly(AtomicUsize);

#[async_trait::async_trait]
impl ChildCommand<ListArgs> for ReadOnly {
    async fn execute(
        self: Arc<Self>,
        _: &ToolContext,
        args: ListArgs,
    ) -> norte::Result<ToolOutput> {
        self.0.fetch_add(args.limit.unwrap_or(1), Ordering::Relaxed);
        Ok(ToolOutput::text("fixture children"))
    }
}

#[tokio::test]
async fn adapter_uses_only_its_bound_command_and_does_not_own_its_host() {
    let slot = Arc::default();
    let list = ListAgents::new(Arc::clone(&slot));
    let context = ToolContext::new().with_session(norte::SessionId::new());
    let args = || ListArgs {
        state: None,
        limit: Some(3),
    };
    assert!(
        list.call_with_context(&context, args())
            .await
            .unwrap()
            .is_error
    );
    let provider = Arc::new(ReadOnly::default());
    bind(
        &slot,
        &(provider.clone() as Arc<dyn ChildCommand<ListArgs>>),
    );
    let other = Arc::new(ReadOnly::default());
    bind(&slot, &(other.clone() as Arc<dyn ChildCommand<ListArgs>>));
    assert!(
        !list
            .call_with_context(&context, args())
            .await
            .unwrap()
            .is_error
    );
    assert_eq!(provider.0.load(Ordering::Relaxed), 3);
    assert_eq!(
        other.0.load(Ordering::Relaxed),
        0,
        "cannot silently replace a capability"
    );
    drop(provider);
    assert!(
        list.call_with_context(&context, args())
            .await
            .unwrap()
            .is_error
    );
}
