use super::super::{Binding, Endpoint, ExistingTextSession};
use super::*;
use norte_code_wire::{HistoryItem, HistoryItemKind, MessageRole};

#[tokio::test]
async fn late_history_never_replaces_a_live_submission_or_rearms_an_unknown_outcome() {
    let (mut model, mut tree, id, _, _) = super::super::super::tests::fixture();
    let _apply = super::super::mount(&mut model, &tree, &id, 0).unwrap();
    let mut reader = Reader::default();
    let endpoint = Endpoint::new("http://127.0.0.1:1", "synthetic").unwrap();
    let client = Dialogue::new(tokio::sync::Mutex::new(ExistingTextSession::new(
        endpoint,
        Binding::HttpSse,
        id,
    )));
    reader.request(&client, None);
    let read = reader.pending.as_mut().unwrap();
    read.task = Some(tokio::spawn(async {
        Ok(HistoryPage {
            earlier_history_unavailable: false,
            items: vec![HistoryItem {
                id: "item".into(),
                kind: HistoryItemKind::User,
                content: "saved".into(),
                created_at: 0,
                turn_id: Some("original".into()),
                role: MessageRole::User,
                provenance: None,
                call_id: None,
            }],
            has_more: true,
            next: Some("opaque-cursor".into()),
        })
    }));
    while !read.task.as_ref().unwrap().is_finished() {
        tokio::task::yield_now().await;
    }
    assert!(!reader.fold(&mut model, &mut tree, false));
    assert!(
        tree.find::<ui::Transcript>("stream")
            .unwrap()
            .items()
            .is_empty()
    );
    model.session_mut().prompt_status = Some(super::super::UNKNOWN);
    assert!(reader.fold(&mut model, &mut tree, true));
    assert_eq!(model.session().prompt_status, Some(super::super::UNKNOWN));
    let stream = tree.find_mut::<ui::Transcript>("stream").unwrap();
    assert_eq!(stream.items().len(), 1);
    stream.scroll(isize::MIN);
    stream.scroll(-1);
    assert_eq!(stream.take_history_query().unwrap().before, "opaque-cursor");
}

#[tokio::test]
async fn replay_gap_keeps_draft_and_suppresses_send_even_after_a_transient_read_failure() {
    use super::super::super::{mount, submit};
    use tokio::sync::oneshot;
    let (mut model, _, id, _, _) = super::super::super::tests::fixture();
    let mut tree = ui::build_tree(&model);
    let _apply = mount(&mut model, &tree, &id, 0).unwrap();
    let (send, mut wire) = oneshot::channel();
    let Some(Projection::Waiting { input, .. }) = &mut model.session_mut().projection else {
        panic!("missing prompt mount");
    };
    *input = Some(send);
    tree.find_mut::<ui::Composer>("composer")
        .unwrap()
        .insert_draft_text_for_test("unsent");
    let client = Dialogue::new(tokio::sync::Mutex::new(ExistingTextSession::new(
        Endpoint::new("http://127.0.0.1:1", "synthetic").unwrap(),
        Binding::HttpSse,
        id,
    )));
    let mut reader = Reader::default();
    for failure in [
        PromptError::Rejected(raep_types_v2::ErrorCode::Standard(
            raep_types_v2::StandardErrorCode::ReplayUnavailable,
        )),
        PromptError::Attach,
    ] {
        reader.request(&client, None);
        let read = reader.pending.as_mut().unwrap();
        read.task = Some(tokio::spawn(async move { Err(failure) }));
        while !read.task.as_ref().unwrap().is_finished() {
            tokio::task::yield_now().await;
        }
        assert!(reader.fold(&mut model, &mut tree, false));
        assert!(!model.session().loading_history);
        assert!(
            model
                .session()
                .prompt_status
                .unwrap()
                .starts_with("Replay unavailable")
        );
        submit(&mut model, &mut tree);
        assert_eq!(wire.try_recv(), Err(oneshot::error::TryRecvError::Empty));
        assert_eq!(
            tree.find::<ui::Composer>("composer")
                .unwrap()
                .draft()
                .text(),
            "unsent"
        );
        assert!(
            tree.find::<ui::Transcript>("stream")
                .unwrap()
                .items()
                .is_empty()
        );
    }
}
