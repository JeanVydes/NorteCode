//! Positive controller access and ordinary revocation; all fixtures are local and inert.
use super::*;
use norte_code_wire::approval::{CONTROLLER_HEADER, REVIEW_REQUEST_HEADER};
#[tokio::test]
async fn only_the_reviewing_authenticated_controller_receives_a_private_revocable_channel() {
    let host = test_host(Some("test-bearer"));
    let service = host
        .service_for_agent("norte-code")
        .expect("fixture profile");
    let session = service.start_session(None).await.expect("session");
    let app = router(host);
    let events = |mode, takeover| {
        Request::builder()
            .uri(format!(
                "/raep/v1/sessions/{session}/events?mode={mode}&takeover={takeover}"
            ))
            .header("authorization", "Bearer test-bearer")
            .header("accept", "text/event-stream")
            .header(REVIEW_REQUEST_HEADER, "interactive")
            .body(Body::empty())
            .expect("stream request")
    };
    let inspect = |secret: &str| {
        Request::builder()
            .uri(format!("/raep/v1/sessions/{session}/approvals"))
            .header("authorization", "Bearer test-bearer")
            .header(CONTROLLER_HEADER, secret)
            .body(Body::empty())
            .expect("private list")
    };
    let observer = app
        .clone()
        .oneshot(events("observer", false))
        .await
        .unwrap();
    assert_eq!(observer.status(), StatusCode::FORBIDDEN);
    assert!(!observer.headers().contains_key(CONTROLLER_HEADER));
    let controller = app
        .clone()
        .oneshot(events("controller", false))
        .await
        .unwrap();
    assert_eq!(controller.status(), StatusCode::OK);
    let first = controller.headers()[CONTROLLER_HEADER].to_str().unwrap();
    let private = app.clone().oneshot(inspect(first)).await.unwrap();
    assert_eq!(private.status(), StatusCode::OK);
    assert_eq!(private.headers()["cache-control"], "no-store");
    let next = app
        .clone()
        .oneshot(events("controller", true))
        .await
        .unwrap();
    assert_eq!(next.status(), StatusCode::OK);
    let fresh = next.headers()[CONTROLLER_HEADER].to_str().unwrap();
    assert_ne!(first, fresh);
    assert_eq!(
        app.clone().oneshot(inspect(first)).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    let fresh = fresh.to_owned();
    drop(next);
    assert_eq!(
        app.oneshot(inspect(&fresh)).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
}
