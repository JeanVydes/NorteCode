//! Engine construction belongs to the accepted execution, never to input preflight.
use super::*;
use crate::service::configuration::ConfigAuthority;
use std::sync::atomic::AtomicUsize;

pub(super) struct BuildProbe {
    calls: AtomicUsize,
    configuration: Arc<ConfigAuthority>,
    delegate: Option<Arc<dyn ModelFactory>>,
}

impl BuildProbe {
    pub(super) fn install(service: &mut Service) -> Arc<Self> {
        let delegate = service.factory.clone();
        Self::replace(service, Some(delegate))
    }

    fn replace(service: &mut Service, delegate: Option<Arc<dyn ModelFactory>>) -> Arc<Self> {
        let probe = Arc::new(Self {
            calls: AtomicUsize::new(0),
            configuration: service.configuration.clone(),
            delegate,
        });
        service.factory = probe.clone();
        probe
    }

    pub(super) fn count(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl ModelFactory for BuildProbe {
    fn build(
        &self,
        spec: &ModelSpec,
        capabilities: &GenerationCapabilities,
    ) -> Result<Arc<dyn Model>, ServiceError> {
        // Even a reentrant publication of identical resources must lose to
        // this accepted build, without waiting for the factory to return.
        let before = self.configuration.active();
        assert!(matches!(
            self.configuration.edit(|_| Ok(())),
            Err(ServiceError::Config(_))
        ));
        assert!(Arc::ptr_eq(&before, &self.configuration.active()));
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.delegate
            .as_ref()
            .ok_or(ServiceError::NoModelConfigured)?
            .build(spec, capabilities)
    }
}

#[derive(Clone, Copy)]
enum Failure {
    Factory,
    Revision,
    Route,
    Publisher,
}

#[tokio::test]
async fn accepted_build_failure_or_stale_route_finishes_the_original_execution() {
    for failure in [
        Failure::Factory,
        Failure::Revision,
        Failure::Route,
        Failure::Publisher,
    ] {
        timeout(WAIT, failed_execution(failure)).await.unwrap();
    }
}

async fn failed_execution(failure: Failure) {
    let store = Arc::new(SqliteStore::in_memory().await.unwrap());
    let model =
        Arc::new(ScriptedModel::new(scripted_model().reference().clone()).turn_text("unused"));
    let mut service = fixture(&store, &model).await;
    let key = service.start_session(Some("named".into())).await.unwrap();
    let probe = match failure {
        Failure::Factory => BuildProbe::replace(&mut service, None),
        Failure::Revision | Failure::Route | Failure::Publisher => {
            BuildProbe::install(&mut service)
        }
    };
    let service = Arc::new(service);
    let (sender, receiver) = oneshot::channel();
    let owner = service.clone();
    let before = probe.clone();
    let session = key.clone();
    let execution = service
        .submit_text_input(key.clone(), "same".into(), identity(), move |id, reader| {
            assert_eq!(before.count(), 0);
            // The callback runs after acceptance, before the runner can build.
            match failure {
                Failure::Factory => {}
                Failure::Revision => owner.set_plugin_tools(Vec::new()),
                Failure::Publisher => owner
                    .bind_plugin_configuration(Arc::new(super::reservation::Publisher))
                    .unwrap(),
                Failure::Route => owner
                    .sessions
                    .require_mut(&session, |r| {
                        let route = r.durable.spec.as_mut().unwrap();
                        route.endpoint.push_str("/changed");
                    })
                    .unwrap(),
            }
            assert!(sender.send((id, reader)).is_ok());
        })
        .await
        .unwrap();
    let (retained, reader) = receiver.await.unwrap();
    assert_eq!(retained, execution);
    let (start, first) = reader.next(None).await.unwrap().unwrap();
    assert!(matches!(first, TurnFact::Started(1)));
    let (end, last) = reader.next(Some(start)).await.unwrap().unwrap();
    assert!(matches!(
        last,
        TurnFact::Finished {
            error: Some(norte_code_wire::ErrorCode::Internal),
            committed: false,
            cancelled: false,
            ..
        }
    ));
    assert!(reader.next(Some(end)).await.unwrap().is_none());
    assert_eq!(retry(&service, &key).await.unwrap(), execution);
    assert_eq!(
        probe.count(),
        usize::from(matches!(failure, Failure::Factory))
    );
    assert!(model.requests().is_empty());
    let row = store.sessions().await.unwrap().pop().unwrap();
    let stats = row.stats.unwrap();
    assert!(stats.pending_terminal_turn.is_none());
    assert!(matches!(stats.turn_boundaries.as_slice(), [boundary] if boundary.turn == 1));
    assert!(matches!(
        receipt(&store, &key).await,
        InputAdmission::Accepted { execution: id, turn } if id == execution && turn.get() == 1
    ));
    service.configuration.edit(|_| Ok(())).unwrap();
    service.shutdown().await.unwrap();
    drop(service);
    let reopened = Arc::new(fixture(&store, &model).await);
    assert_eq!(retry(&reopened, &key).await.unwrap(), execution);
    assert!(model.requests().is_empty());
    reopened.shutdown().await.unwrap();
}
