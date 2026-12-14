//! Prove that even a catalogue-backed route consults keys only after acceptance.
use super::*;
use norte_code_config::{
    ConfigError, ServiceConfig,
    keys::{KeyStorage, KeyStore, KeyStoreError},
};
use norte_code_core::session_stats::ModelSelection;
use std::sync::atomic::AtomicUsize;

#[test]
fn finite_ceiling_must_exclude_every_name_even_if_nothing_is_installed() {
    let mut selection = ToolSelection::default();
    selection.disable("read");
    assert!(!selection.denies_all());
    selection.restrict(&["read".into(), "future".into()], &[]);
    assert!(!selection.denies_all());
    selection.restrict(&["read".into()], &[]);
    assert!(selection.denies_all());
    assert!(!selection.has_empty_allowlist());
    assert!(ToolSelection::none().denies_all());
}

#[derive(Debug, Default)]
struct KeyProbe {
    resolved: AtomicUsize,
    known: AtomicUsize,
    rotated: AtomicBool,
}

impl KeyProbe {
    fn reads(&self) -> (usize, usize) {
        (
            self.resolved.load(Ordering::SeqCst),
            self.known.load(Ordering::SeqCst),
        )
    }
}

impl KeyStore for KeyProbe {
    fn resolve(&self, _: &str, _: &[String]) -> Result<ApiKey, ConfigError> {
        self.resolved.fetch_add(1, Ordering::SeqCst);
        Ok(ApiKey::new(if self.rotated.load(Ordering::SeqCst) {
            "fixture-replacement"
        } else {
            "fixture-original"
        }))
    }

    fn known(&self, _: &str, _: &[String]) -> Option<ApiKey> {
        self.known.fetch_add(1, Ordering::SeqCst);
        None
    }

    fn source(&self, _: &str, _: &[String]) -> norte_code_wire::ProviderKeySource {
        panic!("admission must not discover key sources")
    }

    fn save(&self, _: &str, _: &str) -> Result<KeyStorage, KeyStoreError> {
        panic!("no key writes")
    }

    fn delete(&self, _: &str) -> Result<(), KeyStoreError> {
        panic!("no key writes")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Case {
    Accepted,
    FailSave,
    Revision,
    Selection,
    Credential,
    EligibleName,
    MissingRoute,
}

#[tokio::test]
async fn no_credential_reads_or_tool_discovery_to_prove_a_closed_input() {
    for case in [
        Case::Accepted,
        Case::FailSave,
        Case::Revision,
        Case::Selection,
        Case::Credential,
        Case::EligibleName,
        Case::MissingRoute,
    ] {
        timeout(WAIT, one_preflight(case)).await.unwrap();
    }
}

async fn activated_input(
    case: Case,
    keys: &Arc<KeyProbe>,
    store: &Arc<SqliteStore>,
    model: &Arc<ScriptedModel>,
) -> (Service, SessionKey) {
    let mut profile = closed_profile();
    profile.keys = Some(keys.clone());
    profile.default_provider = Some("test".into());
    profile.default_model = Some("scripted".into());
    if case == Case::EligibleName {
        profile.tools.enabled.push("not-installed".into());
    }
    let service = fixture_with_profile(store, model, profile.clone()).await;
    service
        .activate_config(
            &service.configuration.active(),
            ServiceConfig {
                default_agent: profile.id.clone(),
                agents: vec![profile],
                ..ServiceConfig::default()
            },
            catalog(),
        )
        .unwrap();
    let key = service.start_session(Some("named".into())).await.unwrap();
    if case == Case::MissingRoute {
        service
            .sessions
            .require_mut(&key, |r| r.durable.spec = None)
            .unwrap();
    }
    (service, key)
}

async fn one_preflight(case: Case) {
    let keys = Arc::new(KeyProbe::default());
    let store = Arc::new(SqliteStore::in_memory().await.unwrap());
    let model =
        Arc::new(ScriptedModel::new(scripted_model().reference().clone()).turn_text("done"));
    let (mut service, key) = activated_input(case, &keys, &store, &model).await;
    let builds = factory::BuildProbe::install(&mut service);
    let stage = if case == Case::FailSave {
        Stage::FailAcceptance
    } else {
        Stage::Accept
    };
    let pause = Pause::install(&mut service, stage);
    let service = Arc::new(service);
    let baseline = keys.reads();
    assert!(baseline.0 > 0);
    if matches!(case, Case::EligibleName | Case::MissingRoute) {
        let rows = store.sessions().await.unwrap();
        assert!(matches!(
            retry(&service, &key).await,
            Err(SubmitError::Denied)
        ));
        assert_eq!(store.sessions().await.unwrap(), rows);
        assert_eq!(keys.reads(), baseline);
        assert_eq!(builds.count(), 0);
        service.shutdown().await.unwrap();
        return;
    }
    let (sender, receiver) = oneshot::channel();
    let owner = service.clone();
    let probe = keys.clone();
    let session = key.clone();
    let submit =
        service.submit_text_input(key.clone(), "same".into(), identity(), move |id, reader| {
            assert_eq!(probe.reads(), baseline);
            match case {
                Case::Revision => owner.set_plugin_tools(Vec::new()),
                Case::Selection => owner
                    .sessions
                    .require_mut(&session, |r| {
                        r.durable.model_selection = ModelSelection::Pinned;
                    })
                    .unwrap(),
                Case::Credential => probe.rotated.store(true, Ordering::SeqCst),
                Case::Accepted => {}
                Case::EligibleName | Case::MissingRoute | Case::FailSave => {
                    panic!("unaccepted input retained")
                }
            }
            assert!(sender.send((id, reader)).is_ok());
        });
    let (result, ()) = tokio::join!(submit, async {
        pause.writing.notified().await;
        assert_eq!(keys.reads(), baseline);
        assert_eq!(builds.count(), 0);
        assert!(model.requests().is_empty());
        pause.release.notify_one();
    });
    if case == Case::FailSave {
        assert!(matches!(result, Err(SubmitError::OutcomeUnknown)));
        assert!(receiver.await.is_err());
    } else {
        let execution = result.unwrap();
        let (id, reader) = receiver.await.unwrap();
        assert_eq!(id, execution);
        assert_outcome(&reader, case == Case::Accepted).await;
        let settled = keys.reads();
        assert_eq!(retry(&service, &key).await.unwrap(), execution);
        assert_eq!(keys.reads(), settled);
    }
    if matches!(case, Case::Accepted | Case::Credential) {
        assert!(keys.reads().0 > baseline.0);
    } else {
        assert_eq!(keys.reads(), baseline);
    }
    assert_eq!(builds.count(), usize::from(case == Case::Accepted));
    assert_eq!(model.requests().len(), usize::from(case == Case::Accepted));
    service.shutdown().await.unwrap();
}

async fn assert_outcome(reader: &ObservedTurn, success: bool) {
    let mut cursor = None;
    while let Some((next, fact)) = reader.next(cursor).await.unwrap() {
        cursor = Some(next);
        if let TurnFact::Finished {
            committed,
            cancelled,
            error,
            ..
        } = fact
        {
            assert!(!cancelled);
            assert_eq!(committed, success);
            assert_eq!(error.is_none(), success);
            return;
        }
    }
    panic!("no terminal observation");
}
