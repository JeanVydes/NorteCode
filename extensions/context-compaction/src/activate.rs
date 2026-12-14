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
        let proposal = match proposal(args, ops).await? {
            Ok(proposal) => proposal,
            Err(message) => return Ok(message),
        };
        let port = ops.context_projection()?;
        let revision = port.activate(proposal).await?;
        Ok(format!(
            "Activated request-only context revision {revision}."
        ))
    }
}

pub(super) async fn proposal(
    args: &[String],
    ops: &dyn SessionOperations,
) -> Result<Result<ProjectionProposal, String>, ExtensionError> {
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
            return Ok(Err(format!(
                "No activation: protected visible text requires {minimum} bytes."
            )));
        }
        Err(CannotPrepare::AmbiguousIdentity) => return Err(ExtensionError::Invalid),
        Err(CannotPrepare::SizeOverflow) => return Err(ExtensionError::TooLarge),
    };
    if candidate.edits.is_empty() {
        return Ok(Err("No activation: the context already fits.".into()));
    }
    let edits = bound_edits(candidate, &snap)?;
    Ok(Ok(ProjectionProposal {
        source: snap.source,
        expected_active: snap.active_revision,
        edits,
    }))
}

fn bound_edits(
    candidate: super::Candidate<'_>,
    snap: &norte_code_plugin_api::context_projection::ScopedContextSnapshot,
) -> Result<norte_code_plugin_api::context_projection::ProjectionEdits, ExtensionError> {
    candidate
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
        .map_err(|_| ExtensionError::Invalid)
}

impl norte_code_plugin_api::context_projection::ContextStrategy for Activate {
    // Configuration supplies a fractional advisory trigger; measured usage is never fabricated.
    #[allow(clippy::cast_precision_loss)]
    fn needed(&self, p: norte_code_plugin_api::context_projection::ContextPressure) -> bool {
        match (p.reported_tokens, p.max_context) {
            (Some(used), Some(maximum))
                if maximum > 0 && p.threshold > 0.0 && p.threshold <= 1.0 =>
            {
                used as f64 >= maximum as f64 * p.threshold
            }
            _ => false,
        }
    }
    fn project(
        &self,
        pressure: norte_code_plugin_api::context_projection::ContextPressure,
        snap: &norte_code_plugin_api::context_projection::ScopedContextSnapshot,
    ) -> Option<norte_code_plugin_api::context_projection::ProjectionEdits> {
        let keep = NonZeroUsize::new(pressure.keep_recent)?;
        let candidate = super::plan(&snap.items, ObservationPolicy::Mask, None, keep, |id| {
            snap.editable.contains_key(id)
        })
        .ok()?;
        if candidate.edits.is_empty() {
            return None;
        }
        bound_edits(candidate, snap).ok()
    }
}
