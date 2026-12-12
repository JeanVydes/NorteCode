//! Authorization identity comes from registration, not parsing a display name.
use std::collections::BTreeMap;

use norte::id::Digest;
use norte::{AnyFunction, ToolName};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::service) struct ToolIdentity {
    pub(super) key: String,
    pub(super) builtin: bool,
    /// Per-connection identity for a pending call, not a persistent rule key.
    pub(super) generation: Option<uuid::Uuid>,
}

impl ToolIdentity {
    pub(in crate::service) fn builtin(name: &str) -> Self {
        Self {
            key: format!("builtin:{name}"),
            builtin: true,
            generation: None,
        }
    }

    pub(in crate::service) fn external_key(&self) -> Option<&str> {
        (!self.builtin).then_some(&self.key)
    }

    fn external(kind: &str, owner: &str, tool: &dyn AnyFunction) -> norte::Result<Self> {
        let spec = tool.spec()?;
        // Include the producer, public declaration and schema. A producer with
        // no deployment-version attestation must not inherit a durable grant
        // across changes to the advertised contract.
        let bytes = serde_json::to_vec(&(owner, spec))
            .map_err(|error| norte::Error::InvalidInput(error.to_string()))?;
        Ok(Self {
            key: format!("{kind}:{}:{}", tool.name(), Digest::of(&bytes)),
            builtin: false,
            generation: None,
        })
    }

    pub(in crate::service) fn plugin(owner: &str, tool: &dyn AnyFunction) -> norte::Result<Self> {
        Self::external("plugin", owner, tool)
    }

    pub(in crate::service) fn mcp(
        owner: &str,
        generation: uuid::Uuid,
        tool: &dyn AnyFunction,
    ) -> norte::Result<Self> {
        let mut identity = Self::external("mcp", owner, tool)?;
        identity.generation = Some(generation);
        Ok(identity)
    }
}

pub(in crate::service) type ToolIdentities = BTreeMap<ToolName, ToolIdentity>;
