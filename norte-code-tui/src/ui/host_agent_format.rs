//! Formatting helpers for safe agent profile details.

pub(super) fn ref_id(reference: Option<&norte_code_wire::AgentRef>) -> String {
    reference.map_or_else(|| "not configured".to_owned(), |item| item.id.clone())
}

pub(super) fn enabled(value: bool) -> &'static str {
    if value { "on" } else { "off" }
}

pub(super) fn list_or_none(items: &[String]) -> String {
    if items.is_empty() {
        "none".to_owned()
    } else {
        items.join(", ")
    }
}

pub(super) fn modality_label(modality: norte_code_wire::Modality) -> &'static str {
    match modality {
        norte_code_wire::Modality::Text => "text",
        norte_code_wire::Modality::Image => "image",
        norte_code_wire::Modality::Audio => "audio",
        norte_code_wire::Modality::Video => "video",
        norte_code_wire::Modality::Document => "document",
        _ => "other",
    }
}

pub(super) fn modality_list(modalities: &[norte_code_wire::Modality]) -> String {
    if modalities.is_empty() {
        "none reported".to_owned()
    } else {
        modalities
            .iter()
            .map(|modality| modality_label(*modality))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

pub(super) fn reasoning_label(reasoning: &norte_code_wire::AgentReasoningSummary) -> String {
    match reasoning {
        norte_code_wire::AgentReasoningSummary::Automatic => "automatic".to_owned(),
        norte_code_wire::AgentReasoningSummary::Disabled => "off".to_owned(),
        norte_code_wire::AgentReasoningSummary::Effort(effort) => effort.clone(),
        norte_code_wire::AgentReasoningSummary::Budget(tokens) => format!("{tokens} tokens"),
        norte_code_wire::AgentReasoningSummary::Custom => "custom value".to_owned(),
    }
}
