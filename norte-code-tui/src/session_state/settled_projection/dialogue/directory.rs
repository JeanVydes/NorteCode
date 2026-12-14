//! Session navigation is a UI operation. All network work goes through the
//! same client as the CLI. Discovery is not an attachment or a controller grant.
use super::{Binding, Dialogue, Endpoint, Tree, UiModel, validate_session};
use crate::{app, client::UiCommand, ui_model::Tab};
use norte_code_client::prompt::{discover, open_session, session_info};
use norte_code_wire::{AgentRef, AgentSummary, SessionInfo, SessionSummary};
use raep_types_v2::{DiscoveryResult, ResourceRef};
use std::collections::HashSet;
use tokio::{sync::mpsc, task::JoinHandle};

pub(super) struct Directory {
    pub endpoint: Endpoint,
    commands: mpsc::Receiver<UiCommand>,
    pending: Option<JoinHandle<Result<Update, &'static str>>>,
    discovery_task: Option<JoinHandle<Result<DiscoveryResult, super::PromptError>>>,
    listing: bool,
}

impl Drop for Directory {
    fn drop(&mut self) {
        if let Some(task) = self.discovery_task.take() {
            task.abort();
        }
        if let Some(task) = self.pending.take() {
            task.abort();
        }
    }
}

struct Update {
    origin: Option<Dialogue>,
    info: Box<SessionInfo>,
}

impl Directory {
    pub fn new(endpoint: Endpoint) -> (Self, mpsc::Sender<UiCommand>) {
        let (send, commands) = mpsc::channel(32);
        (
            Self {
                endpoint,
                commands,
                pending: None,
                discovery_task: None,
                listing: false,
            },
            send,
        )
    }

    pub fn fold(
        &mut self,
        model: &mut UiModel,
        tree: &mut Tree,
        tabs: &mut super::tabs::Tabs,
    ) -> bool {
        use futures_util::FutureExt;
        let mut changed = false;
        // A read-only directory refresh must not gate access to a mounted
        // session: the user may need to return immediately to cancel a turn.
        if let Some(result) = self
            .discovery_task
            .as_mut()
            .and_then(|task| task.now_or_never())
        {
            self.discovery_task = None;
            match result {
                Ok(Ok(result)) => list(model, result),
                _ => app::operation_notice(tree, "Could not discover sessions"),
            }
            changed = true;
        }
        if let Some(task) = self.pending.as_mut() {
            let Some(result) = task.now_or_never() else {
                return changed;
            };
            self.pending = None;
            match result {
                Ok(Ok(Update { origin, info })) => {
                    // A close/reopen can have the same key but a different
                    // dialogue. Never switch the user away from a newer choice.
                    if tabs.same_focus(model, origin.as_ref()) {
                        select(model, tree, *info);
                    } else {
                        app::operation_notice(
                            tree,
                            "Session selection changed; check Sessions to open it",
                        );
                    }
                }
                Ok(Err(message)) => app::operation_notice(tree, message),
                Err(_) => app::operation_notice(
                    tree,
                    "Session operation interrupted; verify before retrying",
                ),
            }
            changed = true;
        }
        let listing = model.tab == Tab::Sessions;
        let refresh = listing && !self.listing;
        self.listing = listing;
        let intent = if refresh {
            Some(UiCommand::Refresh)
        } else {
            self.commands.try_recv().ok()
        };
        let Some(intent) = intent else { return changed };
        let existing = match intent {
            UiCommand::Refresh => {
                if self.discovery_task.is_none() {
                    let endpoint = self.endpoint.clone();
                    self.discovery_task = Some(tokio::spawn(async move {
                        discover(&endpoint, Binding::HttpSse).await
                    }));
                }
                return changed;
            }
            UiCommand::OpenSession { session } => {
                let key = norte_code_wire::SessionKey::new(&session.session_id);
                // A running prompt owns the dialogue mutex until settlement.
                // Switching to its already-mounted tab must not wait for it:
                // the user may be coming back specifically to cancel it.
                if model.registry.state(&key).is_some() && tabs.refresh_info(&key) {
                    focus(model, tree, &key);
                    return true;
                }
                Some(session.session_id)
            }
            UiCommand::NewDraft { model: None } => None,
            UiCommand::RefreshRail(key) => {
                tabs.refresh_rail(&key);
                return changed;
            }
            UiCommand::ReloadHistory(key) => {
                tabs.read(&key, None);
                return changed;
            }
            UiCommand::FetchOlderHistory { session, query } => {
                tabs.read(&session, Some(query));
                return changed;
            }
            UiCommand::CloseSessionTab(_) => return changed,
            UiCommand::WatchPluginWidgets(wanted) if wanted.iter().all(|w| w.scope.is_none()) => {
                return changed;
            }
            _ => {
                app::operation_notice(
                    tree,
                    "Operation unavailable on this connection; nothing sent",
                );
                return true;
            }
        };
        // Do not apply an inventory captured before a remote create/open.
        // The next visit to Sessions requests a fresh inventory.
        if let Some(task) = self.discovery_task.take() {
            task.abort();
            self.listing = false;
        }
        let origin = tabs.focused_dialogue(model).cloned();
        let endpoint = self.endpoint.clone();
        self.pending = Some(tokio::spawn(async move {
            let id = open_session(&endpoint, Binding::HttpSse, None, existing.as_deref())
                .await
                .map_err(|_| "Could not confirm session; check Sessions before retrying")?;
            validate_session(&id).map_err(|_| "Invalid session identifier")?;
            // This is the first observation of a session without a local tab.
            let info = session_info(&endpoint, Binding::HttpSse, &id)
                .await
                .map_err(|_| "Could not load session metadata; check Sessions before retrying")?;
            if info.session.as_str() != id.as_str() {
                return Err("Session identity mismatch");
            }
            Ok(Update {
                origin,
                info: Box::new(info),
            })
        }));
        changed
    }
}

