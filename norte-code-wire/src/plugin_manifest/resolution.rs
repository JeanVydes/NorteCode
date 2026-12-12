//! Pure validation of a whole candidate before replacing the currently active view.
use super::{
    CompositionPolicy, ContributionKind, MAX_PLUGIN_MANIFESTS, PLUGIN_MANIFEST_VERSION,
    PluginManifest,
};
use crate::PluginId;
use std::collections::{BTreeMap, BTreeSet};

/// The active order and the sole selected implementation per strategy point.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ResolvedPlugins {
    /// Dependency-first order, then operator priority and stable identity.
    pub order: Vec<PluginId>,
    /// Exactly one owner selected for each declared strategy.
    pub strategies: BTreeMap<String, PluginId>,
}

/// A candidate was rejected. Nothing was published by the resolver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompositionError(String);
impl std::fmt::Display for CompositionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for CompositionError {}

const MAX_KEYS: usize = 256;
fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 128
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/'))
}

fn valid_id(id: &PluginId) -> bool {
    valid_key(id.as_str()) && !id.as_str().contains('/')
}

fn validate_prompt(m: &PluginManifest, prompt_bytes: &mut usize) -> Result<(), CompositionError> {
    use super::PluginCapability::{ComposeTurnPrompt, ContributePrompt};
    let entries = m
        .prompt
        .iter()
        .map(|f| (ContributePrompt, f))
        .chain(m.turn_prompts.values().map(|f| (ComposeTurnPrompt, f)));
    for (cap, fragment) in entries {
        let text = &fragment.text;
        if !m.capabilities.contains(&cap)
            || text.trim().is_empty()
            || text.len() > 2048
            || text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
        {
            return Err(CompositionError(format!(
                "{}: invalid prompt contribution",
                m.plugin
            )));
        }
        *prompt_bytes = prompt_bytes.saturating_add(text.len());
        if *prompt_bytes > 8192 {
            return Err(CompositionError(
                "aggregate prompt guidance exceeds 8192 bytes".into(),
            ));
        }
    }
    Ok(())
}

type Points<'a> = BTreeMap<&'a str, (ContributionKind, BTreeSet<&'a PluginId>)>;

/// Validates the whole candidate and selects a deterministic order without callbacks or I/O.
///
/// # Errors
/// Rejects invalid identities, mismatched API/dependency revisions, missing required dependencies,
/// cycles, declared conflicts, ambiguous strategies and unknown operator selections.
pub fn resolve<'a>(
    manifests: impl IntoIterator<Item = &'a PluginManifest>,
    policy: &CompositionPolicy,
) -> Result<ResolvedPlugins, CompositionError> {
    validate_fallback_models(policy)?;
    if policy.priorities.len() > MAX_PLUGIN_MANIFESTS
        || policy.strategies.len() > MAX_KEYS
        || !policy.priorities.keys().all(valid_id)
        || policy
            .strategies
            .iter()
            .any(|(point, id)| !valid_key(point) || !valid_id(id))
    {
        return Err(CompositionError(
            "invalid operator composition selectors".into(),
        ));
    }
    let mut candidates = BTreeMap::new();
    let mut prompt_bytes = 0usize;
    for m in manifests {
        validate_prompt(m, &mut prompt_bytes)?;
        if candidates.len() >= MAX_PLUGIN_MANIFESTS {
            return Err(CompositionError("too many plugin declarations".into()));
        }
        if !valid_id(&m.plugin) {
            return Err(CompositionError("invalid plugin identifier".into()));
        }
        if m.api_version != PLUGIN_MANIFEST_VERSION || m.revision == 0 {
            return Err(CompositionError(format!(
                "{}: unsupported manifest API or zero revision",
                m.plugin
            )));
        }
        if candidates.insert(&m.plugin, m).is_some() {
            return Err(CompositionError(format!(
                "duplicate plugin identity: {}",
                m.plugin
            )));
        }
    }
    if let Some(id) = policy
        .priorities
        .keys()
        .find(|id| !candidates.contains_key(id))
    {
        return Err(CompositionError(format!(
            "priority selects inactive plugin: {id}"
        )));
    }
    let mut points = Points::new();
    let mut incoming = BTreeMap::new();
    for m in candidates.values() {
        let deps = dependencies(m, &candidates)?;
        incoming.insert(&m.plugin, deps);
        if m.contributions.len() > MAX_KEYS {
            return Err(CompositionError(format!(
                "{}: too many contribution keys",
                m.plugin
            )));
        }
        for (key, &kind) in &m.contributions {
            if !valid_key(key) {
                return Err(CompositionError(format!(
                    "{}: invalid contribution key",
                    m.plugin
                )));
            }
            let (previous, owners) = points
                .entry(key.as_str())
                .or_insert((kind, BTreeSet::new()));
            if *previous != kind {
                return Err(CompositionError(format!(
                    "incompatible contribution classes for {key}"
                )));
            }
            owners.insert(&m.plugin);
        }
    }
    let strategies = select_strategies(&points, policy)?;
    let mut order = Vec::with_capacity(candidates.len());
    while !incoming.is_empty() {
        let next = incoming
            .iter()
            .filter(|(_, deps)| deps.is_empty())
            .map(|(&id, _)| id)
            .min_by_key(|&id| (policy.priorities.get(id).copied().unwrap_or_default(), id));
        let Some(next) = next else {
            return Err(CompositionError("cycle in plugin dependencies".into()));
        };
        incoming.remove(next);
        for deps in incoming.values_mut() {
            deps.remove(next);
        }
        order.push(next.clone());
    }
    Ok(ResolvedPlugins { order, strategies })
}

