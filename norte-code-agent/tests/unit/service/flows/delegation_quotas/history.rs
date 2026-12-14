//! Compare the FIFO's durable inputs against their original published item identities.
use super::*;
use norte_code_wire::{
    HistoryContentPayload, HistoryWindowOutcome, HistoryWindowRequest, HistoryWindowVersion,
};
type Identity = (String, String, String);

pub(super) async fn durable_deliveries(
    svc: &Service,
    child: &SessionKey,
    backlog: &[String],
) -> Vec<Identity> {
    let boundaries = svc
        .sessions
        .read(child, |r| r.durable.turn_boundaries.clone())
        .expect("logical session");
    assert_eq!(
        boundaries.len(),
        backlog.len().checked_add(1).expect("bounded fixture"),
        "one original child turn and only the accepted inputs"
    );
    let mut expected = Vec::new();
    for (b, input) in boundaries.iter().skip(1).zip(backlog) {
        let terminal = svc
            .store
            .node(b.head.expect("settled head"))
            .await
            .expect("durable reply");
        assert_eq!(terminal.message.role, Role::Assistant);
        let original = svc
            .store
            .node(
                terminal
                    .parent
                    .expect("scripted turn has an original input"),
            )
            .await
            .expect("durable input");
        assert_eq!(original.message.role, Role::User);
        assert_eq!(
            &original.message.text(),
            input,
            "original inputs must advance exactly once, in order"
        );
        let name = svc.public_turn_id(child, b.turn).expect("canonical turn");
        expected.push((
            format!("{}:0", original.id),
            name.to_string(),
            input.clone(),
        ));
    }
    expected
}

pub(super) async fn assert_public_deliveries(
    svc: &Service,
    child: &SessionKey,
    expected: Vec<Identity>,
) {
    let mut cursor = None;
    let mut got = Vec::new();
    loop {
        let page = svc
            .transcript_window(
                child,
                HistoryWindowRequest {
                    pagination: HistoryWindowVersion::ItemsV2,
                    cursor,
                    limit: 3,
                    include_rewound: false,
                },
            )
            .await
            .expect("public page after restart");
        let HistoryWindowOutcome::Page { items, next } = page.outcome else {
            panic!("expected readable history: {:?}", page.outcome);
        };
        assert!(items.len() <= 3);
        for item in items.into_iter().rev() {
            if let HistoryContentPayload::Text(text) = item.content
                && item.role == Some(norte_code_wire::MessageRole::User)
                && text.starts_with("Message from delegator:")
            {
                got.push((
                    item.id.expect("stable public ID"),
                    item.turn_id.expect("original turn ID"),
                    text,
                ));
            }
        }
        if next.is_none() {
            break;
        }
        cursor = next;
    }
    got.reverse();
    assert_eq!(
        got, expected,
        "same original IDs, turns and input order as the committed FIFO"
    );
}
