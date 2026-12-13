use super::*;
use norte::SupportedParam;
use norte_code_wire::catalog::{Limit, Modalities, Reasoning as Declared};

fn model() -> Model {
    Model {
        id: "m".to_owned(),
        provider_id: "p".to_owned(),
        canonical_slug: "p/m".to_owned(),
        name: "m".to_owned(),
        limit: Limit {
            context: Some(128_000),
            output: Some(8_192),
        },
        modalities: Modalities {
            input: vec![Modality::Text, Modality::Image],
            output: vec![Modality::Text],
        },
        supported_params: vec![SupportedParam::Tools, SupportedParam::Temperature],
        ..Model::default()
    }
}

#[test]
fn every_schema_names_its_wire_family() {
    // The schema is what a person writes in `providers.json`, and the family
    // is Norte's name for the wire it selects. There is one type and not two
    // names for each value: `WireKind::Chat` and `WireSchema::OpenAI` were
    // the same fact written twice.
    assert_eq!(WireSchema::OpenAI.family(), norte::openai::WIRE_CHAT);
    assert_eq!(
        WireSchema::Anthropic.family(),
        norte::anthropic::WIRE_MESSAGES
    );
    assert_eq!(WireSchema::Google.family(), norte::gemini::WIRE_GENERATE);
    assert_eq!(WireSchema::Bedrock.family(), norte::bedrock::WIRE_CONVERSE);
}

#[test]
fn a_quirk_is_supported_by_the_adapter_of_its_wire() {
    // The predicate is the adapter's, per wire: a quirk one wire honours is not
    // thereby honoured by another.
    use norte::http::Quirk;
    assert!(WireSchema::Anthropic.supports_quirk(&Quirk::NoPromptCacheBreakpoints));
    assert!(!WireSchema::OpenAI.supports_quirk(&Quirk::NoPromptCacheBreakpoints));
    assert!(WireSchema::Bedrock.supports_quirk(&Quirk::NoSeed));
    assert!(WireSchema::Google.supports_quirk(&Quirk::NoSeed));
}

#[test]
fn only_anthropic_caches_explicitly() {
    assert_eq!(
        WireSchema::Anthropic.cache_mechanism(),
        CacheMechanism::Explicit
    );
    assert_eq!(
        WireSchema::OpenAI.cache_mechanism(),
        CacheMechanism::Automatic
    );
    assert_eq!(
        WireSchema::Google.cache_mechanism(),
        CacheMechanism::Automatic
    );
}

#[test]
fn a_model_that_takes_tools_declares_the_function_tool_kind() {
    let declared = capabilities(&model(), WireSchema::OpenAI).expect("valid capabilities");
    assert!(declared.tool_kinds().contains(&ToolKind::Function));
    assert_eq!(declared.max_context(), Some(128_000));
    assert_eq!(declared.max_output(), Some(8_192));
    assert!(declared.modalities().supports_input(Modality::Image));
    assert!(declared.modalities().supports_output(Modality::Text));
}

#[test]
fn a_model_with_no_parameter_list_takes_no_tools() {
    // The list is what says so: an entry that does not name `tools` is an
    // entry whose model cannot call one, and the conservative reading is
    // what the provider declared.
    let mut bare = model();
    bare.supported_params.clear();
    let declared = capabilities(&bare, WireSchema::OpenAI).expect("valid capabilities");
    assert!(!declared.tool_kinds().contains(&ToolKind::Function));
}

#[test]
fn structured_output_follows_the_parameter_list() {
    let mut sample = model();
    assert!(
        capabilities(&sample, WireSchema::OpenAI)
            .expect("valid capabilities")
            .structured_output()
            .is_empty()
    );
    sample
        .supported_params
        .push(SupportedParam::StructuredOutput);
    assert!(
        capabilities(&sample, WireSchema::OpenAI)
            .expect("valid capabilities")
            .structured_output()
            .contains(&StructuredOutputMode::JsonSchema)
    );
}

#[test]
fn an_empty_modality_list_is_text_and_not_nothing() {
    let mut bare = model();
    bare.modalities.input.clear();
    bare.modalities.output.clear();
    let declared = capabilities(&bare, WireSchema::OpenAI).expect("valid capabilities");
    assert!(declared.modalities().supports_input(Modality::Text));
    assert!(declared.modalities().supports_output(Modality::Text));
}

#[test]
fn a_mandatory_model_cannot_be_turned_off() {
    // The case the field exists for: some models always reason, and asking
    // otherwise is asking for something the provider will not do.
    let mut sample = model();
    sample.reasoning = Declared {
        mandatory: true,
        default_enabled: true,
        supported_efforts: vec![SupportedEffort::Low, SupportedEffort::High],
        ..Declared::default()
    };
    let declared = reasoning(&sample).expect("valid reasoning");
    assert!(declared.supported());
    assert!(!declared.can_disable(), "mandatory means it cannot be off");
    assert!(declared.efforts().contains(&ReasoningEffort::High));
}

