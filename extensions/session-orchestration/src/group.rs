//! A bounded, read-only observation. Status reads are sequential, not an atomic snapshot.
use norte_code_plugin_api::{
    ExtensionError,
    supervision::{SupervisedJobs, WorkKey},
};
use norte_code_wire::{JobState, JobStateExt};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum Condition {
    Any,
    All,
}

impl Condition {
    fn met(&self, members: &[(WorkKey, Option<JobState>)]) -> bool {
        let mut terminal = members
            .iter()
            .map(|(_, state)| state.as_ref().is_some_and(JobStateExt::is_done));
        match self {
            Self::Any => terminal.any(std::convert::identity),
            Self::All => terminal.all(std::convert::identity),
        }
    }
}

pub(super) const MAX_MEMBERS: usize = 16;

pub(super) fn validate(keys: Vec<String>) -> Result<Vec<WorkKey>, ExtensionError> {
    if keys.len() > MAX_MEMBERS {
        return Err(ExtensionError::TooLarge);
    }
    if keys.is_empty() || keys.iter().collect::<BTreeSet<_>>().len() != keys.len() {
        return Err(ExtensionError::Invalid);
    }
    keys.into_iter().map(WorkKey::new).collect()
}

/// A one-shot gate. Only a settled success is monotonic; absence or other outcomes cannot authorize work.
pub(super) async fn first_blocker(
    jobs: &dyn SupervisedJobs,
    prerequisites: Vec<String>,
    target: &WorkKey,
) -> Result<Option<String>, ExtensionError> {
    let keys = validate(prerequisites)?;
    if keys.contains(target) {
        return Err(ExtensionError::Invalid);
    }
    for key in keys {
        let state = jobs.status(&key).await?.map(|receipt| receipt.state);
        if state != Some(JobState::Completed) {
            return Ok(Some(format!(
                "Prerequisite {}: {}. No work submitted.",
                key.as_str(),
                state.as_ref().map_or("unknown", JobStateExt::label)
            )));
        }
    }
    Ok(None)
}

pub(super) async fn inspect(
    jobs: &dyn SupervisedJobs,
    keys: Vec<String>,
    condition: Condition,
) -> Result<String, ExtensionError> {
    let keys = validate(keys)?;
    let mut members = Vec::with_capacity(keys.len());
    for key in keys {
        let state = jobs.status(&key).await?.map(|receipt| receipt.state);
        members.push((key, state));
    }
    let mut lines = vec![format!(
        "terminal condition met: {}",
        condition.met(&members)
    )];
    lines.extend(members.into_iter().map(|(key, state)| {
        format!(
            "{}: {}",
            key.as_str(),
            state.as_ref().map_or("unknown", JobStateExt::label)
        )
    }));
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_group_distinguishes_any_all_and_unknown() {
        use JobState::{Completed, Killed, Running};
        let members = [Some(Running), Some(Completed), Some(Killed), None]
            .into_iter()
            .enumerate()
            .map(|(i, state)| (WorkKey::new(i.to_string()).unwrap(), state))
            .collect::<Vec<_>>();
        assert!(Condition::Any.met(&members));
        assert!(!Condition::All.met(&members));
        assert!(Condition::All.met(&members[1..3]));
        assert!(!Condition::Any.met(&members[3..]));
        assert!(!Condition::All.met(&members[3..]));
    }

    #[test]
    fn invalid_groups_are_rejected_before_reading() {
        for keys in [vec![], vec!["a", "a"], vec!["../key"], vec!["a"; 17]] {
            assert!(validate(keys.into_iter().map(str::to_owned).collect()).is_err());
        }
    }
}
