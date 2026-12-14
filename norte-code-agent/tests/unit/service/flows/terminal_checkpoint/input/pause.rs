//! Pause before the directory write, not after an ambiguous commit.
use super::*;

const SENTINEL: i64 = 1;

pub(super) struct Pause {
    accepted_at: std::sync::OnceLock<i64>,
    inner: Arc<dyn SessionDirectory>,
    at: Stage,
    pub(super) writing: Notify,
    pub(super) release: Notify,
    armed: AtomicBool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Stage {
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
            if s.pending_terminal_turn == Some(1) && !s.input_receipts.is_empty() {
                assert!(!s.archived);
                let at = s.last_interaction_at_ms.unwrap();
                assert!(at > SENTINEL);
                self.accepted_at.get_or_init(|| at);
            }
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

impl Pause {
    pub(super) fn install(service: &mut Service, at: Stage) -> Arc<Self> {
        let pause = Arc::new(Self {
            inner: service.directory.clone(),
            at,
            armed: AtomicBool::new(true),
            writing: Notify::new(),
            release: Notify::new(),
            accepted_at: std::sync::OnceLock::new(),
        });
        service.directory = pause.clone();
        pause
    }

    pub(super) fn assert_retained(&self, service: &Service, key: &SessionKey) {
        let accepted = *self.accepted_at.get().unwrap();
        assert_eq!(live_interaction(service, key), (false, Some(accepted)));
    }
}

fn live_interaction(service: &Service, key: &SessionKey) -> (bool, Option<i64>) {
    service
        .sessions
        .read(key, |r| (r.durable.archived, r.live.last_interaction_at_ms))
        .unwrap()
}

pub(super) async fn seed_interaction(service: &Service, key: &SessionKey) {
    // Only children are normally archived. Seed both fields to detect an early touch.
    service
        .sessions
        .require_mut(key, |r| {
            r.durable.archived = true;
            r.live.last_interaction_at_ms = Some(SENTINEL);
        })
        .unwrap();
    service.persist(key).await.unwrap();
}

pub(super) async fn assert_untouched(service: &Service, store: &SqliteStore, key: &SessionKey) {
    assert_eq!(live_interaction(service, key), (true, Some(SENTINEL)));
    let saved = store
        .sessions()
        .await
        .unwrap()
        .into_iter()
        .find(|s| s.key == key.as_str())
        .unwrap()
        .stats
        .unwrap();
    assert!(saved.archived);
    assert_eq!(saved.last_interaction_at_ms, Some(SENTINEL));
}
