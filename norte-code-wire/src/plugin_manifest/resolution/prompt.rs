//! Validate bounded static and conditional contribution data before registry publication.
use super::{CompositionError, ContributionKind, PluginManifest};

pub(super) fn validate_prompt(
    m: &PluginManifest,
    prompt_bytes: &mut usize,
) -> Result<(), CompositionError> {
    use crate::plugin_manifest::PluginCapability::{ComposeTurnPrompt, ContributePrompt};
    if m.summary_request.is_some()
        != (m
            .contributions
            .get(crate::plugin_manifest::SUMMARY_STRATEGY)
            == Some(&ContributionKind::Strategy))
        || (m
            .contributions
            .contains_key(crate::plugin_manifest::SUMMARY_STRATEGY)
            && m.summary_request.is_none())
    {
        return Err(CompositionError(format!(
            "{}: summary strategy requires a matching recipe",
            m.plugin
        )));
    }
    let entries = m
        .prompt
        .iter()
        .map(|f| (ContributePrompt, f))
        .chain(m.turn_prompts.values().map(|f| (ComposeTurnPrompt, f)));
    for (cap, fragment) in entries.chain(m.summary_request.iter().map(|f| {
        (
            crate::plugin_manifest::PluginCapability::GuideCompactionSummary,
            f,
        )
    })) {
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
