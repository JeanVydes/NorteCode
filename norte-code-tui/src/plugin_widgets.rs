//! Follows invalidations for the widgets selected by this TUI.
//!
//! Each open session can have its own rail, and each rail names its own
//! widgets, so the follower keeps one subscription and one invalidation cursor
//! per session. A session that stops being polled (because the reader moved to
//! another tab and it is not working) keeps its last snapshot and resumes from
//! its own cursor, so switching tabs never shows another session's numbers.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use norte_code_client::api::RestClient;
use norte_code_wire::SessionKey;
use norte_code_wire::plugin_widgets::{PluginSelection, PluginWidgetRequest, WidgetKey};
use tokio::sync::{mpsc, watch};

use crate::client::{ClientEvent, UiCommand};
use crate::ui_model::UiModel;

/// The widgets one session asked to follow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Scope {
    pub(crate) selection: PluginSelection,
    pub(crate) widgets: Vec<WidgetKey>,
}

/// What the follower should be doing for one session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Watch {
    /// The session the widgets belong to.
    pub(crate) session: SessionKey,
    /// The widgets to follow, or `None` to stop polling this session.
    pub(crate) scope: Option<Scope>,
}

/// The full set the interface wants followed right now.
pub(crate) type WatchSet = Vec<Watch>;

/// Follow every session's widgets, each with its own cursor.
///
/// Polling is per session and independent: one session's request failing, or
/// its scope being paused, leaves the others untouched.
pub(crate) async fn follow(
    api: Arc<RestClient>,
    mut wanted: watch::Receiver<WatchSet>,
    events: mpsc::Sender<ClientEvent>,
) {
    let mut cursors: HashMap<SessionKey, Option<u64>> = HashMap::new();

    loop {
        let current = wanted.borrow_and_update().clone();
        let active = current
            .iter()
            .filter_map(|watch| {
                watch
                    .scope
                    .clone()
                    .map(|scope| (watch.session.clone(), scope))
            })
            .collect::<HashMap<_, _>>();
        // A session that dropped out of the set resumes from scratch next time.
        cursors.retain(|session, _| active.contains_key(session));

        if active.is_empty() {
            if wanted.changed().await.is_err() {
                return;
            }
            continue;
        }

        let mut requests = active
            .iter()
            .map(|(session, scope)| {
                (
                    session.clone(),
                    scope.clone(),
                    PluginWidgetRequest {
                        selection: scope.selection.clone(),
                        widgets: scope.widgets.clone(),
                        after: cursors.get(session).copied().flatten(),
                    },
                )
            })
            .collect::<Vec<_>>();

        let mut answered = Vec::with_capacity(requests.len());
        let mut interrupted = false;
        for (session, scope, request) in requests.drain(..) {
            let result = tokio::select! {
                biased;
                change = wanted.changed() => {
                    if change.is_err() { return; }
                    None
                }
                result = api.plugin_widgets(&request) => Some(result),
                () = events.closed() => return,
            };
            let Some(result) = result else {
                interrupted = true;
                break;
            };
            answered.push((session, scope, result));
        }

        for (session, scope, result) in answered {
            let Ok(snapshot) = result else {
                // The poll failed: drop the cursor so the session starts over,
                // and tell the interface its snapshot is stale only if it had
                // one, so a rail does not flash empty on every hiccup.
                let had_cursor = cursors.get(&session).copied().flatten().is_some();
                cursors.insert(session.clone(), None);
                if had_cursor
                    && events
                        .send(ClientEvent::PluginWidgets(scope, Vec::new()).for_session(&session))
                        .await
                        .is_err()
                {
                    return;
                }
                continue;
            };
            cursors.insert(session.clone(), Some(snapshot.revision));
            if events
                .send(ClientEvent::PluginWidgets(scope, snapshot.updates).for_session(&session))
                .await
                .is_err()
            {
                return;
            }
        }

        if !interrupted {
            tokio::select! {
                change = wanted.changed() => if change.is_err() { return; },
                () = tokio::time::sleep(Duration::from_secs(5)) => {},
            }
        }
    }
}

/// Sends the follower the set of widgets to follow, when it changes.
#[derive(Default)]
pub(crate) struct Subscription {
    sent: Option<(mpsc::Sender<UiCommand>, WatchSet)>,
}

impl Subscription {
    pub(crate) fn sync(&mut self, commands: Option<&mpsc::Sender<UiCommand>>, model: &UiModel) {
        let Some(commands) = commands else {
            self.sent = None;
            return;
        };
        let wanted = model.plugin_watch_set();
        if self
            .sent
            .as_ref()
            .is_some_and(|(sender, previous)| sender.same_channel(commands) && *previous == wanted)
        {
            return;
        }
        if commands
            .try_send(UiCommand::WatchPluginWidgets(wanted.clone()))
            .is_ok()
        {
            self.sent = Some((commands.clone(), wanted));
        }
    }
}
