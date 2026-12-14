//! Scoped widget observations and per-key invalidation.
use super::{
    Arc, Duration, MAX_WIDGET_RESPONSE_BYTES, PluginInvocation, PluginSelection,
    PluginWidgetRequest, RwLock, SessionAccess, SessionView, View, Widget, WidgetRevisions,
    WidgetUpdate, watch,
};
pub(super) async fn wait_for_revision(
    revisions: &mut watch::Receiver<WidgetRevisions>,
    request: &PluginWidgetRequest,
) -> u64 {
    let _ = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let changed = {
                let state = revisions.borrow_and_update();
                request.widgets.is_empty()
                    || request
                        .widgets
                        .iter()
                        .any(|key| !state.by_widget.contains_key(key))
                    || request.after != Some(state.latest(&request.widgets))
            };
            if changed || revisions.changed().await.is_err() {
                break;
            }
        }
    })
    .await;
    // Read the revision before asking the plugins. An update that races with
    // evaluation will remain visible to the client's next request.
    revisions.borrow().latest(&request.widgets)
}

/// What the plugin is told about the session it acts on.
#[must_use]
pub fn invocation(selection: PluginSelection, view: SessionView) -> PluginInvocation {
    PluginInvocation {
        selection,
        title: view.title,
        context_usage: view.context_usage,
    }
}

pub(super) fn session_access(
    sessions: &RwLock<Option<Arc<SessionAccess>>>,
) -> Option<Arc<SessionAccess>> {
    sessions
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

pub(super) fn widget_updates(
    registry: &View,
    request: PluginWidgetRequest,
    access: Option<&SessionAccess>,
) -> Vec<WidgetUpdate> {
    let view = request
        .selection
        .session
        .as_ref()
        .zip(access)
        .map(|(session, caps)| (caps.read)(session));
    let invocation = invocation(request.selection, view.unwrap_or_default());
    let mut bytes_left = MAX_WIDGET_RESPONSE_BYTES;
    request
        .widgets
        .into_iter()
        .filter_map(|key| {
            if !registry
                .permits
                .get(&key.plugin)
                .is_some_and(|permit| permit.active())
            {
                return None;
            }
            let mut view = registry.plugins.widget(&key, &invocation)?;
            for widget in &mut view.content {
                if let Widget::Sparkline { samples, .. } = widget {
                    samples.retain(|value| value.is_finite());
                }
            }
            let update = WidgetUpdate { key, view };
            let bytes = serde_json::to_vec(&update).ok()?.len().saturating_add(1);
            bytes_left = bytes_left.checked_sub(bytes)?;
            Some(update)
        })
        .collect()
}
