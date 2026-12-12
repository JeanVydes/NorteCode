//! Authenticated private HTTP admission, zero network/provider use.
use super::*;
use axum::http::StatusCode;
use norte_code_wire::approval::{CONTROLLER_HEADER, REVIEW_REQUEST_HEADER};

#[path = "summary_source.rs"]
mod summary_source;
use summary_source::fixture;
pub(super) const SUMMARY_CAPS: [PluginCapability; 4] = [
    PluginCapability::RequestBudgetedSummary,
    PluginCapability::ReadHistory,
    PluginCapability::ReadContext,
    PluginCapability::PrepareContext,
];

fn stream(session: &str, takeover: bool) -> Request<Body> {
    Request::builder()
        .uri(format!(
            "/raep/v1/sessions/{session}/events?mode=controller&takeover={takeover}"
        ))
        .header("authorization", "Bearer fixture-only")
        .header("accept", "text/event-stream")
        .header(REVIEW_REQUEST_HEADER, "interactive")
        .body(Body::empty())
        .unwrap()
}
fn offer(source: &str) -> Value {
    json!({"action":"checkpoint-preview","source_item_id":source,"max_total_tokens":13,"max_output_tokens":8})
}
async fn request(
    app: &axum::Router,
    session: &str,
    route: &str,
    proof: &str,
    body: Value,
) -> (StatusCode, Value) {
    let req = Request::post(format!("/raep/v1/sessions/{session}/summary-review{route}"))
        .header("authorization", "Bearer fixture-only")
        .header(CONTROLLER_HEADER, proof)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    if status == StatusCode::OK {
        assert_eq!(res.headers()["cache-control"], "no-store");
    }
    let bytes = axum::body::to_bytes(res.into_body(), 8192).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn summary_review_requires_manifest_and_effective_grant() {
    for (declare, grant) in [(true, false), (false, true)] {
        let (host, session, source, server) = Box::pin(fixture(declare, grant)).await;
        let app = crate::http::router(host);
        let controller = app.clone().oneshot(stream(&session, true)).await.unwrap();
        let proof = controller.headers()[CONTROLLER_HEADER].to_str().unwrap();
        assert_eq!(
            request(&app, &session, "", proof, offer(&source)).await.0,
            StatusCode::FORBIDDEN
        );
        assert!(server.recorded().is_empty());
    }
}

#[tokio::test]
async fn summary_review_binds_origin_controller_and_explicit_nonreplayable_choice() {
    let (host, session, source, server) = Box::pin(fixture(true, true)).await;
    let app = crate::http::router(host.clone());
    let initial = app.clone().oneshot(stream(&session, true)).await.unwrap();
    let proof = initial.headers()[CONTROLLER_HEADER].to_str().unwrap();
    assert_eq!(
        request(&app, &session, "", "not-a-proof", offer(&source))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        request(&app, &session, "", proof, offer("not-a-slot"))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert!(server.recorded().is_empty());
    let (status, review) = request(&app, &session, "", proof, offer(&source)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(review["origin"], server.base);
    assert_eq!(review["source_item_id"], source);
    assert!(server.recorded().is_empty());
    assert_eq!(
        (review["provider"].as_str(), review["model"].as_str()),
        (Some("test"), Some("scripted"))
    );
    assert_eq!(review["max_remote_counts"], 1);
    assert_eq!(review["max_generations"], 1);
    assert_eq!(review["max_total_tokens"], 13);
    assert_eq!(review["max_output_tokens"], 8);
    for sensitive in ["password", "private/path", "token=hidden"] {
        assert!(!review.to_string().contains(sensitive));
    }
    let choice = json!({"challenge":review["challenge"]});
    assert_eq!(
        request(&app, &session, "/confirm", proof, json!({"allow":true}))
            .await
            .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let forged = json!({"challenge":uuid::Uuid::new_v4()});
    assert_eq!(
        request(&app, &session, "/confirm", proof, forged).await.0,
        StatusCode::FORBIDDEN
    );
    let ticket = serde_json::from_value(review["challenge"].clone()).unwrap();
    let secret = uuid::Uuid::parse_str(proof).unwrap();
    assert!(matches!(
        host.confirm_summary_review(&session, "different-principal", secret, ticket),
        Err(HostError::Forbidden)
    ));
    let replacement = app.clone().oneshot(stream(&session, true)).await.unwrap();
    let fresh = replacement.headers()[CONTROLLER_HEADER].to_str().unwrap();
    assert_ne!(fresh, proof);
    for token in [proof, fresh] {
        assert_eq!(
            request(&app, &session, "/confirm", token, choice.clone())
                .await
                .0,
            StatusCode::FORBIDDEN
        );
    }
    let (status, review) = request(&app, &session, "", fresh, offer(&source)).await;
    assert_eq!(status, StatusCode::OK);
    let choice = json!({"challenge":review["challenge"]});
    let before = summary_source::history(&host, &session).await;
    assert_eq!(
        request(&app, &session, "/confirm", fresh, choice.clone())
            .await
            .0,
        StatusCode::ACCEPTED
    );
    assert_eq!(
        request(&app, &session, "/confirm", fresh, choice).await.0,
        StatusCode::FORBIDDEN
    );
    summary_source::assert_dispatch(&server).await;
    assert_eq!(
        serde_json::to_value(before).unwrap(),
        serde_json::to_value(summary_source::history(&host, &session).await).unwrap()
    );
}

#[tokio::test]
async fn summary_review_rejects_retired_generation_without_any_model_operation() {
    let (host, session, source, server) = Box::pin(fixture(true, true)).await;
    let app = crate::http::router(host.clone());
    let controller = app.clone().oneshot(stream(&session, true)).await.unwrap();
    let proof = controller.headers()[CONTROLLER_HEADER].to_str().unwrap();
    let (status, review) = request(&app, &session, "", proof, offer(&source)).await;
    assert_eq!(status, StatusCode::OK);
    host.plugin_host
        .as_ref()
        .unwrap()
        .reconcile_configuration(
            &norte_code_wire::plugin_manifest::CompositionPolicy::default(),
            |_| Ok(()),
        )
        .unwrap();
    assert_eq!(
        request(
            &app,
            &session,
            "/confirm",
            proof,
            json!({"challenge":review["challenge"]})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert!(server.recorded().is_empty());
}
