//! Sessions keep their own worker and view. Switching tabs does not reattach
//! or duplicate a pending submission; closing drops the local receiver only.
use super::{
    Binding, Dialogue, Endpoint, ExistingTextSession, Outcome, Run, SessionId, SessionKey, Tree,
    UiModel, io, start, validate_session,
};
use std::{collections::HashMap, collections::hash_map::Entry};

#[derive(Default)]
pub(super) struct Tabs(HashMap<SessionKey, (SessionId, Dialogue, Run)>);

impl Tabs {
    pub fn focused_dialogue(&self, model: &UiModel) -> Option<&Dialogue> {
        self.0
            .get(model.registry.focused()?)
            .map(|(_, client, _)| client)
    }

    pub fn same_focus(&self, model: &UiModel, origin: Option<&Dialogue>) -> bool {
        match (origin, self.focused_dialogue(model)) {
            (Some(before), Some(current)) => std::sync::Arc::ptr_eq(before, current),
            (None, None) => model.registry.focused().is_none(),
            _ => false,
        }
    }

    pub fn refresh_info(&mut self, key: &SessionKey) -> bool {
        let Some((_, client, run)) = self.0.get_mut(key) else {
            return false;
        };
        run.jobs.refresh_info(client);
        true
    }

    pub fn refresh_rail(&mut self, key: &SessionKey) {
        if let Some((_, client, run)) = self.0.get_mut(key) {
            run.jobs.request(client);
        }
    }

    pub fn read(&mut self, key: &SessionKey, query: Option<crate::history_paging::HistoryQuery>) {
        if let Some((_, client, run)) = self.0.get_mut(key) {
            run.history.request(client, query);
        }
    }

    pub fn fold(
        &mut self,
        model: &mut UiModel,
        tree: &mut Tree,
        endpoint: &Endpoint,
    ) -> io::Result<bool> {
        self.0.retain(|key, _| model.registry.state(key).is_some());
        let mut changed = false;
        if let Some(key) = model.registry.focused().cloned()
            && let Entry::Vacant(slot) = self.0.entry(key.clone())
        {
            let id =
                SessionId::new(key.as_str()).map_err(|_| io::Error::other("invalid session"))?;
            validate_session(&id)?;
            let client = Dialogue::new(tokio::sync::Mutex::new(ExistingTextSession::new(
                endpoint.clone(),
                Binding::HttpSse,
                id.clone(),
            )));
            let worker = start(model, tree, client.clone(), &id, 0)?;
            let mut history = super::history::Reader::default();
            history.request(&client, None);
            slot.insert((
                id,
                client,
                Run {
                    history,
                    worker: Some(worker),
                    ..Run::default()
                },
            ));
            changed = true;
        }
        for (key, (id, _, run)) in &mut self.0 {
            if model.registry.focused() == Some(key) {
                changed |= run.fold(model, tree, key, id)?;
            } else if let Some(mut parked) = model.workspace.take(key) {
                let visible = model.registry.replace_focus(Some(key.clone()));
                let result = if let Some(view) = parked.transcript.as_mut() {
                    run.fold(model, view, key, id)
                } else {
                    Err(io::Error::other("missing parked transcript"))
                };
                model.registry.replace_focus(visible);
                model.workspace.put(key, parked);
                changed |= result?;
            }
        }
        Ok(changed)
    }

    pub async fn close(self) -> Outcome {
        let results =
            futures_util::future::join_all(self.0.into_values().map(|(_, _, run)| run.close()))
                .await;
        results.into_iter().collect()
    }
}
