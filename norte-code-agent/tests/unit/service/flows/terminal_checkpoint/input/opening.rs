//! Separate engine construction, prompt replay, model opening and stream consumption.
use super::*;
use norte::{BlobId, BlobStore};
use norte_code_core::request_record::RequestStatus;
use std::sync::atomic::AtomicUsize;

#[derive(Default)]
struct Barrier {
    reached: Notify,
    release: Notify,
}

impl Barrier {
    async fn wait(&self) {
        self.reached.notify_one();
        self.release.notified().await;
    }
}

struct PromptRead {
    inner: Arc<dyn BlobStore>,
    prompt: BlobId,
    pause: Arc<Barrier>,
}

#[async_trait]
impl BlobStore for PromptRead {
    async fn put(&self, bytes: &[u8]) -> norte::Result<BlobId> {
        self.inner.put(bytes).await
    }
    async fn get(&self, id: BlobId) -> norte::Result<Vec<u8>> {
        if id == self.prompt {
            self.pause.wait().await;
        }
        self.inner.get(id).await
    }
    async fn contains(&self, id: BlobId) -> norte::Result<bool> {
        self.inner.contains(id).await
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Case {
    Replace,
    Bind,
    Route,
    Reasoning,
    Success,
    Fail,
    Cancel,
}

struct Opening {
    model: Arc<dyn Model>,
    case: Case,
    calls: AtomicUsize,
    start: Barrier,
    consuming: Arc<Barrier>,
}

#[async_trait]
impl Model for Opening {
    fn reference(&self) -> &ModelRef {
        self.model.reference()
    }
    fn capabilities(&self) -> &GenerationCapabilities {
        self.model.capabilities()
    }
    fn continuity(&self) -> &dyn norte::ContinuityAdapter {
        self.model.continuity()
    }
    async fn stream(&self, request: ModelRequest) -> norte::Result<ModelStream> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.start.wait().await;
        if self.case == Case::Fail {
            return Err(norte::Error::Other("injected opening failure".into()));
        }
        let stream = self.model.stream(request).await?;
        let consuming = self.consuming.clone();
        Ok(Box::pin(
            futures_util::stream::once(async move {
                consuming.wait().await;
                stream
            })
            .flatten(),
        ))
    }
}

#[tokio::test]
async fn submitted_reserves_only_through_model_opening_and_releases_on_error_or_cancel() {
    for case in [
        Case::Replace,
        Case::Bind,
        Case::Route,
        Case::Reasoning,
        Case::Success,
        Case::Fail,
        Case::Cancel,
    ] {
        timeout(WAIT, exercise(case)).await.unwrap();
    }
}

async fn exercise(case: Case) {
    let store = Arc::new(SqliteStore::in_memory().await.unwrap());
    let model =
        Arc::new(ScriptedModel::new(scripted_model().reference().clone()).turn_text("done"));
    let mut profile = closed_profile();
    profile.system_prompt = Some("reviewed prompt".into());
    let mut service = fixture_with_profile(&store, &model, profile).await;
    let key = service.start_session(Some("named".into())).await.unwrap();
    let prompt = service
        .apply_session_prompt(&key, service.configuration_revision())
        .await
        .unwrap();
    let replay = Arc::new(Barrier::default());
    service.blobs = Arc::new(PromptRead {
        inner: service.blobs.clone(),
        prompt: prompt.content,
        pause: replay.clone(),
    });
    let opening = Arc::new(Opening {
        model,
        case,
        calls: AtomicUsize::new(0),
        start: Barrier::default(),
        consuming: Arc::default(),
    });
    service.factory = Arc::new(ScriptedFactory {
        model: opening.clone(),
    });
    let builds = factory::BuildProbe::install(&mut service);
    let service = Arc::new(service);
    let (sender, receiver) = oneshot::channel();
    let execution = service
        .submit_text_input(key.clone(), "same".into(), identity(), move |id, reader| {
            assert!(sender.send((id, reader)).is_ok());
        })
        .await
        .unwrap();
    let (retained, reader) = receiver.await.unwrap();
    assert_eq!(retained, execution);
    replay.reached.notified().await;
    assert_eq!(builds.count(), 1);
    assert_eq!(opening.calls.load(Ordering::SeqCst), 0);
    before_opening(&service, &key, case).await;
    replay.release.notify_one();
    let admitted = matches!(case, Case::Success | Case::Fail | Case::Cancel);
    if admitted {
        opening.start.reached.notified().await;
        assert!(matches!(
            change_reasoning(&service, &key).await,
            Err(ServiceError::SessionBusy)
        ));
        let active = service.configuration.active();
        assert!(service.configuration.edit(|_| Ok(())).is_err());
        assert!(
            service
                .bind_plugin_configuration(Arc::new(reservation::Publisher))
                .is_err()
        );
        assert!(service.plugin_configuration.get().is_none());
        assert!(Arc::ptr_eq(&active, &service.configuration.active()));
        if case == Case::Cancel {
            assert!(service.request_observed_cancel(&key, &reader));
        } else {
            opening.start.release.notify_one();
        }
        if case == Case::Success {
            opening.consuming.reached.notified().await;
            service.configuration.edit(|_| Ok(())).unwrap();
            opening.consuming.release.notify_one();
        }
    }
    service.wait_turn_slot(&key).await.unwrap();
    if admitted {
        change_reasoning(&service, &key).await.unwrap();
    }
    service.configuration.edit(|_| Ok(())).unwrap();
    assert_eq!(retry(&service, &key).await.unwrap(), execution);
    assert_eq!(opening.calls.load(Ordering::SeqCst), usize::from(admitted));
    let rows = store.requests(None).await.unwrap();
    match case {
        Case::Success => {
            assert!(matches!(rows.as_slice(), [row] if row.status == RequestStatus::Ok));
        }
        Case::Fail => {
            assert!(matches!(rows.as_slice(), [row] if row.status == RequestStatus::Error));
        }
        Case::Replace | Case::Bind | Case::Route | Case::Reasoning => assert_eq!(rows.len(), 0),
        Case::Cancel => {}
    }
    assert_terminal(&reader, case).await;
    service.shutdown().await.unwrap();
}

async fn change_reasoning(service: &Service, key: &SessionKey) -> Result<(), ServiceError> {
    service
        .set_reasoning(
            1,
            key.clone(),
            ReasoningScope::Session,
            ProtocolReasoning::Effort {
                effort: "high".into(),
            },
        )
        .await
        .map(drop)
}

async fn before_opening(service: &Service, key: &SessionKey, case: Case) {
    match case {
        Case::Replace => {
            service.configuration.edit(|_| Ok(())).unwrap();
        }
        Case::Bind => service
            .bind_plugin_configuration(Arc::new(reservation::Publisher))
            .unwrap(),
        Case::Route => service
            .sessions
            .edit_route(key, service.sessions.route_target(key).unwrap(), |record| {
                let spec = record.durable.spec.as_mut().unwrap();
                spec.endpoint.push_str("/changed");
            })
            .unwrap(),
        Case::Reasoning => change_reasoning(service, key).await.unwrap(),
        Case::Success | Case::Fail | Case::Cancel => {}
    }
}

async fn assert_terminal(reader: &ObservedTurn, case: Case) {
    let (mut cursor, first) = reader.next(None).await.unwrap().unwrap();
    assert!(matches!(first, TurnFact::Started(1)));
    loop {
        let (next, fact) = reader.next(Some(cursor)).await.unwrap().unwrap();
        cursor = next;
        if let TurnFact::Finished {
            cancelled,
            committed,
            error,
            ..
        } = fact
        {
            assert_eq!(cancelled, case == Case::Cancel);
            match case {
                Case::Success => assert!(committed && error.is_none()),
                Case::Fail => assert_eq!(error, Some(ErrorCode::Provider)),
                Case::Replace | Case::Bind | Case::Route | Case::Reasoning => {
                    assert!(!committed);
                    assert_eq!(error, Some(ErrorCode::InvalidRequest));
                }
                Case::Cancel => {}
            }
            assert!(reader.next(Some(cursor)).await.unwrap().is_none());
            return;
        }
    }
}
