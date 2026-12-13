//! Mapping a catalogue model to Norte's capability declaration.
//!
//! This is the one place where a provider fact becomes [`norte::GenerationCapabilities`].
//! Every mapping here is total and from an enum to an enum: a name the
//! catalogue does not carry is a name that was never in the file, because the
//! file's enums refused it at parse time. Nothing is guessed and nothing is
//! inferred from a string, and there are no overrides above it — the catalogue
//! is the authority on what a model can do, and the configuration no longer
//! holds a second opinion.

use norte::{
    CacheMechanism, Feature, GenerationCapabilities, GenerationSupport, Modality, Reasoning,
    ReasoningEffort, StreamingGranularity, StructuredOutputMode, SupportedParam, ToolKind,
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
    fn cache_mechanism(self) -> CacheMechanism;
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
        match self {
            Self::OpenAI => norte::openai::OpenAiChat::supports(quirk),
            Self::Responses => norte::openai::OpenAiResponses::supports(quirk),
            Self::Anthropic => norte::anthropic::AnthropicMessages::supports(quirk),
            Self::Google => norte::gemini::GeminiGenerate::supports(quirk),
            Self::Bedrock => norte::bedrock::BedrockConverse::supports(quirk),
        }
    }

    fn cache_mechanism(self) -> CacheMechanism {
        match self {
            Self::Anthropic => CacheMechanism::Explicit,
            Self::OpenAI | Self::Google | Self::Responses | Self::Bedrock => {
                CacheMechanism::Automatic
            }
        }
    }
}

/// The capabilities a catalogue model declares.
///
/// A missing limit stays absent, which makes compaction refuse for that model
/// with a visible warning instead of guessing at a window it does not know.
///
/// # Errors
///
/// Returns the SDK validation error for inconsistent reasoning or token limits.
pub fn capabilities(model: &Model, schema: WireSchema) -> norte::Result<GenerationCapabilities> {
    let mut builder = GenerationCapabilities::builder()
        .streaming(StreamingGranularity::Delta)
        .cache_mechanism(schema.cache_mechanism())
        .reasoning(reasoning(model)?)
        .generation(
            GenerationSupport::builder()
                .supported_parameters(model.supported_params.iter().copied())
                .complete(model.supported_params_complete)
                .build(),
        );

    // An empty input list means the file said nothing, and an entry that says
    // nothing is not an entry that refuses everything: a model that accepted no
    // part could not hold a conversation either, so text is assumed.
    if model.modalities.input.is_empty() {
        builder = builder.input(Modality::Text);
    }
    for modality in &model.modalities.input {
        builder = builder.input(*modality);
    }
    if model.modalities.output.is_empty() {
        builder = builder.output(Modality::Text);
    }
    for modality in &model.modalities.output {
        builder = builder.output(*modality);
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
///
/// # Errors
///
/// Returns the SDK validation error for inconsistent reasoning declarations.
pub fn reasoning(model: &Model) -> norte::Result<Reasoning> {
    let declared = &model.reasoning;
    let default = declared.default_effort.and_then(effort_of);
    let supported = declared.mandatory
        || declared.default_enabled
        || declared.budget_supported
        || default.is_some()
        || !declared.supported_efforts.is_empty();
    let can_disable = supported
        && !declared.mandatory
        && declared.supported_efforts.contains(&SupportedEffort::None);
    let efforts = declared
        .supported_efforts
        .iter()
        .copied()
        .filter_map(effort_of)
        .chain(default);
    Reasoning::builder()
        .supported(supported)
        .can_disable(can_disable)
        .efforts(efforts)
        .supports_budget(declared.budget_supported)
        .build()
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
