//! A private declarative result. A ticket is an expiring lookup, never authority itself.
use crate::PresentationTicket;
use crate::plugin_widgets::WidgetView;

/// One safe control a particular private presentation offers. It carries neither target
/// arguments nor selectors for a different principal, session or generation.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct PresentedAction {
    /// Visible text for a user making an explicit choice.
    pub label: String,
    /// One-time, opaque handle accepted only by the original live controller.
    pub ticket: PresentationTicket,
}

/// Optional richer presentation for a command that always retains a text fallback.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct ActionPresentation {
    /// Client-independent visual content; rendering never performs an effect.
    #[serde(
        default,
        deserialize_with = "read_optional_view",
        skip_serializing_if = "Option::is_none"
    )]
    pub view: Option<WidgetView>,
    /// Explicit choices, resolved and authorized again only on a user's invocation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<PresentedAction>,
}

/// Graphics are advisory. Never discard the separately decoded result or relax ticket validation
/// just because a newer server offers a widget this client cannot render.
fn read_optional_view<'de, D>(deserializer: D) -> Result<Option<WidgetView>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum Supported {
        View(WidgetView),
        Other(serde::de::IgnoredAny),
    }
    use serde::Deserialize as _;
    Ok(match Supported::deserialize(deserializer)? {
        Supported::View(view) => Some(view),
        Supported::Other(_) => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PluginCommandCompleted;
    #[test]
    fn unknown_visual_does_not_erase_fallback_or_relax_ticket_shape() {
        let raw = r#"{"command":"echo","message":"plain","presentation":{"view":{"title":"future","content":[{"kind":"future"}]},"actions":[]}}"#;
        let result: PluginCommandCompleted = serde_json::from_str(raw).expect("text fallback");
        assert_eq!(result.message, "plain");
        assert!(result.presentation.expect("presentation").view.is_none());
        let invalid = r#"{"view":{"title":"future","content":[{"kind":"future"}]},"actions":[{"label":"action"}]}"#;
        assert!(serde_json::from_str::<ActionPresentation>(invalid).is_err());
    }
}
