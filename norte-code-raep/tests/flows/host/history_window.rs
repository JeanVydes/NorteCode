//! The same imported session served by the v1 turn-page test, read through negotiated v2.
use super::*;
use norte_code_wire::{
    HISTORY_WINDOW_FRAME, HistoryWindowOutcome, HistoryWindowReply, HistoryWindowRequest,
    HistoryWindowVersion,
};

pub(super) async fn check_private_pages(host: &NorteCodeRaepHost, session: &str) {
    let mut events = host.subscribe();
    let mut cursor = None;
    let mut pages = Vec::new();
    loop {
        let request = HistoryWindowRequest {
            pagination: HistoryWindowVersion::ItemsV2,
            limit: 3,
            cursor,
            include_rewound: false,
        };
        let mut get = Envelope::new(standard(StandardFrameType::HistoryGet), payload(request), 2);
        session.clone_into(&mut get.session_id);
        let id = get.id.clone();
        let response = host.handle(get).await.expect("v2 history");
        let [frame] = response.as_slice() else {
            panic!("exactly one private reply")
        };
        assert_eq!(
            frame.kind,
            FrameType::Extension(HISTORY_WINDOW_FRAME.into())
        );
        assert_eq!(frame.reference.as_ref(), Some(&id));
        assert_eq!(frame.session_id, session);
        assert!(frame.seq.is_none(), "private query must not advance replay");
        let reply: HistoryWindowReply =
            serde_json::from_value(frame.payload.clone()).expect("versioned reply");
        let HistoryWindowOutcome::Page { items, next } = reply.outcome else {
            panic!("expected page")
        };
        assert!(items.len() <= 3 && !items.is_empty());
        pages.push(items);
        assert!(pages.len() <= 11);
        if next.is_none() {
            break;
        }
        cursor = next;
    }
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    assert_eq!(pages.len(), 11);
    let texts: Vec<_> = pages
        .into_iter()
        .rev()
        .flatten()
        .map(|item| match item.content {
            norte_code_wire::HistoryContentPayload::Text(s) => s,
            norte_code_wire::HistoryContentPayload::Structured(s) => s.content,
        })
        .collect();
    assert_eq!(
        texts,
        (0..32).map(|i| format!("message-{i}")).collect::<Vec<_>>()
    );
}
