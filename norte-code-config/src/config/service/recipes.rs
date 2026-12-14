//! Operator-owned fixed-text recipe configuration.
use super::{ConfigError, ServiceConfig, invalid};
use norte_code_wire::PluginId;
use serde::{Deserialize, Serialize};

/// Bounded text and route selected by the operator, not by the plugin invocation.
#[derive(Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FixedRecipeConfig {
    /// Only this action owner may reference the definition.
    pub owner: PluginId,
    /// Profile of the parent invoking the action.
    pub parent: String,
    /// Existing authorized child profile.
    pub profile: String,
    /// Operator file-catalog provider identifier.
    pub provider: String,
    /// Operator file-catalog model identifier.
    pub model: String,
    /// Fixed system text. Not accepted in action arguments.
    pub system: String,
    /// Fixed user text. Not accepted in action arguments.
    pub task: String,
}

impl std::fmt::Debug for FixedRecipeConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FixedRecipeConfig").finish_non_exhaustive()
    }
}

impl ServiceConfig {
    pub(super) fn validate_fixed_recipes(&self) -> Result<(), ConfigError> {
        let bounded = |s: &str, n| !s.trim().is_empty() && s.len() <= n;
        if self.fixed_recipes.len() > 32
            || self.fixed_recipes.iter().any(|(key, r)| {
                !bounded(key, 64)
                    || !key
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                    || !bounded(&r.system, 16 * 1024)
                    || !bounded(&r.task, 16 * 1024)
                    || !bounded(&r.provider, 128)
                    || !bounded(&r.model, 256)
                    || r.parent == r.profile
                    || !self
                        .agents
                        .iter()
                        .any(|p| p.id == r.parent && p.delegates.contains(&r.profile))
            })
        {
            return Err(invalid(
                "fixed_recipes",
                "invalid recipe, route, delegation or size bound",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::ServiceConfig;
    use serde_json::json;

    #[test]
    fn catalog_has_no_default_and_even_empty_overlay_cannot_replace_it() {
        assert!(ServiceConfig::default().fixed_recipes.is_empty());
        for proposed in [json!({}), json!(null), json!({"x":{"task":"ignored"}})] {
            assert!(
                ServiceConfig::merge_workspace(json!({}), json!({"fixed_recipes":proposed}))
                    .is_err()
            );
        }
    }
    #[test]
    fn host_recipe_requires_named_delegate_and_identifiers() {
        let mut base = json!({
            "default_agent":"parent",
            "agents":[{"id":"parent","name":"Parent","delegates":["child"]},{"id":"child","name":"Child"}],
            "fixed_recipes":{"ack":{"owner":"operator","parent":"parent","profile":"child","provider":"local","model":"local","system":"fixed","task":"answer"}}
        });
        assert!(ServiceConfig::from_document(base.clone()).is_ok());
        base["agents"][0]["delegates"] = json!([]);
        assert!(ServiceConfig::from_document(base.clone()).is_err());
        base["agents"][0]["delegates"] = json!(["child"]);
        let value = base["fixed_recipes"]["ack"].take();
        base["fixed_recipes"] = json!({"bad/name":value});
        assert!(ServiceConfig::from_document(base).is_err());
    }
}
