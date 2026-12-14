//! Constrained test composition for a single real Service turn. No plugin or recipe ABI.
use super::*;
use norte::http::{HttpRequest, HttpTransport, port::TransportFuture};
use norte_testing::files_server::{Answer, Server};
use std::sync::{
    OnceLock, Weak,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use tokio::sync::Notify;

#[derive(Default)]
struct Pause {
    reached: Notify,
    release: Notify,
}
struct BeforeSend(Arc<Pause>, Arc<dyn HttpTransport>);
impl HttpTransport for BeforeSend {
    fn send(&self, r: HttpRequest) -> TransportFuture<'_> {
        Box::pin(async move {
            self.0.reached.notify_one();
            self.0.release.notified().await;
            self.1.send(r).await
        })
    }
}
struct Probe {
    endpoint: String,
    session: OnceLock<(Weak<Service>, SessionKey, u64, String)>,
    pause: Arc<Pause>,
    spent: AtomicBool,
    checked: AtomicUsize,
}
struct Factory(Arc<Probe>);
impl ModelFactory for Factory {
    fn fixed_text_model(&self, s: &ModelSpec) -> Result<Arc<dyn Model>, ServiceError> {
        self.build(s, &s.capabilities)
    }
    fn build(
        &self,
        s: &ModelSpec,
        _: &GenerationCapabilities,
    ) -> Result<Arc<dyn Model>, ServiceError> {
        if (s.provider.as_str(), s.model.as_str(), s.endpoint.as_str())
            != ("test", "scripted", self.0.endpoint.as_str())
        {
            return Err(ServiceError::NoModelConfigured);
        }
        let p = self.0.clone();
        let pause = p.pause.clone();
        crate::provider::probe_model(
            s,
            Arc::new(move || {
                p.checked.fetch_add(1, Ordering::SeqCst);
                let (weak, key, rev, profile) = p.session.get()?;
                let service = weak.upgrade()?;
                let active = service.configuration.active();
                let session_profile = service.profile_for_session_in(key, &active).ok()?;
                let turn = service
                    .turns
                    .active_lease(key, 1)?
                    .upgrade()?
                    .cancellation();
                (!turn.is_cancelled()
                    && active.revision() == *rev
                    && session_profile.id == *profile
                    && !p.spent.swap(true, Ordering::SeqCst))
                .then_some(())
            }),
            move |inner| Arc::new(BeforeSend(pause, inner)),
        )
    }
}
#[derive(Clone, Copy)]
enum Case {
    Allow,
    Media,
    Unclassified,
    Reload,
    Cancel,
}

