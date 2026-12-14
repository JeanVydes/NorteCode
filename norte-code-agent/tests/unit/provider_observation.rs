//! Injection does not require a global provider, exporter or network.
use super::{ObservedModels, VendorModels};
use norte::http::{HttpMethod, HttpRequest, HttpTransport, VendorProfile, port::TransportFuture};
use norte::otel::{OtelConfig, Telemetry};
use opentelemetry::trace::{SpanContext, TraceContextExt as _, TraceState, noop::NoopTracer};
use opentelemetry::{
    Context,
    global::BoxedTracer,
    metrics::{MeterProvider as _, NoopMeterProvider},
    trace::{SpanBuilder, Tracer, noop::NoopSpan},
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

struct CountSpans(Arc<AtomicUsize>);

impl Tracer for CountSpans {
    type Span = NoopSpan;
    fn build_with_context(&self, builder: SpanBuilder, _: &Context) -> NoopSpan {
        self.0.fetch_add(1, Ordering::Relaxed);
        let valid = SpanContext::new(
            opentelemetry::TraceId::from(1_u128),
            opentelemetry::SpanId::from(2_u64),
            opentelemetry::TraceFlags::SAMPLED,
            false,
            TraceState::default(),
        );
        NoopTracer::new()
            .build_with_context(builder, &Context::new().with_remote_span_context(valid))
    }
}

struct ClosedTransport;
impl HttpTransport for ClosedTransport {
    fn send(&self, request: HttpRequest) -> TransportFuture<'_> {
        Box::pin(async move {
            assert_eq!(request.default_headers.get("traceparent"), None);
            assert_eq!(request.headers.get("traceparent"), None);
            Err(norte::Error::Other("fixture transport is closed".into()))
        })
    }
}

#[tokio::test]
async fn host_telemetry_observes_an_http_failure_once_without_propagation() {
    let spans = Arc::new(AtomicUsize::new(0));
    let tracer = BoxedTracer::new(Box::new(CountSpans(spans.clone())));
    let meter = NoopMeterProvider::new().meter("local-test");
    let telemetry = Telemetry::new(tracer, &meter, OtelConfig::default());
    let _factory = VendorModels.with_telemetry(telemetry.clone());
    assert_eq!(spans.load(Ordering::Relaxed), 0);
    let profile = VendorProfile::builder()
        .provider("test")
        .wire("test")
        .base_url("https://invalid.example")
        .auth(norte::http::AuthScheme::None)
        .build()
        .expect("observation fixture");
    let request = HttpRequest::on(&profile, HttpMethod::Get, "models").unwrap();
    let fail = ObservedModels(telemetry)
        .wrap(Arc::new(ClosedTransport))
        .send(request)
        .await
        .err()
        .unwrap();
    assert!(
        matches!(fail, norte::Error::Other(ref message) if message == "fixture transport is closed")
    );
    assert_eq!(spans.load(Ordering::Relaxed), 1);
}
