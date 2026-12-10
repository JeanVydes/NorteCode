//! Mapping a catalogue model to Norte's capability declaration.
//!
//! This is the one place where a provider fact becomes [`norte::Capabilities`].
//! Every mapping here is total and from an enum to an enum: a name the
//! catalogue does not carry is a name that was never in the file, because the
//! file's enums refused it at parse time. Nothing is guessed and nothing is
//! inferred from a string, and there are no overrides above it — the catalogue
//! is the authority on what a model can do, and the configuration no longer
//! holds a second opinion.

use std::collections::BTreeSet;

use norte::{
    CacheMode, Capabilities, Feature, GenerationSupport, Modality, Reasoning, ReasoningEffort,
    StreamingGranularity, StructuredOutputMode, SupportedParam, ToolKind,
};

use norte_code_wire::catalog::{Model, SupportedEffort, WireSchema};

/// The Norte wire family and cache mode a catalogue schema implies.
///
/// They are inherent methods on the file's own enum rather than a second type
/// that renames it. `WireKind` was that second type: `Chat` was `OpenAI`,
/// `Messages` was `Anthropic` and `GenerateContent` was `Google`, so every value
/// had two names and a conversion between them that could only be a bug.
pub trait WireSchemaExt {
    /// The Norte wire-family string.
    ///
    /// The crate that implements each wire owns the string, so it is read from
    /// there rather than written out here where it could drift from it.
    #[must_use]
    fn family(self) -> &'static str;

    /// The quirks the selected Norte adapter implements.
    ///
    /// Support is a predicate on the wire, not a list: a quirk may carry data,
    /// so only the adapter can say whether it handles one.
    fn supports_quirk(self, quirk: &norte::http::Quirk) -> bool;

    /// How the wire's provider caches prompt prefixes.
    ///
    /// Anthropic's cache is explicit — the request marks the blocks it wants
    /// cached — and the other two do it themselves from the prefix.
    #[must_use]
    fn cache_mode(self) -> CacheMode;
}
impl WireSchemaExt for WireSchema {
    fn family(self) -> &'static str {
        match self {
            Self::OpenAI => norte::openai::WIRE_CHAT,
            Self::Anthropic => norte::anthropic::WIRE_MESSAGES,
            Self::Google => norte::gemini::WIRE_GENERATE,
            Self::Responses => norte::openai::WIRE_RESPONSES,
            Self::Bedrock => norte::bedrock::WIRE_CONVERSE,
        }
    }

    fn supports_quirk(self, quirk: &norte::http::Quirk) -> bool {
        use norte::http::WireAdapter as _;
        match self {
            Self::OpenAI => norte::OpenAiChat::supports(quirk),
            Self::Responses => norte::OpenAiResponses::supports(quirk),
            Self::Anthropic => norte::AnthropicMessages::supports(quirk),
            Self::Google => norte::GeminiGenerate::supports(quirk),
            Self::Bedrock => norte::bedrock::BedrockConverse::supports(quirk),
        }
    }

    fn cache_mode(self) -> CacheMode {
        match self {
            Self::Anthropic => CacheMode::Explicit,
            Self::OpenAI | Self::Google | Self::Responses | Self::Bedrock => CacheMode::Automatic,
        }
    }
}

/// A catalogue modality as the engine's own.
///
/// The catalogue carries the same set the engine names, so the mapping is
/// total and the compiler flags a variant added on either side.
#[must_use]
fn convert_modality(modality: norte_code_wire::Modality) -> Modality {
    match modality {
        norte_code_wire::Modality::Image => Modality::Image,
        norte_code_wire::Modality::Audio => Modality::Audio,
        norte_code_wire::Modality::Video => Modality::Video,
        norte_code_wire::Modality::Document => Modality::Document,
        // Text, and any modality a newer Norte adds that this build cannot
        // name: the catalogue said nothing about it, and text is the one
        // every model can hold.
        _ => Modality::Text,
    }
}

