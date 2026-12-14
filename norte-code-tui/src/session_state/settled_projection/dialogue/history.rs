//! A tab owns one read at a time, including while its view is parked.
//! Never replace or prepend rows between an optimistic input and its receipt.
use super::{
    Dialogue, FutureExt, JoinHandle, Projection, PromptError, READY, Tree, UiModel, app, ui,
};
use crate::{client_error::ClientError, history_paging::HistoryQuery};
use norte_code_wire::{HistoryPage, HistoryPageRequest};

pub(super) const LOADING: &str = "Loading session history · Ctrl-Q exits";

#[derive(Default)]
pub(super) struct Reader {
    pending: Option<Read>,
    older: Option<HistoryQuery>,
    reload: bool,
}

struct Read {
    client: Dialogue,
    query: Option<HistoryQuery>,
    task: Option<JoinHandle<Result<HistoryPage, PromptError>>>,
}

impl Drop for Read {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

impl Reader {
    pub fn request(&mut self, client: &Dialogue, query: Option<HistoryQuery>) {
        // The transcript dispatches one exclusive older-page ticket at a time.
        if self.pending.is_some() {
            if let Some(query) = query {
                self.older = Some(query);
            } else {
                self.reload = true;
            }
            return;
        }
        self.pending = Some(Read {
            client: client.clone(),
            query,
            task: None,
        });
    }

    pub fn fold(&mut self, model: &mut UiModel, tree: &mut Tree, settled: bool) -> bool {
        let Some(read) = self.pending.as_mut() else {
            return false;
        };
        let state = model.session_mut();
        let waiting = matches!(
            state.projection,
            Some(Projection::Waiting { input: Some(_), .. })
        );
        if !waiting && !settled {
            return false;
        }
        if read.task.is_none() {
            let client = read.client.clone();
            let request = HistoryPageRequest {
                before_turn_id: read.query.as_ref().map(|query| query.before.clone()),
                limit: 100,
            };
            read.task = Some(tokio::spawn(async move {
                client.lock().await.history_page(request).await
            }));
            if read.query.is_none() && !settled {
                state.loading_history = true;
                state.prompt_status = Some(LOADING);
            }
            return true;
        }
        let Some(result) = read.task.as_mut().and_then(|task| task.now_or_never()) else {
            return false;
        };
        // A missing replay prefix is not a failed page fetch. The existing
        // dialogue has no usable cursor, so preserve the draft and do not
        // optimistically append a row. Only a new mount clears the gap.
        let gap = matches!(
            &result,
            Ok(Err(PromptError::Rejected(
                raep_types_v2::ErrorCode::Standard(
                    raep_types_v2::StandardErrorCode::ReplayUnavailable,
                )
            )))
        );
        if !settled && let Some(Projection::Waiting { replay_gap, .. }) = &mut state.projection {
            // Paged reads can finish after another turn advanced the cursor.
            // Only a full read holds the composer until this fold.
            *replay_gap |= read.query.is_none() && gap;
            if *replay_gap {
                state.prompt_status = Some("Replay unavailable · draft preserved · Ctrl-Q exits");
            } else if read.query.is_none() {
                state.prompt_status = Some(READY);
            }
        }
        let result = match result {
            Ok(Ok(page)) => Ok(page),
            _ => Err(ClientError::history("session history unavailable")),
        };
        if let Some(query) = &read.query {
            app::fold_older_history(tree, query, result);
        } else {
            state.loading_history = false;
            match result {
                Ok(page) => {
                    if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
                        let gap = page.earlier_history_unavailable;
                        stream.replace_history(page);
                        if gap {
                            app::show_frontier(stream);
                        }
                    }
                }
                Err(_) => app::operation_notice(
                    tree,
                    "Session history unavailable; displayed rows may be incomplete",
                ),
            }
        }
        if self.reload {
            self.reload = false;
            read.query = None;
            read.task = None;
        } else if let Some(query) = self.older.take() {
            read.query = Some(query);
            read.task = None;
        } else {
            self.pending = None;
        }
        true
    }
}

#[cfg(test)]
#[path = "../../../../tests/unit/settled_projection/history.rs"]
mod tests;
