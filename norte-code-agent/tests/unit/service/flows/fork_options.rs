//! Legacy clients may explicitly ask for no copies; unsupported copies and agent switches are not silent.
use super::*;
use norte_code_wire::ForkInclude;

#[tokio::test]
async fn fork_options_are_validated_before_creating_a_session() {
    let svc = service();
    let source = svc.create_session(None).await.expect("source");
    let options = |agent: Option<&str>, include| ClientRequestKind::ForkSession {
        session: source.clone(),
        title: None,
        from_turn_id: None,
        inclusive: None,
        carry_usage: None,
        agent_id: agent.map(str::to_owned),
        include,
    };
    let no_copies = ForkInclude::default();
    for (agent, include) in [
        (Some("alternate"), None),
        (
            None,
            Some(ForkInclude {
                uploads: true,
                ..no_copies
            }),
        ),
        (
            None,
            Some(ForkInclude {
                outputs: true,
                ..no_copies
            }),
        ),
        (
            None,
            Some(ForkInclude {
                workspace: true,
                ..no_copies
            }),
        ),
    ] {
        let result = svc
            .submit(ClientRequest {
                request_id: 9,
                kind: options(agent, include),
            })
            .await;
        assert!(matches!(result, Err(ServiceError::Unsupported(_))));
        assert_eq!(svc.list_sessions().len(), 1);
    }
    send(&svc, &source, "hello").await;
    let events = drain(&svc, options(None, Some(no_copies))).await;
    assert!(matches!(events[0].kind, ServerEventKind::SessionForked(_)));
    assert_eq!(svc.list_sessions().len(), 2);
}