/// The capabilities a catalogue model declares.
///
/// A missing limit stays absent, which makes compaction refuse for that model
/// with a visible warning instead of guessing at a window it does not know.
#[must_use]
pub fn capabilities(model: &Model, schema: WireSchema) -> Capabilities {
    let mut builder = Capabilities::builder()
        .streaming(StreamingGranularity::Delta)
        .cache(schema.cache_mode())
        .reasoning(reasoning(model))
        .generation(GenerationSupport {
            supported: model.supported_params.iter().copied().collect(),
            complete: model.supported_params_complete,
        });

    // An empty input list means the file said nothing, and an entry that says
    // nothing is not an entry that refuses everything: a model that accepted no
    // part could not hold a conversation either, so text is assumed.
    if model.modalities.input.is_empty() {
        builder = builder.input(Modality::Text);
    }
    for modality in &model.modalities.input {
        builder = builder.input(convert_modality(*modality));
    }
    if model.modalities.output.is_empty() {
        builder = builder.output(Modality::Text);
    }
    for modality in &model.modalities.output {
        builder = builder.output(convert_modality(*modality));
    }

    for feature in features(model) {
        builder = builder.feature(feature);
    }
    if model.supported_params.contains(&SupportedParam::Tools) {
        builder = builder.tool_kind(ToolKind::Function);
    }
    if model
        .supported_params
        .contains(&SupportedParam::StructuredOutput)
    {
        builder = builder.structured_output(StructuredOutputMode::JsonSchema);
    }
    if model
        .supported_params
        .contains(&SupportedParam::ResponseFormat)
    {
        builder = builder.structured_output(StructuredOutputMode::JsonObject);
    }
    if let Some(context) = model.limit.context {
        builder = builder.max_context(context);
    }
    if let Some(output) = model.limit.output {
        builder = builder.max_output(output);
    }

    builder.build()
}

/// Maps catalogue flags that represent independent model capabilities.
fn features(model: &Model) -> Vec<Feature> {
    let mut features = Vec::new();
    let has = |param: SupportedParam| model.supported_params.contains(&param);
    if has(SupportedParam::ToolChoice) {
        features.push(Feature::ForcedToolChoice);
    }
    if has(SupportedParam::Logprobs) || has(SupportedParam::TopLogprobs) {
        features.push(Feature::Logprobs);
    }
    features
}

/// The reasoning declaration a catalogue model carries.
///
/// `mandatory` is what makes `can_disable` false: a model that always reasons
/// cannot be asked not to, which is a fact about the model and not a default a
/// person may change.
#[must_use]
pub fn reasoning(model: &Model) -> Reasoning {
    let declared = &model.reasoning;
    let mut efforts: BTreeSet<ReasoningEffort> = declared
        .supported_efforts
        .iter()
        .filter_map(|effort| effort_of(*effort))
        .collect();
    if let Some(default) = declared.default_effort.and_then(effort_of) {
        efforts.insert(default);
    }
    // A model that reasons but declares no effort at all still reasons: the
    // declaration says so, and refusing every setting would leave a control the
    // provider offers unusable. The effort set stays empty in that case, which
    // is what leaves the neutral request as the only choice.
    let supported = declared.mandatory
        || declared.default_enabled
        || declared.budget_supported
        || !declared.supported_efforts.is_empty();
    Reasoning {
        supported,
        // A model that does not reason has nothing to turn off, and one that
        // always reasons cannot be asked to stop. The file says the rest: an
        // effort list that names `none` is a provider that accepts off, and a
        // provider that accepts it without listing it is a provider whose
        // dialect this host does not guess at.
        can_disable: supported
            && !declared.mandatory
            && declared.supported_efforts.contains(&SupportedEffort::None),
        efforts,
        supports_budget: declared.budget_supported,
        // The catalogue carries no ceiling, only whether a budget is taken: a
        // number invented here would be a limit the provider never agreed to.
        max_budget: None,
    }
}

/// Norte's effort for a catalogue one, when the two name the same thing.
///
/// `None` is not an effort — it is reasoning turned off — so it maps to nothing
/// here and is read where `can_disable` is decided.
#[must_use]
pub fn effort_of(effort: SupportedEffort) -> Option<ReasoningEffort> {
    match effort {
        SupportedEffort::None => None,
        SupportedEffort::Minimal => Some(ReasoningEffort::Minimal),
        SupportedEffort::Low => Some(ReasoningEffort::Low),
        SupportedEffort::Medium => Some(ReasoningEffort::Medium),
        SupportedEffort::High => Some(ReasoningEffort::High),
        SupportedEffort::Xhigh => Some(ReasoningEffort::XHigh),
        SupportedEffort::Max => Some(ReasoningEffort::Max),
    }
}

#[cfg(test)]
#[path = "../../tests/unit/catalog/map.rs"]
mod tests;
