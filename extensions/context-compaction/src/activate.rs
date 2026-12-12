//! Explicit activation: the host revalidates all coordinates and compare revisions.
use super::{CannotPrepare, ObservationPolicy, prepare_allowed};
use norte_code_plugin_api::{
    ExtensionError, SessionAction, SessionOperations,
    context_projection::{ContextEdit, ProjectionProposal},
};
use std::num::NonZeroUsize;

pub(super) struct Activate;

#[async_trait::async_trait]
impl SessionAction for Activate {
    async fn run(
        &self,
        args: &[String],
        ops: &dyn SessionOperations,
    ) -> Result<String, ExtensionError> {
        let budget = match args {
            [] => 256,
            [arg] => arg.parse::<usize>().map_err(|_| ExtensionError::Invalid)?,
            _ => return Err(ExtensionError::Invalid),
        };
        let port = ops.context_projection()?;
        let snap = port.snapshot().await?;
        let candidate = prepare_allowed(
            &snap.items,
            ObservationPolicy::Mask,
            budget,
            NonZeroUsize::MIN,
            |id| snap.editable.contains_key(id),
        );
        let candidate = match candidate {
            Ok(value) => value,
            Err(CannotPrepare::ProtectedBytes { minimum }) => {
                return Ok(format!(
                    "No activation: protected visible text requires {minimum} bytes."
                ));
            }
            Err(CannotPrepare::AmbiguousIdentity) => return Err(ExtensionError::Invalid),
            Err(CannotPrepare::SizeOverflow) => return Err(ExtensionError::TooLarge),
        };
        if candidate.edits.is_empty() {
            return Ok("No activation: the context already fits.".into());
        }
        let edits = candidate
            .edits
            .into_iter()
            .map(|e| {
                Ok(ContextEdit {
                    target: *snap.editable.get(e.part).ok_or(ExtensionError::Invalid)?,
                    replacement: e.text,
                })
            })
            .collect::<Result<Vec<_>, ExtensionError>>()?
            .try_into()
            .map_err(|_| ExtensionError::Invalid)?;
        let revision = port
            .activate(ProjectionProposal {
                source: snap.source,
                expected_active: snap.active_revision,
                edits,
            })
            .await?;
        Ok(format!(
            "Activated request-only context revision {revision}."
        ))
    }
}
