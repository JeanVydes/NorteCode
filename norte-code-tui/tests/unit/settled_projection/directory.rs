use super::*;
use crate::{ui, ui_model::SessionAttachmentState};
use norte_code_wire::SessionKey;
use raep_types_v2::{AgentDescriptor, AgentId, SessionId};

#[test]
fn discovery_lists_only_session_refs_and_never_grants_control() {
    let mut model = UiModel::detached();
    let session = SessionId::new("visible").unwrap();
    let agent = |id| AgentDescriptor {
        id: AgentId::new(id).unwrap(),
        name: "profile".into(),
        description: None,
        resources: vec![ResourceRef::Server, ResourceRef::Session(session.clone())],
    };
    list(
        &mut model,
        DiscoveryResult {
            agents: vec![agent("first"), agent("second")],
            operations: vec![],
        },
    );
    assert_eq!(model.sessions.len(), 1);
    assert_eq!(model.agents.len(), 2);
    assert_eq!(model.sessions[0].session_id, "visible");
    assert!(model.registry.focused().is_none());
    assert!(model.session().control_mode.is_none());
    list(
        &mut model,
        DiscoveryResult {
            agents: vec![],
            operations: vec![],
        },
    );
    assert!(model.sessions.is_empty() && model.agents.is_empty());
}

#[tokio::test]
async fn metadata_switch_preserves_draft_and_never_transfers_control() {
    let mut model = UiModel::detached();
    let mut tree = ui::build_tree(&model);
    let endpoint = Endpoint::new("http://127.0.0.1:1", "synthetic").unwrap();
    let mut tabs = super::super::tabs::Tabs::default();
    let session = |key: &str| {
        norte_code_client::into_session_info(SessionSummary {
            session_id: key.into(),
            title: Some(format!("Title {key}")),
            ..Default::default()
        })
    };
    select(&mut model, &mut tree, session("first"));
    assert!(tabs.fold(&mut model, &mut tree, &endpoint).unwrap());
    tree.find_mut::<ui::Composer>("composer")
        .unwrap()
        .insert_draft_text_for_test("draft in first");
    select(&mut model, &mut tree, session("second"));
    assert!(tabs.fold(&mut model, &mut tree, &endpoint).unwrap());
    assert_eq!(model.session().title.as_deref(), Some("Title second"));
    assert_eq!(
        model.session().attachment,
        SessionAttachmentState::Disconnected
    );
    assert!(model.session().control_mode.is_none());
    assert!(
        tree.find::<ui::Composer>("composer")
            .unwrap()
            .draft()
            .text()
            .is_empty()
    );
    select(&mut model, &mut tree, session("first"));
    assert!(!tabs.fold(&mut model, &mut tree, &endpoint).unwrap());
    assert_eq!(model.registry.focused(), Some(&SessionKey::new("first")));
    assert_eq!(
        tree.find::<ui::Composer>("composer")
            .unwrap()
            .draft()
            .text(),
        "draft in first"
    );
    drop(model);
    assert_eq!(tabs.close().await, Ok(()));
}

/// The UI must let the user return to a prompt whose network task is
/// holding the dialogue. No simulated server, sleeps, or polling needed.
#[tokio::test(flavor = "current_thread")]
async fn mounted_switch_does_not_wait_for_the_sender_or_cancel_the_wrong_session() {
    use super::super::super::{Projection, request_cancel};
    use tokio::sync::oneshot;
    let mut model = UiModel::detached();
    let mut tree = ui::build_tree(&model);
    let endpoint = Endpoint::new("http://127.0.0.1:1", "synthetic").unwrap();
    let mut tabs = super::super::tabs::Tabs::default();
    let (mut directory, commands) = Directory::new(endpoint.clone());
    let session = |id: &str| SessionSummary {
        session_id: id.to_owned(),
        title: Some(id.to_owned()),
        ..Default::default()
    };
    let mount_tab =
        |model: &mut UiModel, tree: &mut Tree, tabs: &mut super::super::tabs::Tabs, id| {
            select(
                model,
                tree,
                norte_code_client::into_session_info(session(id)),
            );
            assert!(tabs.fold(model, tree, &endpoint).unwrap());
            let (tx, rx) = oneshot::channel();
            let Some(Projection::Waiting { input, cancel, .. }) =
                &mut model.session_mut().projection
            else {
                panic!("missing prompt mount");
            };
            // Exercise the post-submit signal slot without starting network I/O.
            drop(input.take());
            *cancel = Some(tx);
            rx
        };
    let mut first = mount_tab(&mut model, &mut tree, &mut tabs, "first");
    let original = tabs.focused_dialogue(&model).unwrap().clone();
    let _busy = original.try_lock().unwrap();
    let mut second = mount_tab(&mut model, &mut tree, &mut tabs, "second");
    // A blocked RAEP discovery is independent of the already mounted tabs.
    directory.discovery_task = Some(tokio::spawn(std::future::pending()));
    let discovery = directory.discovery_task.as_ref().unwrap().id();
    commands.try_send(UiCommand::Refresh).unwrap();
    assert!(!directory.fold(&mut model, &mut tree, &mut tabs));
    assert_eq!(directory.discovery_task.as_ref().unwrap().id(), discovery);
    commands
        .try_send(UiCommand::OpenSession {
            session: Box::new(session("first")),
        })
        .unwrap();
    assert!(directory.fold(&mut model, &mut tree, &mut tabs));
    assert!(directory.pending.is_none());
    assert_eq!(directory.discovery_task.as_ref().unwrap().id(), discovery);
    assert!(tabs.same_focus(&model, Some(&original)));
    assert!(model.session().control_mode.is_none());
    assert!(request_cancel(&mut model));
    assert!(!request_cancel(&mut model));
    assert_eq!(first.try_recv(), Ok(()));
    assert_eq!(second.try_recv(), Err(oneshot::error::TryRecvError::Empty));
    assert!(!apply_info(
        &mut model,
        norte_code_client::into_session_info(session("second"))
    ));
    assert_eq!(model.session().title.as_deref(), Some("first"));
    let key = SessionKey::new("first");
    model.forget_session(&key);
    model.workspace.forget(&key);
    app::restore_session_workspace(&mut tree, &mut model);
    tabs.fold(&mut model, &mut tree, &endpoint).unwrap();
    let _reopened = mount_tab(&mut model, &mut tree, &mut tabs, "first");
    assert_eq!(model.registry.focused(), Some(&key));
    assert!(!tabs.same_focus(&model, Some(&original)));
    // Do not yield: dropping the tab set aborts every queued read.
    drop(tabs);
}
