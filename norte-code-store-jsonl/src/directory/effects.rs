//! JSON Lines tool effect journal.
use super::{EFFECTS, JsonlDirectory};
use async_trait::async_trait;
use norte::{CallId, Result, SessionId};
use norte_code_core::directory::{EffectLog, PendingEffect};

#[async_trait]
impl EffectLog for JsonlDirectory {
    async fn effect_started(
        &self,
        session: SessionId,
        call_id: CallId,
        tool: &str,
        epoch: &str,
    ) -> Result<()> {
        let row = EffectRow {
            session,
            call_id,
            tool: tool.to_owned(),
            epoch: epoch.to_owned(),
            done: false,
            is_error: None,
        };
        self.blocking(move |files| files.append_ledger(EFFECTS, std::slice::from_ref(&row)))
            .await
    }

    async fn effect_finished(
        &self,
        session: SessionId,
        call_id: CallId,
        is_error: bool,
    ) -> Result<()> {
        self.blocking(move |files| {
            let mut rows: Vec<EffectRow> =
                files.read_ledger::<EffectRow>(EFFECTS, EffectRow::key)?;
            for row in rows
                .iter_mut()
                .filter(|row| row.session == session && row.call_id == call_id)
            {
                row.done = true;
                row.is_error = Some(is_error);
            }
            files.write_ledger(EFFECTS, &rows)
        })
        .await
    }

    async fn unfinished_effects(&self) -> Result<Vec<PendingEffect>> {
        let rows: Vec<EffectRow> = self
            .blocking(|files| files.read_ledger::<EffectRow>(EFFECTS, EffectRow::key))
            .await?;
        Ok(rows
            .into_iter()
            .filter(|row| !row.done)
            .map(|row| PendingEffect {
                session: row.session,
                call_id: row.call_id,
                tool: row.tool,
            })
            .collect())
    }
}

/// One journaled effect, as the file holds it.
#[derive(serde::Deserialize, serde::Serialize)]
pub(super) struct EffectRow {
    pub(super) session: SessionId,
    call_id: CallId,
    tool: String,
    epoch: String,
    done: bool,
    is_error: Option<bool>,
}

impl EffectRow {
    pub(super) fn key(&self) -> String {
        format!("{}#{}", self.session, self.call_id)
    }
}
