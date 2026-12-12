//! A fully trusted inference extension sees the full prepared request, but its downstream
//! continuation is still host-owned, scoped, single-use and bounded by the original policy.
use norte::layer::Continuation;
use norte::{Error, Layer, LayerContext, ModelRequest, ModelStream, Result};
use norte_code_plugin_host::GenerationLease;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(super) struct GrantedLayer {
    pub(super) inner: Arc<dyn Layer>,
    pub(super) generation: GenerationLease,
    pub(super) current: Arc<dyn Fn() -> bool + Send + Sync>,
}

#[cfg(test)]
#[path = "../../../tests/unit/scoped_inference.rs"]
mod tests;

fn refused() -> Error {
    Error::InvalidInput(
        "inference extension is no longer authorized or exceeded its request boundary".into(),
    )
}

struct Once<'a> {
    next: &'a dyn Continuation,
    context: &'a LayerContext,
    original: &'a ModelRequest,
    layer: &'a GrantedLayer,
    used: AtomicBool,
    forwarded: std::sync::Mutex<Option<ModelStream>>,
}

fn within_bounds(original: &ModelRequest, candidate: &ModelRequest) -> bool {
    let mut settings = candidate.params.clone();
    let output = settings.max_output_tokens;
    settings.max_output_tokens = original.params.max_output_tokens;
    // Routing, effective context and tool availability each have their own, scoped
    // authority. A raw SDK layer cannot silently make those decisions again here.
    settings == original.params
        && output != Some(0)
        && original
            .params
            .max_output_tokens
            .is_none_or(|max| output.is_some_and(|n| n <= max))
        && candidate.model == original.model
        && candidate.messages == original.messages
        && candidate.tools == original.tools
        && candidate.reasoning == original.reasoning
        && candidate.cache_boundaries == original.cache_boundaries
        && candidate.limits == original.limits
        && candidate.extensions == original.extensions
}

#[async_trait::async_trait]
impl Continuation for Once<'_> {
    async fn call(&self, ctx: &LayerContext, request: ModelRequest) -> Result<ModelStream> {
        if self.used.swap(true, Ordering::AcqRel)
            || ctx.session != self.context.session
            || ctx.turn != self.context.turn
            || !within_bounds(self.original, &request)
        {
            return Err(refused());
        }
        let _permit = self.layer.generation.admit().map_err(|_| refused())?;
        if !(self.layer.current)() {
            return Err(refused());
        }
        let stream = self.next.call(self.context, request).await?;
        *self.forwarded.lock().map_err(|_| refused())? = Some(stream);
        // The layer may gate or narrow a request, not substitute provider receipts.
        Ok(Box::pin(futures_util::stream::empty()))
    }
}

#[async_trait::async_trait]
impl Layer for GrantedLayer {
    fn name(&self) -> &str {
        self.inner.name()
    }
    async fn wrap(
        &self,
        ctx: &LayerContext,
        request: ModelRequest,
        next: &dyn Continuation,
    ) -> Result<ModelStream> {
        let _permit = self.generation.admit().map_err(|_| refused())?;
        if !(self.current)() {
            return Err(refused());
        }
        let continuation = Once {
            next,
            context: ctx,
            original: &request,
            layer: self,
            used: false.into(),
            forwarded: std::sync::Mutex::new(None),
        };
        drop(self.inner.wrap(ctx, request.clone(), &continuation).await?);
        let stream = continuation
            .forwarded
            .into_inner()
            .map_err(|_| refused())?
            .ok_or_else(refused)?;
        let generation = self.generation.clone();
        let current = self.current.clone();
        use futures_util::StreamExt as _;
        // The generation is not pinned for the lifetime of an idle/abandoned stream;
        // if it retires, abandon its stream before exposing another event to the engine.
        Ok(Box::pin(futures_util::stream::try_unfold(
            stream,
            move |mut stream| {
                let generation = generation.clone();
                let current = current.clone();
                async move {
                    if !generation.active() || !current() {
                        return Err(refused());
                    }
                    let next = stream.next().await.transpose()?;
                    if !generation.active() || !current() {
                        return Err(refused());
                    }
                    Ok(next.map(|event| (event, stream)))
                }
            },
        )))
    }
}
