use super::*;

#[test]
fn a_widget_read_must_belong_to_its_own_tab() {
    let session = SessionKey::new("selected");
    let watch = |selected| Watch {
        session: session.clone(),
        scope: Some(Scope {
            selection: PluginSelection {
                session: selected,
                provider: None,
                model: None,
            },
            widgets: vec![WidgetKey {
                plugin: "example".into(),
                widget: norte_code_wire::plugin_widgets::WidgetId::new("count"),
            }],
        }),
    };
    assert!(watch(None).active_scope().is_none());
    assert!(
        watch(Some(SessionKey::new("other")))
            .active_scope()
            .is_none()
    );
    assert!(watch(Some(session.clone())).active_scope().is_some());
}

#[test]
fn plugin_result_is_a_notice_or_a_user_facing_error() {
    let changed = norte_code_client::PluginChange {
        name: "example".into(),
        operation: "installed".into(),
    };
    assert!(
        matches!(ClientEvent::plugin_outcome(Ok(changed)), ClientEvent::Notice { text } if text.contains("installed"))
    );
    let failure = crate::client_error::ClientError::plugin("not allowed");
    assert!(
        matches!(ClientEvent::plugin_outcome(Err(failure)), ClientEvent::SendFailed { reason } if reason.to_string().contains("not allowed"))
    );
}
