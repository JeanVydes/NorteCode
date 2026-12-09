//! Declare the canonical agent and its typed, presence-preserving session patch from the same fields.
macro_rules! agent_fields {
    ({ $( $(#[$meta:meta])* $field:ident : $ty:ty $(=> $name:literal)?, )* } { $($runtime:tt)* }) => {
        /// One server-owned or session-bound agent definition.
        #[derive(Clone, Debug, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
        #[serde(default)]
        #[schemars(rename = "Agent")]
        pub struct Agent {
            $( $(#[$meta])* $(#[serde(rename = $name)])? pub $field: $ty, )*
            $($runtime)*
        }

        /// An explicitly supplied top-level setting replaces the corresponding setting as a unit.
        /// Absence inherits; a nullable setting can be cleared with JSON null. Empty lists or maps
        /// explicitly remove every entry. Nested objects use their own canonical schema and defaults.
        #[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
        #[serde(default, deny_unknown_fields)]
        pub struct AgentPatch {
            $( #[doc = concat!("A replacement for the `", stringify!($field), "` setting, if supplied.")]
            $(#[serde(rename = $name)])?
            #[serde(deserialize_with = "super::agent_fields::present", skip_serializing_if = "Option::is_none")]
            pub $field: Option<$ty>, )*
        }

        impl AgentPatch {
            /// Apply typed replacements without changing the source definition or splicing JSON objects.
            #[must_use]
            pub fn applied(&self, base: &Agent) -> Agent {
                let mut resolved = base.clone();
                $( if let Some(value) = &self.$field { resolved.$field = value.clone(); } )*
                resolved
            }

            /// Pin the complete serializable definition. The host's key source and UI settings
            /// are never included and come only from the host at resolution.
            #[must_use]
            pub fn complete(agent: Agent) -> Self {
                Self { $( $field: Some(agent.$field), )* }
            }
        }
    };
}
pub(super) use agent_fields;

pub(super) fn present<'de, D: serde::Deserializer<'de>, T: serde::Deserialize<'de>>(
    decoder: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(decoder).map(Some)
}
