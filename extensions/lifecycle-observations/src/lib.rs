//! Counts only lifecycle transitions the public feed actually exposed.
//! One collection is bounded; gaps are reported separately, never imputed as successes.
#![forbid(unsafe_code)]
use norte_code_plugin_api::{
    ActionContribution, CommandName, CommandSpec, ExtensionError, ObservationKind,
    PluginCapability, PluginId, PluginManifest, SessionAction, SessionExtension,
    SessionObservation, SessionOperations, StateSnapshot, StateValue,
};
use std::{ops::ControlFlow, sync::Arc};

const SCHEMA: u32 = 1;
const BATCH: usize = 6;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Counts {
    cursor: u64,
    completed: u64,
    stopped: u64,
    gaps: u64,
}

impl Counts {
    fn decode(s: &StateSnapshot) -> Result<Self, ExtensionError> {
        let Some(value) = &s.value else {
            return Ok(Self::default());
        };
        if value.schema() != SCHEMA {
            return Err(ExtensionError::Invalid);
        }
        let (words, extra) = value.bytes().as_chunks::<8>();
        match (words, extra) {
            ([cursor, completed, stopped, gaps], []) => Ok(Self {
                cursor: u64::from_be_bytes(*cursor),
                completed: u64::from_be_bytes(*completed),
                stopped: u64::from_be_bytes(*stopped),
                gaps: u64::from_be_bytes(*gaps),
            }),
            _ => Err(ExtensionError::Invalid),
        }
    }

    fn value(self) -> Result<StateValue, ExtensionError> {
        Ok(StateValue::new(
            SCHEMA,
            [self.cursor, self.completed, self.stopped, self.gaps]
                .into_iter()
                .flat_map(u64::to_be_bytes)
                .collect(),
        )?)
    }

    fn accept(
        &mut self,
        observed: &SessionObservation,
    ) -> Result<ControlFlow<ObservationKind>, ExtensionError> {
        if observed.sequence == self.cursor {
            // Even a stationary cursor (including zero) can signal a publication gap.
            // Surface it without counting the same position or rewriting state.
            return Ok(ControlFlow::Break(observed.kind));
        }
        if observed.sequence < self.cursor && observed.kind != ObservationKind::Gap {
            return Err(ExtensionError::Unavailable);
        }
        let counter = match observed.kind {
            ObservationKind::Completed => Some(&mut self.completed),
            ObservationKind::Stopped => Some(&mut self.stopped),
            ObservationKind::Gap => Some(&mut self.gaps),
            // Snapshots are not a count of transitions. Unchanged can advance past unrelated frames.
            ObservationKind::Active
            | ObservationKind::Idle
            | ObservationKind::Settled
            | ObservationKind::Unchanged => None,
        };
        if let Some(n) = counter {
            *n = n.checked_add(1).ok_or(ExtensionError::TooLarge)?;
        }
        self.cursor = observed.sequence;
        Ok(if observed.kind == ObservationKind::Gap {
            ControlFlow::Break(observed.kind)
        } else {
            ControlFlow::Continue(())
        })
    }
}

struct Sample;
#[async_trait::async_trait]
impl SessionAction for Sample {
    async fn run(
        &self,
        args: &[String],
        ops: &dyn SessionOperations,
    ) -> Result<String, ExtensionError> {
        if !args.is_empty() {
            return Err(ExtensionError::Invalid);
        }
        let initial = ops.state().await?;
        let before = Counts::decode(&initial)?;
        let mut counts = before;
        let mut gap = false;
        for _ in 0..BATCH {
            let sample = ops.observe(Some(counts.cursor)).await?;
            if let ControlFlow::Break(kind) = counts.accept(&sample)? {
                gap = kind == ObservationKind::Gap;
                break;
            }
        }
        let revision = if counts == before {
            initial.revision
        } else {
            ops.compare_exchange(initial.revision, counts.value()?)
                .await?
                .revision
        };
        Ok(format!(
            "Observed completions: {}; stopped: {}; gaps: {}; cursor: {}; revision: {}. Gap reported this sample: {gap}. Feed only, not provider usage.",
            counts.completed, counts.stopped, counts.gaps, counts.cursor, revision
        ))
    }
}

/// Registers the pull-based, content-free counter.
pub struct LifecycleObservations;
impl SessionExtension for LifecycleObservations {
    fn manifest(&self) -> PluginManifest {
        let mut m = PluginManifest::new(PluginId::new("lifecycle-observations"));
        m.capabilities.extend([
            PluginCapability::ObserveSession,
            PluginCapability::ReadState,
            PluginCapability::WriteState,
        ]);
        m
    }
    fn actions(&self) -> Vec<ActionContribution> {
        let Ok(name) = CommandName::new("lifecycle-sample") else {
            return Vec::new();
        };
        vec![ActionContribution {
            command: CommandSpec {
                name,
                description: "Count retained lifecycle events without reading content.".into(),
                arguments: vec![],
            },
            action: Arc::new(Sample),
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_stationary_gap_never_rewrites_the_checkpoint() -> Result<(), ExtensionError> {
        let mut c = Counts::default();
        for sequence in [0, 4, 4, 0, 0] {
            let before = c;
            let stop = c.accept(&SessionObservation {
                sequence,
                kind: ObservationKind::Gap,
                turn_id: None,
            })?;
            assert_eq!(stop, ControlFlow::Break(ObservationKind::Gap));
            assert_eq!(before.cursor != sequence, c != before);
        }
        assert_eq!((c.completed, c.stopped, c.gaps), (0, 0, 2));
        Ok(())
    }
    #[test]
    fn stale_duplicate_and_gaps_are_not_successes() -> Result<(), ExtensionError> {
        let mut c = Counts::default();
        let sample = |sequence, kind| SessionObservation {
            sequence,
            kind,
            turn_id: None,
        };
        assert!(
            c.accept(&sample(5, ObservationKind::Completed))?
                .is_continue()
        );
        assert!(c.accept(&sample(5, ObservationKind::Completed))?.is_break());
        assert!(c.accept(&sample(2, ObservationKind::Stopped)).is_err());
        assert!(c.accept(&sample(2, ObservationKind::Gap))?.is_break());
        assert_eq!((c.completed, c.stopped, c.gaps), (1, 0, 1));
        let s = StateSnapshot {
            revision: 3,
            value: Some(c.value()?),
        };
        assert_eq!(Counts::decode(&s)?, c);
        Ok(())
    }
}
