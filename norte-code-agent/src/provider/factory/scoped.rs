//! One local vendor transport for one explicitly admitted HTTP dispatch.
//! Private host-only path. No extension can mint a permit.
use norte::http::{HttpRequest, HttpTransport, port::TransportFuture};
use std::sync::{Arc, Mutex};

pub(super) struct Scoped<F> {
    inner: Arc<dyn HttpTransport>,
    admission: Mutex<Option<F>>,
}

impl<F> Scoped<F> {
    pub(super) fn new(inner: Arc<dyn HttpTransport>, admission: F) -> Self {
        Self {
            inner,
            admission: Mutex::new(Some(admission)),
        }
    }
}

impl<F, G> HttpTransport for Scoped<F>
where
    F: FnOnce() -> Option<G> + Send + 'static,
    G: Send + 'static,
{
    fn send(&self, request: HttpRequest) -> TransportFuture<'_> {
        Box::pin(async move {
            // Take at first poll, before touching the downstream transport; never hold the lock across IO.
            let issue = self.admission.lock().ok().and_then(|mut slot| slot.take());
            let _permit = issue.and_then(|grant| grant()).ok_or_else(|| {
                norte::Error::InvalidInput("provider dispatch not authorized".into())
            })?;
            self.inner.send(request).await
        })
    }
}

/// One original host grant, shared even if a turn tries to build a second model.
#[derive(Clone)]
pub(crate) struct NativeGrant {
    permission: Arc<Mutex<Option<Check>>>,
    shape: Arc<Shape>,
}
type Check = Box<dyn FnOnce() -> Option<Box<dyn Send>> + Send>;
struct Shape {
    system: Arc<str>,
    task: Arc<str>,
    spec: super::ModelSpec,
}
impl NativeGrant {
    pub(crate) fn new(
        system: impl Into<Arc<str>>,
        task: impl Into<Arc<str>>,
        spec: super::ModelSpec,
        check: impl FnOnce() -> Option<Box<dyn Send>> + Send + 'static,
    ) -> Self {
        Self {
            permission: Arc::new(Mutex::new(Some(Box::new(check)))),
            shape: Arc::new(Shape {
                system: system.into(),
                task: task.into(),
                spec,
            }),
        }
    }
    pub(super) fn pinned(&self, s: &super::ModelSpec) -> bool {
        self.shape.spec.same_fixed_route(s)
    }
    pub(crate) fn retire(&self) {
        if let Ok(mut slot) = self.permission.lock() {
            drop(slot.take());
        }
    }
    pub(super) fn admit(&self) -> Option<Box<dyn Send>> {
        let issue = self.permission.lock().ok()?.take()?;
        issue()
    }
}
pub(super) struct CheckedModel(pub(super) Arc<dyn norte::Model>, pub(super) NativeGrant);
#[async_trait::async_trait]
impl norte::Model for CheckedModel {
    fn reference(&self) -> &norte::ModelRef {
        self.0.reference()
    }
    fn capabilities(&self) -> &norte::GenerationCapabilities {
        self.0.capabilities()
    }
    fn continuity(&self) -> &dyn norte::ContinuityAdapter {
        self.0.continuity()
    }
    async fn stream(&self, r: norte::ModelRequest) -> norte::Result<norte::ModelStream> {
        let matches = |m: &norte::Message, role, text| {
            m.role == role && m.parts == [norte::Part::Text(norte::TextPart::new(text))]
        };
        if !matches!(r.messages.as_slice(),[sys,user] if matches(sys,norte::Role::System,self.1.shape.system.as_ref())&&matches(user,norte::Role::User,self.1.shape.task.as_ref()))
            || r.extensions
                .keys()
                .any(|k| k != &norte::model::SESSION_EXTENSION)
            || !r.tools.is_empty()
            || &r.model != self.reference()
        {
            return Err(norte::Error::InvalidInput(
                "fixed operator input no longer matches".into(),
            ));
        }
        self.0.stream(r).await
    }
}
impl std::fmt::Debug for NativeGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NativeGrant([opaque])")
    }
}
