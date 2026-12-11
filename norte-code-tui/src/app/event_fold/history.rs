//! History replay and the attach notice shown with it.

use crate::ui;

/// Replay a session's history into the stream, replacing what is there.
pub(in crate::app) fn fold_history_event(
    tree: &mut terminalui::Tree,
    model: &crate::ui_model::UiModel,
    page: norte_code_wire::HistoryPage,
) -> bool {
    if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
        let gap = page.earlier_history_unavailable;
        stream.replace_history(page);
        if gap {
            show_frontier(stream);
        }
    }
    push_attach_notice(tree, model);
    true
}

/// Put an older page above what the transcript shows.
pub(in crate::app) fn fold_older_history(
    tree: &mut terminalui::Tree,
    query: &crate::history_paging::HistoryQuery,
    result: Result<norte_code_wire::HistoryPage, crate::client_error::ClientError>,
) -> bool {
    tree.find_mut::<ui::Transcript>("stream")
        .is_some_and(|stream| match result {
            Ok(page) => {
                let gap = page.earlier_history_unavailable;
                let accepted = stream.prepend_history(query, page);
                if accepted && gap {
                    show_frontier(stream);
                }
                accepted
            }
            Err(error) => stream.fail_history_query(query, &error.to_string()),
        })
}

/// Report a history fetch that failed; an empty stream beats a stale one.
pub(in crate::app) fn fold_history_failure(
    tree: &mut terminalui::Tree,
    model: &crate::ui_model::UiModel,
    reason: &crate::client_error::ClientError,
) -> bool {
    if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
        stream.push(ui::Item::Notice {
            text: format!("could not load the session's history · {reason}"),
            tone: ui::Tone::Warn,
        });
    }
    push_attach_notice(tree, model);
    true
}

/// The attach notice, pushed along with the replayed history.
fn push_attach_notice(tree: &mut terminalui::Tree, model: &crate::ui_model::UiModel) {
    let Some(title) = model.session().title.clone() else {
        return;
    };
    super::notice(tree, format!("attached to {title}"), ui::Tone::Neutral);
    if !model.active_session_has_model() {
        super::notice(
            tree,
            "no model selected; 3 Models, Enter to choose".into(),
            ui::Tone::Warn,
        );
    }
}

pub(super) fn rewound(
    tree: &mut terminalui::Tree,
    model: &crate::ui_model::UiModel,
    commands: Option<&tokio::sync::mpsc::Sender<crate::client::UiCommand>>,
) {
    if let Some(stream) = tree.find_mut::<ui::Transcript>("stream") {
        stream.clear_all();
    }
    let queued = model
        .session()
        .key
        .clone()
        .zip(commands)
        .is_some_and(|(session, commands)| {
            commands
                .try_send(crate::client::UiCommand::ReloadHistory(session))
                .is_ok()
        });
    if !queued {
        super::notice(
            tree,
            "History rewound. Reconnect to load it again.".into(),
            ui::Tone::Warn,
        );
    }
}

/// An incomplete historical range is not the failure of the active turn.
pub(super) fn show_frontier(stream: &mut ui::Transcript) {
    stream.push(ui::Item::Notice {
        text: "Earlier history predates verifiable compaction boundaries. The retained messages are shown.".into(),
        tone: ui::Tone::Warn,
    });
}