#[test]
fn efforts_and_the_default_are_both_offered() {
    let mut sample = model();
    sample.reasoning = Declared {
        default_enabled: true,
        default_effort: Some(SupportedEffort::Medium),
        supported_efforts: vec![
            SupportedEffort::None,
            SupportedEffort::Low,
            SupportedEffort::Xhigh,
        ],
        budget_supported: true,
        ..Declared::default()
    };
    let declared = reasoning(&sample).expect("valid reasoning");
    assert!(declared.supported());
    assert!(declared.can_disable());
    assert!(declared.efforts().contains(&ReasoningEffort::Low));
    assert!(declared.efforts().contains(&ReasoningEffort::XHigh));
    assert!(
        declared.efforts().contains(&ReasoningEffort::Medium),
        "the default is offered whether or not the list repeats it"
    );
    assert!(declared.supports_budget());
}

#[test]
fn a_model_that_does_not_reason_declares_nothing() {
    let declared = reasoning(&model()).expect("valid reasoning");
    assert!(!declared.supported());
    assert!(declared.efforts().is_empty());
    assert!(!declared.can_disable());
}

#[test]
fn a_parameter_that_is_a_feature_becomes_one() {
    let mut sample = model();
    sample.supported_params.push(SupportedParam::ToolChoice);
    sample.supported_params.push(SupportedParam::Logprobs);
    let declared = capabilities(&sample, WireSchema::OpenAI).expect("valid capabilities");
    assert!(declared.features().contains(&Feature::ForcedToolChoice));
    assert!(declared.features().contains(&Feature::Logprobs));
}

#[test]
fn every_documented_parameter_is_accepted() {
    // Not every name maps to something Norte asks about — `temperature` and
    // `seed` are request fields, not capabilities — so this asserts the ones
    // that do and that the rest are read without a panic.
    let mut sample = model();
    sample.supported_params = vec![
        SupportedParam::FrequencyPenalty,
        SupportedParam::IncludeReasoning,
        SupportedParam::Logprobs,
        SupportedParam::MaxOutputTokens,
        SupportedParam::MinP,
        SupportedParam::PresencePenalty,
        SupportedParam::Reasoning,
        SupportedParam::ReasoningEffort,
        SupportedParam::ResponseFormat,
        SupportedParam::Seed,
        SupportedParam::StopSequences,
        SupportedParam::StructuredOutput,
        SupportedParam::Temperature,
        SupportedParam::ToolChoice,
        SupportedParam::Tools,
        SupportedParam::TopP,
        SupportedParam::TopLogprobs,
        SupportedParam::TopK,
        SupportedParam::Verbosity,
    ];
    let declared = capabilities(&sample, WireSchema::OpenAI).expect("valid capabilities");
    assert!(declared.tool_kinds().contains(&ToolKind::Function));
    assert!(
        declared
            .structured_output()
            .contains(&StructuredOutputMode::JsonSchema)
    );
    assert!(declared.features().contains(&Feature::ForcedToolChoice));
    assert!(declared.features().contains(&Feature::Logprobs));
}

#[test]
fn catalogue_completeness_controls_missing_parameter_support() {
    use norte::ParameterSupport;

    let mut entry = model();
    let caps = capabilities(&entry, WireSchema::OpenAI).expect("valid capabilities");
    assert_eq!(
        caps.generation().support(SupportedParam::Temperature),
        ParameterSupport::Supported
    );
    assert_eq!(
        caps.generation().support(SupportedParam::Seed),
        ParameterSupport::Unknown
    );
    entry.supported_params_complete = true;
    let caps = capabilities(&entry, WireSchema::OpenAI).expect("valid capabilities");
    assert_eq!(
        caps.generation().support(SupportedParam::Seed),
        ParameterSupport::Unsupported
    );
}

#[test]
fn default_effort_without_an_effort_list_is_still_supported() {
    let mut entry = model();
    entry.reasoning.default_effort = Some(SupportedEffort::Medium);
    let caps = capabilities(&entry, WireSchema::OpenAI).expect("valid default effort");
    assert!(caps.reasoning().supported());
    assert!(
        caps.reasoning()
            .efforts()
            .contains(&ReasoningEffort::Medium)
    );
    assert!(!caps.reasoning().can_disable());
}

#[test]
fn invalid_generation_limits_propagate_to_the_caller() {
    let mut entry = model();
    entry.limit.output = Some(0);
    assert!(matches!(
        capabilities(&entry, WireSchema::OpenAI),
        Err(norte::Error::InvalidInput(_))
    ));
}