fn validate_fallback_models(policy: &CompositionPolicy) -> Result<(), CompositionError> {
    if policy.fallback_models.len() > MAX_KEYS
        || policy.fallback_models.iter().any(|(profile, providers)| {
            !valid_key(profile)
                || providers.len() > MAX_KEYS
                || providers.iter().any(|(provider, models)| {
                    !valid_key(provider)
                        || models.len() > 16
                        || models.iter().any(|model| {
                            model.is_empty()
                                || model.len() > 512
                                || model.chars().any(char::is_control)
                        })
                        || models.iter().collect::<BTreeSet<_>>().len() != models.len()
                })
        })
    {
        return Err(CompositionError("invalid host fallback model set".into()));
    }
    Ok(())
}

fn dependencies<'a>(
    m: &'a PluginManifest,
    all: &BTreeMap<&'a PluginId, &'a PluginManifest>,
) -> Result<BTreeSet<&'a PluginId>, CompositionError> {
    if m.requires
        .len()
        .saturating_add(m.optional.len())
        .saturating_add(m.conflicts.len())
        > MAX_KEYS
    {
        return Err(CompositionError(format!(
            "{}: too many dependency declarations",
            m.plugin
        )));
    }
    for id in &m.conflicts {
        if !valid_id(id) || id == &m.plugin {
            return Err(CompositionError(format!(
                "{}: invalid conflict declaration",
                m.plugin
            )));
        }
        if all.contains_key(id) {
            return Err(CompositionError(format!(
                "{} conflicts with {id}",
                m.plugin
            )));
        }
    }
    let mut deps = BTreeSet::new();
    for (id, &revision) in m.requires.iter().chain(&m.optional) {
        if !valid_id(id)
            || revision == 0
            || (m.requires.contains_key(id) && m.optional.contains_key(id))
            || m.conflicts.contains(id)
        {
            return Err(CompositionError(format!(
                "{}: invalid or contradictory dependency declaration",
                m.plugin
            )));
        }
        match all.get(id) {
            Some(dep) if dep.revision == revision => {
                deps.insert(id);
            }
            Some(_) => {
                return Err(CompositionError(format!(
                    "{} requires {id} revision {revision}",
                    m.plugin
                )));
            }
            None if m.requires.contains_key(id) => {
                return Err(CompositionError(format!(
                    "{} requires missing plugin {id}",
                    m.plugin
                )));
            }
            None => {}
        }
    }
    Ok(deps)
}

fn select_strategies(
    points: &Points<'_>,
    policy: &CompositionPolicy,
) -> Result<BTreeMap<String, PluginId>, CompositionError> {
    let mut selected = BTreeMap::new();
    for (&key, (kind, owners)) in points {
        if *kind != ContributionKind::Strategy {
            continue;
        }
        let owner = match policy.strategies.get(key) {
            Some(id) if owners.contains(id) => id,
            Some(_) => {
                return Err(CompositionError(format!(
                    "selected owner does not offer strategy {key}"
                )));
            }
            None if owners.len() == 1 => owners
                .first()
                .copied()
                .ok_or_else(|| CompositionError("strategy has no owner".into()))?,
            None => {
                return Err(CompositionError(format!(
                    "select one plugin for strategy {key}"
                )));
            }
        };
        selected.insert(key.to_owned(), owner.clone());
    }
    if let Some(key) = policy
        .strategies
        .keys()
        .find(|key| !selected.contains_key(*key))
    {
        return Err(CompositionError(format!("no active strategy named {key}")));
    }
    Ok(selected)
}
