use super::*;

#[test]

fn deleting_an_environment_key_shows_a_toast() {
    use std::collections::HashMap;

    let mut model = UiModel::detached();
    model.tab = Tab::Models;
    let mut tree = ui::build_tree(&model);
    ui::sync_views(&mut tree, &model);
    tree.find_mut::<ui::ModelsPage>("models")
        .expect("models")
        .set_data(ui::ModelsData {
            models: vec![crate::test_support::model_info("openrouter", "one")],
            key_status: HashMap::from([(
                "openrouter".to_owned(),
                crate::test_support::provider_key_status(
                    norte_code_wire::ProviderKeySource::Environment,
                    &["OPENROUTER_API_KEY"],
                ),
            )]),
            active: None,
        });
    assert!(tree.focus("models"));

    let (send, mut commands_rx) = mpsc::channel(4);
    let mut commands = Some(send);
    let mut events: Option<mpsc::Receiver<ClientEvent>> = None;
    handle_key(
        &mut tree,
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL),
        &mut commands,
        &mut events,
        &mut model,
        None,
    );

    assert!(
        tree.find::<ui::ToastHost>("toast")
            .expect("toast")
            .is_active()
    );
    let painted = crate::test_support::rendered(&mut tree);
    assert!(painted.contains("only saved keys can be removed"));
    assert!(
        !tree
            .find::<ui::ModelsPage>("models")
            .expect("models")
            .confirming_delete()
    );
    assert!(commands_rx.try_recv().is_err());
}
#[test]

fn enter_confirms_delete_and_closes_the_overlay() {
    let mut model = UiModel::detached();
    model.tab = Tab::Sessions;
    let mut tree = ui::build_tree(&model);
    tree.find_mut::<ui::SessionsPage>("sessions")
        .expect("sessions page")
        .set_data(
            vec![norte_code_wire::SessionSummary {
                session_id: "doomed".to_owned(),
                ..Default::default()
            }],
            None,
            crate::session_stats::SharedUsage::default(),
        );
    ui::sync_views(&mut tree, &model);
    assert!(tree.focus("sessions"));
    let mut commands = None;
    let mut events = None;

    handle_key(
        &mut tree,
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE),
        &mut commands,
        &mut events,
        &mut model,
        None,
    );
    assert_eq!(tree.focused_id(), Some("delete_confirm"));

    handle_key(
        &mut tree,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &mut commands,
        &mut events,
        &mut model,
        None,
    );

    assert_eq!(
        tree.focused_id(),
        Some("sessions"),
        "confirm must close the delete overlay and return focus"
    );
}
