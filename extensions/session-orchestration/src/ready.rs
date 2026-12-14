//! Select one eligible proposal per call; no queue, retry or dormant work is registered.
use super::{group, model::Specification, order};
use norte_code_plugin_api::{
    ExtensionError,
    supervision::{ChildWork, SupervisedJobs, WorkKey},
};
use norte_code_wire::JobState;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Candidate {
    priority: u8,
    work: Specification,
    #[serde(default)]
    prerequisites: Vec<String>,
}

pub(super) async fn select(
    jobs: &dyn SupervisedJobs,
    candidates: Vec<Candidate>,
) -> Result<Option<ChildWork>, ExtensionError> {
    if candidates.len() > 32 {
        return Err(ExtensionError::TooLarge);
    }
    if candidates.is_empty() {
        return Err(ExtensionError::Invalid);
    }
    let mut proposals = Vec::with_capacity(candidates.len());
    let mut targets = BTreeSet::new();
    let mut observations = BTreeMap::new();
    for candidate in candidates {
        let work = candidate.work.into_work()?;
        if !targets.insert(work.key().as_str().to_owned()) {
            return Err(ExtensionError::Invalid);
        }
        let keys = if candidate.prerequisites.is_empty() {
            Vec::new()
        } else {
            group::validate(candidate.prerequisites)?
        };
        if keys.contains(work.key()) {
            return Err(ExtensionError::Invalid);
        }
        for key in &keys {
            observations.insert(key.as_str().to_owned(), false);
        }
        if observations.len() > group::MAX_MEMBERS {
            return Err(ExtensionError::TooLarge);
        }
        proposals.push((work, candidate.priority, keys));
    }
    for (id, succeeded) in &mut observations {
        let key = WorkKey::new(id.as_str())?;
        *succeeded = jobs
            .status(&key)
            .await?
            .is_some_and(|r| r.state == JobState::Completed);
    }
    let mut ready = proposals
        .into_iter()
        .filter(|(_, _, keys)| {
            keys.iter()
                .all(|key| observations.get(key.as_str()) == Some(&true))
        })
        .collect::<Vec<_>>();
    Ok(
        order::choose(ready.iter().map(|(_, priority, _)| (*priority, 0, 0)))
            .map(|i| ready.swap_remove(i).0),
    )
}
