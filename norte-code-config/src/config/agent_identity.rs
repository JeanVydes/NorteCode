//! The single-profile legacy identity and canonical profile invariants.
use super::{
    Agent, CONFIG_VERSION, ConfigError,
    loading::{invalid, validate_pair},
};
use serde_json::Value;

impl Agent {
    // Only the historical flat, single-profile format has an implicit identity.
    pub(super) fn default_flat_identity(value: &mut Value) {
        if let Some(object) = value.as_object_mut() {
            object
                .entry("id")
                .or_insert_with(|| Value::String(Self::default().id));
        }
    }

    /// Checks every provider and model that are written together.
    ///
    /// Both or neither: a model with no provider cannot be resolved, and a
    /// provider with no model names half a session. Neither is checked for a
    /// slash — a model name is a string that may carry one, and the provider is
    /// its own key.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Invalid`] when exactly one of a pair is set, or
    /// when a provider is blank.
    fn validate_model_pairs(&self) -> Result<(), ConfigError> {
        validate_pair(
            "default_provider",
            "default_model",
            self.default_provider.as_deref(),
            self.default_model.as_deref(),
        )?;
        Ok(())
    }

    pub(super) fn validate_identity(&self) -> Result<(), ConfigError> {
        if self.id.trim().is_empty() {
            return Err(invalid(
                "id",
                "set an explicit nonempty id; name is only a display label",
            ));
        }
        if self.id.trim() != self.id {
            return Err(invalid("id", "remove leading or trailing whitespace"));
        }
        if self.version != CONFIG_VERSION {
            return Err(invalid(
                "version",
                format!(
                    "expected {CONFIG_VERSION}, found {}; migrate the file",
                    self.version
                ),
            ));
        }
        if self.max_iterations == Some(0) {
            return Err(invalid("max_iterations", "must be at least 1"));
        }
        self.validate_model_pairs()?;
        if self.skills.max_skills == 0 {
            return Err(invalid("skills.max_skills", "must be at least 1"));
        }
        Ok(())
    }
}
