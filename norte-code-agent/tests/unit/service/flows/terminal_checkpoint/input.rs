//! One directory writer, one execution owner, even when its waiter goes away.
use super::*;
use crate::service::{InputIdentity, SubmitError};
use futures_util::FutureExt;
use norte_code_core::session_stats::input_receipts::{InputAdmission, InputError};
use tokio::sync::oneshot;
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(5);

fn identity() -> InputIdentity {
    InputIdentity {
        issuer: "verified".into(),
        invocation: "same-input".into(),
        fingerprint: [42; 32],
    }
}

fn closed_profile() -> Config {
    let mut profile = config();
    profile.tools.enabled = vec!["read".into()];
    profile.tools.disabled.clone_from(&profile.tools.enabled);
    profile.skills.enabled = false;
    profile.retry.max_attempts = 0;
    profile.compaction.enabled = false;
    profile
}

async fn fixture(store: &Arc<SqliteStore>, model: &Arc<ScriptedModel>) -> Service {
    Service::with_directory(
        closed_profile(),
        catalog(),
        Some(spec("scripted")),
        Arc::new(ScriptedFactory {
            model: model.clone(),
        }),
        store.clone(),
        store.clone(),
        store.clone(),
        "system",
    )
    .await
    .expect("open exclusive fixture")
}

struct Pause {
    inner: Arc<dyn SessionDirectory>,
    at: Stage,
    writing: Notify,
    release: Notify,
    armed: AtomicBool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Reserve,
    Accept,
    FailAcceptance,
}

#[async_trait]
impl SessionDirectory for Pause {
    async fn sessions(&self) -> norte::Result<Vec<StoredSession>> {
        self.inner.sessions().await
    }

    async fn save_session(&self, row: &StoredSession) -> norte::Result<()> {
        let hit = row.stats.as_ref().is_some_and(|s| {
            !s.input_receipts.is_empty()
                && match self.at {
                    Stage::Reserve => s.pending_terminal_turn.is_none(),
                    Stage::Accept | Stage::FailAcceptance => s.pending_terminal_turn == Some(1),
                }
        });
        if hit && self.armed.swap(false, Ordering::SeqCst) {
            self.writing.notify_one();
            self.release.notified().await;
            if self.at == Stage::FailAcceptance {
                return Err(norte::Error::Other("injected intent failure".into()));
            }
        }
        self.inner.save_session(row).await
    }

    async fn delete_session(&self, key: &str) -> norte::Result<()> {
        self.inner.delete_session(key).await
    }
    async fn clear_data(&self) -> norte::Result<()> {
        self.inner.clear_data().await
    }
    async fn repair_interrupted(&self) -> norte::Result<usize> {
        self.inner.repair_interrupted().await
    }
}

async fn retry(service: &Arc<Service>, key: &SessionKey) -> Result<uuid::Uuid, SubmitError> {
    service
        .submit_text_input(key.clone(), "same".into(), identity(), |_, _| {
            panic!("retry must not replace an observation")
        })
        .await
}

async fn receipt(store: &SqliteStore, key: &SessionKey) -> InputAdmission {
    let mut stats = store
        .sessions()
        .await
        .unwrap()
        .into_iter()
        .find(|s| s.key == key.as_str())
        .unwrap()
        .stats
        .unwrap();
    let id = identity();
    stats
        .input_receipts
        .reserve(&id.issuer, &id.invocation, id.fingerprint)
        .unwrap()
}

async fn abandoned_waiter(
    service: &Arc<Service>,
    key: &SessionKey,
    pause: &Pause,
) -> oneshot::Receiver<(uuid::Uuid, ObservedTurn)> {
    let (sender, receiver) = oneshot::channel();
    let waiter = tokio::spawn({
        let service = service.clone();
        let key = key.clone();
        async move {
            let owner = service.clone();
            service
                .submit_text_input(key.clone(), "same".into(), identity(), move |id, window| {
                    assert!(
                        owner
                            .sessions
                            .writer(&key)
                            .now_or_never()
                            .is_some_and(|w| w.is_ok())
                    );
                    assert!(matches!(
                        retry(&owner, &key).now_or_never(),
                        Some(Err(SubmitError::OutcomeUnknown))
                    ));
                    let _ = sender.send((id, window));
                })
                .await
        }
    });
    timeout(WAIT, pause.writing.notified())
        .await
        .expect("at directory save");
    waiter.abort();
    assert!(waiter.await.unwrap_err().is_cancelled());
    assert!(service.turns.try_admit(key).is_err());
    assert!(service.sessions.writer(key).now_or_never().is_none());
    receiver
}

