//! Hold the same authorized policy across preparation, inference and graph publication.
use crate::{Service, ServiceError};
use norte_code_config::Config;
use norte_code_plugin_api::PromptFragment;
use norte_code_wire::SessionKey;
use std::sync::Arc;

/// Admitted literal instruction with an opaque generation permit. Not exposed to plugins.
pub struct SummaryRecipe {
    content: PromptFragment,
    _permit: Box<dyn Send + Sync>,
}
impl SummaryRecipe {
    /// Only constructed by the executable's trusted registry binding.
    pub fn new(content: PromptFragment, permit: impl Send + Sync + 'static) -> Self {
        Self {
            content,
            _permit: Box::new(permit),
        }
    }
    pub(in crate::service) fn request(selected: Option<&Self>) -> norte::Message {
        norte::Message::user(
            selected.map_or(super::super::compaction::SUMMARY_PROMPT, |r| {
                r.content.text.as_str()
            }),
        )
    }
}
impl Service {
    pub(in crate::service) fn compaction_inputs(
        &self,
        key: &SessionKey,
    ) -> Result<(Config, Option<SummaryRecipe>), ServiceError> {
        let state = self.configuration.active();
        let profile = self.profile_for_session_in(key, &state)?;
        let recipe = self
            .plugin_configuration
            .get()
            .map(|host| host.admit_summary_recipe(&profile.plugins))
            .transpose()
            .map_err(|e| ServiceError::Compaction(format!("summary strategy unavailable: {e}")))?
            .flatten();
        if !Arc::ptr_eq(&state, &self.configuration.active()) {
            return Err(ServiceError::Compaction(
                "profile changed during summary admission".into(),
            ));
        }
        Ok((profile, recipe))
    }
}
