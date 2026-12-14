//! Original process-local authority and retirement signal. Neither is persisted.
use super::{Arc, CallId, ChildWork, CompletionAuthority, PluginId, SessionKey};
pub(in crate::service) struct FixedCancellation {
    pub(super) cancel: Arc<norte::Cancellation>,
    pub(super) withdrawn: futures_util::future::BoxFuture<'static, ()>,
}
impl FixedCancellation {
    pub(in crate::service) fn new(
        cancel: Arc<norte::Cancellation>,
        withdrawn: impl Future<Output = ()> + Send + 'static,
    ) -> Self {
        Self {
            cancel,
            withdrawn: Box::pin(withdrawn),
        }
    }
}
impl From<Arc<norte::Cancellation>> for FixedCancellation {
    fn from(cancel: Arc<norte::Cancellation>) -> Self {
        Self::new(cancel, std::future::pending())
    }
}

pub(super) struct Request {
    pub(super) parent: SessionKey,
    pub(super) owner: PluginId,
    pub(super) work: ChildWork,
    pub(super) system: Arc<str>,
    pub(super) task: Arc<str>,
    pub(super) model: crate::ModelSpec,
    pub(super) revision: u64,
    pub(super) call: CallId,
    pub(super) authorize: CompletionAuthority,
    pub(super) cancel: Arc<norte::Cancellation>,
}