#[tokio::test]
async fn disconnect_during_either_save_keeps_one_owner_and_never_replays_preflight() {
    for stage in [Stage::Reserve, Stage::Accept, Stage::FailAcceptance] {
        let store = Arc::new(SqliteStore::in_memory().await.unwrap());
        let model =
            Arc::new(ScriptedModel::new(scripted_model().reference().clone()).turn_text("done"));
        let mut service = fixture(&store, &model).await;
        let pause = Arc::new(Pause {
            inner: service.directory.clone(),
            at: stage,
            armed: AtomicBool::new(true),
            writing: Notify::new(),
            release: Notify::new(),
        });
        service.directory = pause.clone();
        let service = Arc::new(service);
        let key = service.start_session(Some("named".into())).await.unwrap();
        let receiver = abandoned_waiter(&service, &key, &pause).await;
        assert!(model.requests().is_empty());
        if stage == Stage::Reserve {
            assert!(matches!(
                receipt(&store, &key).await,
                InputAdmission::Reserved(_)
            ));
        } else {
            assert!(matches!(
                receipt(&store, &key).await,
                InputAdmission::OutcomeUnknown
            ));
        }
        pause.release.notify_one();
        let retained = timeout(WAIT, receiver).await.unwrap();
        timeout(WAIT, service.wait_turn_slot(&key))
            .await
            .unwrap()
            .unwrap();
        let accepted = if stage == Stage::FailAcceptance {
            assert!(retained.is_err());
            assert!(matches!(
                retry(&service, &key).await,
                Err(SubmitError::OutcomeUnknown)
            ));
            assert!(model.requests().is_empty());
            None
        } else {
            let (execution, reader) = retained.expect("retained even after disconnect");
            assert!(matches!(
                reader.next(None).await,
                Ok(Some((_, TurnFact::Started(1))))
            ));
            assert_eq!(retry(&service, &key).await.unwrap(), execution);
            assert!(
                matches!(receipt(&store, &key).await, InputAdmission::Accepted { execution: id, turn }
                if id == execution && turn.get() == 1)
            );
            let requests = model.requests();
            assert_eq!(requests.len(), 1);
            assert_eq!(requests[0].tools, [] as [norte::ToolSpec; 0]);
            Some(execution)
        };
        let mismatch = InputIdentity {
            fingerprint: [9; 32],
            ..identity()
        };
        assert!(matches!(
            service
                .submit_text_input(key.clone(), "other".into(), mismatch, |_, _| {
                    panic!("conflict spawned an execution");
                })
                .await,
            Err(SubmitError::Receipt(InputError::Conflict))
        ));
        service.shutdown().await.unwrap();
        drop(service);
        let reopened = Arc::new(fixture(&store, &model).await);
        match accepted {
            None => assert!(matches!(
                retry(&reopened, &key).await,
                Err(SubmitError::OutcomeUnknown)
            )),
            Some(id) => assert_eq!(retry(&reopened, &key).await.unwrap(), id),
        }
        assert_eq!(model.requests().len(), usize::from(accepted.is_some()));
        reopened.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn no_alias_no_queue_no_unclassified_preflight() {
    let store = Arc::new(SqliteStore::in_memory().await.unwrap());
    let model =
        Arc::new(ScriptedModel::new(scripted_model().reference().clone()).turn_text("unused"));
    let service = Arc::new(fixture(&store, &model).await);
    let key = service.start_session(Some("named".into())).await.unwrap();
    let prefix = SessionKey::new(&key.as_str()[..8]);
    assert!(matches!(
        retry(&service, &prefix).await,
        Err(SubmitError::Denied)
    ));
    let gate = service.turns.try_admit(&key).unwrap();
    assert!(matches!(
        retry(&service, &key).await,
        Err(SubmitError::Busy)
    ));
    drop(gate);
    let untitled = service.start_session(None).await.unwrap();
    assert!(matches!(
        retry(&service, &untitled).await,
        Err(SubmitError::Denied)
    ));
    let rows = store.sessions().await.unwrap();
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .all(|row| row.stats.as_ref().unwrap().input_receipts.is_empty())
    );
    assert!(model.requests().is_empty());
    service.shutdown().await.unwrap();
}
