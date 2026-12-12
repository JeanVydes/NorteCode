//! Model-facing functions: the host supplies a turn-bound capability port, never a session selector.
//! Only the SDK deserialization boundary is dynamic; authors implement a typed argument contract.
use crate::{ExtensionError, SessionOperations};
use norte::{ToolArgs, ToolName};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::{fmt, io, marker::PhantomData, sync::Arc};

/// A model invocation cannot feed an unbounded document to an extension.
pub const MAX_SESSION_TOOL_BYTES: usize = 32 * 1024;

/// An effect-free result. Raw host effects, media, terminal escape protocols and
/// credentials are not capabilities granted by returning normal model-facing text.
#[derive(Clone, Debug)]
pub struct SessionToolText(String);
impl SessionToolText {
    /// Construct a tool result subject to the extension boundary's byte cap.
    ///
    /// # Errors
    /// Returns `TooLarge` rather than truncating meaningful content.
    pub fn new(text: String) -> Result<Self, ExtensionError> {
        if text.len() > MAX_SESSION_TOOL_BYTES {
            Err(ExtensionError::TooLarge)
        } else {
            Ok(Self(text))
        }
    }
    /// Consume the result for the SDK's ordinary plain-text output.
    #[must_use]
    pub fn into_text(self) -> String {
        self.0
    }
}

/// Model tool that only sees its own arguments and the operations of the admitted turn.
#[async_trait::async_trait]
pub trait TypedSessionTool<A>: Send + Sync {
    /// Run within the invoking turn; there is no human controller argument.
    async fn run(
        &self,
        args: A,
        session: &dyn SessionOperations,
    ) -> Result<SessionToolText, ExtensionError>;
}
#[async_trait::async_trait]
trait Erased: Send + Sync {
    async fn execute(
        &self,
        args: &Value,
        ops: &dyn SessionOperations,
    ) -> Result<SessionToolText, ExtensionError>;
}
struct Typed<A, T>(T, PhantomData<fn() -> A>);
#[async_trait::async_trait]
impl<A: ToolArgs + DeserializeOwned, T: TypedSessionTool<A>> Erased for Typed<A, T> {
    async fn execute(
        &self,
        args: &Value,
        ops: &dyn SessionOperations,
    ) -> Result<SessionToolText, ExtensionError> {
        let input = A::deserialize(args).map_err(|_| ExtensionError::Invalid)?;
        self.0.run(input, ops).await
    }
}

/// Immutable declaration and code. The SDK's tool name and schemars schema are reused directly.
#[derive(Clone)]
pub struct SessionToolContribution {
    /// Validated SDK tool name.
    pub name: ToolName,
    /// Public text sent alongside the argument schema to the model.
    pub description: String,
    /// Actual schema derived from the type that the executor will deserialize.
    pub parameters: schemars::Schema,
    implementation: Arc<dyn Erased>,
}
impl fmt::Debug for SessionToolContribution {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionToolContribution")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}
impl SessionToolContribution {
    /// Build a function declaration; no provider, tool selector, or host handle is accepted.
    ///
    /// # Errors
    /// Rejects an invalid SDK tool name or an empty or oversized description.
    pub fn typed<A, T>(name: &str, description: &str, tool: T) -> Result<Self, ExtensionError>
    where
        A: ToolArgs + DeserializeOwned,
        T: TypedSessionTool<A> + 'static,
    {
        if description.trim().is_empty() || description.len() > 4096 {
            return Err(ExtensionError::Invalid);
        }
        Ok(Self {
            name: ToolName::new(name).map_err(|_| ExtensionError::Invalid)?,
            description: description.to_owned(),
            parameters: schemars::schema_for!(A),
            implementation: Arc::new(Typed(tool, PhantomData)),
        })
    }
    /// Invoke after registration, host policy admission, and binding to a real turn.
    ///
    /// # Errors
    /// Reports over-budget or malformed arguments without echoing user input or invoking the tool.
    pub async fn execute(
        &self,
        arguments: &Value,
        ops: &dyn SessionOperations,
    ) -> Result<SessionToolText, ExtensionError> {
        // Count encoded bytes without allocating a second potentially large payload.
        struct Budget(usize);
        impl io::Write for Budget {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0 = self
                    .0
                    .checked_sub(bytes.len())
                    .ok_or_else(|| io::Error::other("argument limit"))?;
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        serde_json::to_writer(Budget(MAX_SESSION_TOOL_BYTES), arguments)
            .map_err(|_| ExtensionError::TooLarge)?;
        self.implementation.execute(arguments, ops).await
    }
}