#[tokio::test]
async fn scoped_session_dispatch_respects_withdrawal_at_the_wire() {
    for case in [
        Case::Allow,
        Case::Reload,
        Case::Cancel,
        Case::Media,
        Case::Unclassified,
    ] {
        tokio::time::timeout(Duration::from_secs(8), scenario(case))
            .await
            .unwrap();
    }
}
struct WireFixture {
    server: Server,
    svc: Arc<Service>,
    p: Arc<Probe>,
    key: SessionKey,
    owner: norte_code_wire::PluginId,
    cap: norte_code_plugin_api::PluginCapability,
    offered: crate::service::PreparedSummaryApproval,
}
async fn wire_fixture(case: Case) -> WireFixture {
    let mut ok = Answer::status("200 OK").with_header("content-type", "text/event-stream");
    ok.body=b"data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"ok\"},\"finish_reason\":null}]}\n\ndata: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".to_vec();
    if matches!(case, Case::Media) {
        ok.body = String::from_utf8(ok.body)
            .unwrap()
            .replace(
                r#""content":"ok""#,
                r#""audio":{"id":"local-audio","data":"YQ=="}"#,
            )
            .into_bytes();
    }
    let server = Server::start(vec![ok]);
    let mut s = spec("scripted");
    s.endpoint = server.base.clone();
    s.api_key = ApiKey::new(String::new());
    s.auth = Some(norte_code_wire::catalog::AuthKind::Disabled);
    let mut c = config();
    c.compaction.enabled = false;
    c.system_prompt = Some("fixed host instruction".into());
    let owner = norte_code_wire::PluginId::new("fixture-summary");
    let cap = norte_code_wire::plugin_manifest::PluginCapability::RequestBudgetedSummary;
    c.plugins
        .entry(owner.clone())
        .or_default()
        .capabilities
        .insert(cap);
    let profile = c.id.clone();
    let p = Arc::new(Probe {
        endpoint: s.endpoint.clone(),
        session: OnceLock::new(),
        pause: Arc::default(),
        spent: AtomicBool::new(false),
        checked: AtomicUsize::new(0),
    });
    let initial = Service::new(
        c,
        catalog(),
        Some(s.clone()),
        Arc::new(Factory(p.clone())),
        Arc::new(InMemoryStore::new()),
        Arc::new(InMemoryBlobStore::new()),
        "fixed host instruction",
    )
    .unwrap();
    let svc = Arc::new(if matches!(case, Case::Unclassified) {
        initial.with_interceptor(Arc::new(PauseBeforeTool::default()))
    } else {
        initial
    });
    let tools: ToolSelection = serde_json::from_str(r#"{"enabled_tools":[]}"#).unwrap();
    let key = svc
        .create_session_with_settings(
            None,
            "fixed host instruction",
            Some(s),
            tools,
            Some(profile.clone()),
            None,
        )
        .await
        .unwrap();
    let rev = svc.configuration_revision();
    assert!(svc.permits_extension_operation(&key, &owner, cap, rev));
    let offered = svc
        .offer_summary_approval(&key, &owner, uuid::Uuid::new_v4(), 12, 8)
        .unwrap();
    svc.sessions
        .edit(&key, |r| r.live.fixed_text = true)
        .unwrap();
    assert!(
        p.session
            .set((Arc::downgrade(&svc), key.clone(), rev, profile))
            .is_ok()
    );
    WireFixture {
        server,
        svc,
        p,
        key,
        owner,
        cap,
        offered,
    }
}
async fn scenario(case: Case) {
    let WireFixture {
        server,
        svc,
        p,
        key,
        owner,
        cap,
        offered,
    } = wire_fixture(case).await;
    let admitted = svc
        .start_turn(
            1,
            Some(key.clone()),
            Some("fixed host input".into()),
            vec![],
            None,
            false,
        )
        .await;
    if matches!(case, Case::Unclassified) {
        assert!(
            matches!(admitted,Err(ref e) if e.to_string().contains("unclassified execution ports"))
        );
        assert!(server.recorded().is_empty());
        return;
    }
    let mut events = admitted.unwrap();
    p.pause.reached.notified().await;
    match case {
        Case::Allow | Case::Media | Case::Unclassified => {}
        Case::Reload => {
            let base = svc.configuration.active();
            let mut next = base.default_profile().clone();
            next.max_iterations = Some(8);
            svc.activate_config(&base, candidate(next), catalog())
                .unwrap();
        }
        Case::Cancel => assert!(svc.cancel_turn(&key)),
    }
    assert!(matches!(
        offered.confirm(),
        Err(norte_code_plugin_api::ExtensionError::Denied)
    ));
    assert!(!svc.permits_extension_operation(&key, &owner, cap, svc.configuration_revision()));
    assert!(matches!(
        svc.offer_summary_approval(&key, &owner, uuid::Uuid::new_v4(), 12, 8),
        Err(norte_code_plugin_api::ExtensionError::Denied)
    ));
    p.pause.release.notify_one();
    let mut committed = false;
    let mut issues = Vec::new();
    while let Some(e) = events.next().await {
        if let ServerEventKind::Error(ref err) = e.kind {
            issues.push(err.message.clone());
        }
        if let ServerEventKind::TurnFinished(t) = e.kind {
            committed = t.committed;
        }
    }
    if matches!(case, Case::Media) {
        assert!(
            issues
                .iter()
                .any(|e| e.contains("fixed text operation refuses media output")),
            "{issues:?}"
        );
    }
    if !matches!(case, Case::Cancel) {
        assert_eq!(p.checked.load(Ordering::SeqCst), 1);
    }
    assert_eq!(
        p.spent.load(Ordering::SeqCst),
        matches!(case, Case::Allow | Case::Media)
    );
    let seen = server.recorded();
    assert_eq!(
        seen.len(),
        usize::from(matches!(case, Case::Allow | Case::Media))
    );
    if let Some(r) = seen.first() {
        if matches!(case, Case::Allow) {
            assert!(committed);
        }
        assert_eq!(r.path(), "/chat/completions");
        let body: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
        assert!(body.get("tools").is_none());
        assert_eq!(body["model"], "scripted");
        assert!(r.body.windows(16).any(|w| w == b"fixed host input"));
    }
}