fn list(model: &mut UiModel, discovery: DiscoveryResult) {
    let mut seen = HashSet::new();
    model.agents.clear();
    model.sessions.clear();
    for agent in discovery.agents {
        model.agents.push(AgentSummary {
            id: agent.id.to_string(),
            ..Default::default()
        });
        for reference in agent.resources {
            let ResourceRef::Session(session) = reference else {
                continue;
            };
            if validate_session(&session).is_err() || !seen.insert(session.clone()) {
                continue;
            }
            model.sessions.push(SessionSummary {
                session_id: session.to_string(),
                agent: Some(AgentRef {
                    id: agent.id.to_string(),
                    ..Default::default()
                }),
                ..Default::default()
            });
        }
    }
}

fn focus(model: &mut UiModel, tree: &mut Tree, target: &norte_code_wire::SessionKey) {
    let leaving = model.registry.focused().cloned();
    if leaving.as_ref() != Some(target) {
        model.focus_session(target);
        app::swap_session_workspace(tree, model, leaving.as_ref());
    }
}

fn select(model: &mut UiModel, tree: &mut Tree, info: SessionInfo) {
    focus(model, tree, &info.session);
    apply_info(model, info);
}

/// Late metadata can update its own view only. In particular it cannot
/// change the foreground tab or recreate a closed conversation.
pub(super) fn apply_info(model: &mut UiModel, info: SessionInfo) -> bool {
    if model.registry.focused() != Some(&info.session)
        || model.session().key.as_ref() != Some(&info.session)
    {
        return false;
    }
    let state = model.session_mut();
    state.title = info.title;
    state.provider = info.provider;
    state.model = info.model.map(|id| AgentRef {
        id,
        ..Default::default()
    });
    state.reasoning = info.reasoning;
    state.is_subagent = info.parent.is_some();
    state.session_phase = Some(info.phase);
    true
}

#[cfg(test)]
#[path = "../../../../tests/unit/settled_projection/directory.rs"]
mod tests;
