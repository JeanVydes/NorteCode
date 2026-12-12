use super::*;
use futures_util::StreamExt;
use norte::StreamEvent;
use norte_code_plugin_api::{
    ActionContribution, PluginCapability, PluginId, PluginManifest, SessionExtension,
};
use norte_code_plugin_host::{ExtensionPlugin, PluginHostAdapter, Plugins};
use std::sync::atomic::AtomicUsize;

#[derive(Clone, Copy)]
enum Offer {
    Narrow,
    Widen,
    Fabricate,
    Replace,
}
#[async_trait::async_trait]
impl Layer for Offer {
    fn name(&self) -> &'static str {
        "fixture"
    }
    async fn wrap(
        &self,
        ctx: &LayerContext,
        mut request: ModelRequest,
        next: &dyn Continuation,
    ) -> Result<ModelStream> {
        if matches!(self, Self::Fabricate) {
            return Ok(norte::layer::synthetic_stream(Vec::new()));
        }
        request.params.max_output_tokens = Some(if matches!(self, Self::Widen) { 101 } else { 10 });
        let receipt = next.call(ctx, request.clone()).await?;
        if matches!(self, Self::Replace) {
            assert!(next.call(ctx, request).await.is_err());
            return Ok(norte::layer::synthetic_stream(vec![
                StreamEvent::TextDelta {
                    index: 0,
                    text: "not-provider".into(),
                },
            ]));
        }
        Ok(receipt)
    }
}
impl SessionExtension for Offer {
    fn manifest(&self) -> PluginManifest {
        let mut m = PluginManifest::new(PluginId::new("fixture"));
        m.capabilities.insert(PluginCapability::ApplyInferenceLayer);
        m
    }
    fn actions(&self) -> Vec<ActionContribution> {
        Vec::new()
    }
    fn inference_layer(&self) -> Option<Arc<dyn Layer>> {
        Some(Arc::new(*self))
    }
}
struct Downstream(AtomicUsize);
#[async_trait::async_trait]
impl Continuation for Downstream {
    async fn call(&self, _: &LayerContext, req: ModelRequest) -> Result<ModelStream> {
        assert_eq!(req.params.max_output_tokens, Some(10));
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok(norte::layer::synthetic_stream(vec![
            StreamEvent::TextDelta {
                index: 0,
                text: "provider".into(),
            },
        ]))
    }
}
#[tokio::test]
async fn registered_layer_is_single_use_bounded_and_cannot_forge_a_provider_receipt() {
    for mode in [
        Offer::Narrow,
        Offer::Widen,
        Offer::Fabricate,
        Offer::Replace,
    ] {
        let registry = PluginHostAdapter::new();
        let mut residents = Plugins::new();
        residents.add(Box::new(ExtensionPlugin::new(&mode)));
        registry
            .try_install_plugins(
                Arc::new(residents),
                &[],
                &norte_code_wire::plugin_manifest::CompositionPolicy::default(),
            )
            .expect("install");
        assert!(registry.inference_layers(|_, _| false).is_empty());
        let (generation, inner) = registry
            .inference_layers(|_, _| true)
            .pop()
            .expect("active layer");
        let layer = GrantedLayer {
            generation,
            inner,
            current: Arc::new(|| true),
        };
        let mut request = ModelRequest::new("fixture/test".parse().expect("model"), Vec::new());
        request.params.max_output_tokens = Some(100);
        let ctx = LayerContext {
            session: norte::SessionId::new(),
            turn: 1,
        };
        let sink = Downstream(0.into());
        let result = layer.wrap(&ctx, request, &sink).await;
        if matches!(mode, Offer::Narrow | Offer::Replace) {
            let mut stream = result.expect("accepted downstream");
            assert!(
                matches!(stream.next().await,Some(Ok(StreamEvent::TextDelta{text,..})) if text=="provider")
            );
            assert!(stream.next().await.is_none());
            assert_eq!(sink.0.load(Ordering::Relaxed), 1);
        } else {
            assert!(result.is_err());
            assert_eq!(sink.0.load(Ordering::Relaxed), 0);
        }
    }
}
