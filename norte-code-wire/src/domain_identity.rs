//! Identities and authorization state owned by the product, not the carrier.
use serde::{Deserialize, Serialize};
use std::fmt;

/// A supplied domain identifier was empty or exceeded the historical limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DomainIdentifierError;

impl fmt::Display for DomainIdentifierError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("identifier must contain between 1 and 128 characters")
    }
}

impl std::error::Error for DomainIdentifierError {}

macro_rules! identifier {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            /// Validate a supplied identifier before accepting it into the domain.
            ///
            /// # Errors
            /// Rejects an empty value or one longer than 128 Unicode scalars.
            pub fn new(value: impl Into<String>) -> Result<Self, DomainIdentifierError> {
                let value = value.into();
                if value.is_empty() || value.chars().count() > 128 {
                    return Err(DomainIdentifierError);
                }
                Ok(Self(value))
            }

            /// The original persisted or supplied text.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

identifier!(
    /// A stable Norte Code turn label used by history and lifecycle observers.
    /// It is not a RAEP execution, request or frame identifier.
    PublicTurnId
);

identifier!(
    /// An expiring, controller-bound lookup for a private presentation action.
    /// Possessing the ticket is not authority to execute the action.
    PresentationTicket
);

/// How a verified attachment may act on a Norte Code session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ControlRole {
    /// May request a control operation, subject to host authorization.
    Controller,
    /// May observe, but may not control the session.
    Observer,
}

/// Declared effect class of an operation offered to a tool consumer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolSideEffects {
    /// Does not change state beyond the call.
    None,
    /// Can change local workspace or process state.
    Local,
    /// Can change an external system.
    External,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::JobState;

    #[test]
    fn historical_domain_values_use_the_same_shapes() {
        let data = r#""turn_27""#;
        let id: PublicTurnId = serde_json::from_str(data).expect("stored turn identity");
        assert_eq!(id.as_str(), "turn_27");
        assert_eq!(serde_json::to_string(&id).expect("turn encoding"), data);
        assert_eq!(
            serde_json::from_str::<JobState>(r#""TIMED_OUT""#).expect("stored job status"),
            JobState::TimedOut
        );
        assert_eq!(
            serde_json::to_string(&ControlRole::Observer).expect("role encoding"),
            r#""observer""#
        );
        assert_eq!(
            serde_json::to_string(&ToolSideEffects::External).expect("effect encoding"),
            r#""external""#
        );
    }

    #[test]
    fn supplied_ids_retain_scalar_bounds() {
        assert_eq!(PublicTurnId::new(""), Err(DomainIdentifierError));
        assert!(PublicTurnId::new("é".repeat(128)).is_ok());
        assert_eq!(
            PresentationTicket::new("é".repeat(129)),
            Err(DomainIdentifierError)
        );
    }
}
