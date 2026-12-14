//! One isolated benchmark host. Only three numeric SDK histograms leave the process.
use norte::otel::{OtelConfig, Telemetry, semconv};
use norte_code_agent::VendorModels;
use opentelemetry::{
    KeyValue,
    global::BoxedTracer,
    metrics::{Histogram, HistogramBuilder, InstrumentProvider, Meter, SyncInstrument},
    trace::noop::NoopTracer,
};
use serde::Serialize;
use std::{
    env, fs,
    net::{Ipv4Addr, SocketAddr},
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
};

#[derive(Default, Serialize)]
struct Observation {
    count: usize,
    seconds: Option<f64>,
}

#[derive(Default, Serialize)]
struct Transport {
    headers: Observation,
    first_body: Observation,
    total: Observation,
}

type Select = fn(&mut Transport) -> &mut Observation;

#[derive(Default, Clone)]
struct Measurements(Arc<Mutex<Transport>>);

struct Recorder(Measurements, Option<Select>);

impl SyncInstrument<f64> for Recorder {
    fn measure(&self, seconds: f64, _: &[KeyValue]) {
        if let Some(select) = self.1 {
            let mut data = self.0.0.lock().unwrap_or_else(PoisonError::into_inner);
            let point = select(&mut data);
            point.count = point.count.saturating_add(1);
            point.seconds = Some(seconds);
        }
    }
}

impl InstrumentProvider for Measurements {
    fn f64_histogram(&self, builder: HistogramBuilder<'_, Histogram<f64>>) -> Histogram<f64> {
        let select: Option<Select> = match builder.name.as_ref() {
            semconv::norte::HTTP_TIME_TO_HEADERS => Some(|t| &mut t.headers),
            semconv::norte::HTTP_TIME_TO_FIRST_BODY_CHUNK => Some(|t| &mut t.first_body),
            semconv::metrics::HTTP_REQUEST_DURATION => Some(|t| &mut t.total),
            _ => None,
        };
        Histogram::new(Arc::new(Recorder(self.clone(), select)))
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1);
    let backend = args.next().ok_or("missing backend")?;
    let data = PathBuf::from(args.next().ok_or("missing store path")?);
    let result = PathBuf::from(args.next().ok_or("missing report path")?);
    let capture = Measurements::default();
    let telemetry = Telemetry::new(
        BoxedTracer::new(Box::new(NoopTracer::new())),
        &Meter::new(Arc::new(capture.clone())),
        OtelConfig::default(),
    );
    norte_code_raep::run_server_with_factory(
        Some(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))),
        backend.to_str().ok_or("invalid backend")?.parse()?,
        Some(&data),
        Arc::new(VendorModels.with_telemetry(telemetry)),
    )
    .await?;
    let snapshot = capture.0.lock().unwrap_or_else(PoisonError::into_inner);
    serde_json::to_writer(fs::File::create_new(result)?, &*snapshot)?;
    Ok(())
}
