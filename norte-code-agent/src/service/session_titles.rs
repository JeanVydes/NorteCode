//! Model-generated titles for untitled sessions.

use std::sync::Arc;

use norte::{Message, MessageStatus};
use norte_code_wire::{ServerEvent, ServerEventKind, SessionKey, SessionTitleSource};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::runtime::EngineEvent;

use super::mapping::emit;
use super::models::resolve_reasoning;
use super::{Service, ServiceError};

use norte_code_prompts::SESSION_TITLE as TITLE_SYSTEM_PROMPT;

const FIRST_MESSAGE_CHARS: usize = 4_000;
const TITLE_MAX_OUTPUT_TOKENS: u64 = 1024;

/// A title the model returned, after validation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct SessionTitle(String);

#[derive(Debug, thiserror::Error)]
pub(super) enum TitleError {
    #[error("the title generator returned no usable text")]
    Empty,
    #[error(transparent)]
    Service(#[from] ServiceError),
    #[error(transparent)]
    Norte(#[from] norte::Error),
}

impl SessionTitle {
    fn parse(raw: &str) -> Result<Self, TitleError> {
        let line = raw
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .ok_or(TitleError::Empty)?;
        let cleaned = line
            .trim_matches(|ch| matches!(ch, '"' | '\'' | '`' | '*' | '#'))
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if cleaned.is_empty() {
            return Err(TitleError::Empty);
        }
        let title = cleaned
            .chars()
            .take(40)
            .collect::<String>()
            .trim_end()
            .to_owned();
        if title.is_empty() {
            return Err(TitleError::Empty);
        }
        Ok(Self(title))
    }

    fn as_str(&self) -> &str {
        &self.0
    }

    fn into_string(self) -> String {
        self.0
    }
}

impl Service {
    /// Starts the title request on the first commit after a user message.
    pub(super) fn title_from_first_commit(
        self: &Arc<Self>,
        pending: &mut Option<String>,
        event: &EngineEvent,
        request_id: u64,
        key: &SessionKey,
        tx: Option<&mpsc::Sender<ServerEvent>>,
        cancellation: &CancellationToken,
    ) {
        if !matches!(event, EngineEvent::CommitSucceeded { .. }) {
            return;
        }
        let Some(first_message) = pending.take() else {
            return;
        };
        if self
            .sessions
            .read(key, |record| record.durable.title.is_some())
            .unwrap_or(false)
        {
            return;
        }
        let service = Arc::clone(self);
        let key = key.clone();
        let tx = tx.cloned();
        let cancellation = cancellation.clone();
        tokio::spawn(async move {
            match service
                .generate_title(&key, &first_message, cancellation)
                .await
            {
                Ok(title) => {
                    service
                        .apply_generated_title(&key, title, request_id, tx.as_ref())
                        .await;
                }
                Err(error) => {
                    tracing::warn!(
                        session = %key,
                        %error,
                        "could not generate a session title"
                    );
                }
            }
        });
    }

    async fn generate_title(
        &self,
        key: &SessionKey,
        first_message: &str,
        cancellation: CancellationToken,
    ) -> Result<SessionTitle, TitleError> {
        let (_, spec, _) = self.require_record(key)?;
        let spec = spec
            .filter(|spec| !spec.model.trim().is_empty())
            .ok_or(ServiceError::NoModelConfigured)?;
        let engine =
            self.engine_with_model(&spec, Some(key), None, None, self.title_model.clone())?;
        let scratch = engine.create().await?;
        let message = first_message
            .chars()
            .take(FIRST_MESSAGE_CHARS)
            .collect::<String>();
        engine
            .append_history(
                scratch.id,
                vec![
                    Message::system(TITLE_SYSTEM_PROMPT.to_owned()),
                    Message::user(format!(
                        "<first_user_message>\n{message}\n</first_user_message>"
                    )),
                ],
            )
            .await?;
        let reasoning = resolve_reasoning(
            self.session_reasoning(key).as_ref(),
            &self.config().reasoning.default,
            spec.capabilities.reasoning(),
        )?;
        let outcome = engine
            .turn(scratch.id)
            .reasoning(reasoning)
            .max_output_tokens(TITLE_MAX_OUTPUT_TOKENS)
            .tools(std::iter::empty::<norte::ToolName>())
            .cancellation(cancellation.clone())
            .start()
            .finish()
            .await?;
        let Some(message) = outcome.message else {
            return Err(TitleError::Empty);
        };
        if cancellation.is_cancelled()
            || message
                .origin
                .as_ref()
                .is_some_and(|origin| origin.status == MessageStatus::Interrupted)
        {
            return Err(TitleError::Empty);
        }
        SessionTitle::parse(&message.text())
    }

    async fn apply_generated_title(
        &self,
        key: &SessionKey,
        title: SessionTitle,
        request_id: u64,
        tx: Option<&mpsc::Sender<ServerEvent>>,
    ) {
        {
            if !self
                .sessions
                .edit(key, |record| {
                    if record.durable.title.is_some() {
                        return false;
                    }
                    record.durable.title = Some(title.as_str().to_owned());
                    record.durable.title_source = SessionTitleSource::Derived;
                    true
                })
                .unwrap_or(false)
            {
                return;
            }
        }
        if let Err(error) = self.persist(key).await {
            self.sessions.edit(key, |record| {
                if record.durable.title.as_deref() == Some(title.as_str()) {
                    record.durable.title = None;
                    record.durable.title_source = SessionTitleSource::User;
                }
            });
            tracing::warn!(session = %key, %error, "could not persist the session title");
            return;
        }
        let Some(tx) = tx else {
            return;
        };
        let _ = emit(
            tx,
            ServerEvent::new(
                request_id,
                Some(key.clone()),
                ServerEventKind::SessionRenamed(norte_code_wire::SessionRenamed {
                    title: title.into_string(),
                }),
            ),
        )
        .await;
    }
}

#[cfg(test)]
#[path = "../../tests/unit/service/session_titles.rs"]
mod tests;
