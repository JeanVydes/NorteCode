use super::*;

/// A provider that serves one wire.
fn provider(name: &str, schemas: &[WireSchema]) -> CatalogProvider {
    CatalogProvider {
        name: name.to_owned(),
        doc: None,
        environment_keys: Vec::new(),
        wires: schemas
            .iter()
            .map(|schema| CatalogWire {
                quirks: std::collections::BTreeSet::new(),
                api: format!("https://{name}.invalid/v1"),
                schema: *schema,
                auth: None,
                headers: std::collections::BTreeMap::new(),
            })
            .collect(),
    }
}

fn model(id: &str, provider_id: &str) -> CatalogModel {
    CatalogModel {
        id: id.to_owned(),
        provider_id: provider_id.to_owned(),
        canonical_slug: format!("{provider_id}/{id}"),
        name: id.to_owned(),
        modalities: norte_code_wire::catalog::Modalities {
            input: vec![norte_code_wire::Modality::Text],
            output: vec![norte_code_wire::Modality::Text],
        },
        ..CatalogModel::default()
    }
}

#[test]
fn wire_headers_are_the_headers_the_wire_names() {
    // Headers come from the wire, not from a built-in vendor table: what the
    // provider declares is what goes on the request, and nothing else.
    let mut wire = CatalogWire {
        quirks: std::collections::BTreeSet::new(),
        api: "https://example.invalid/v1".to_owned(),
        schema: WireSchema::OpenAI,
        auth: None,
        headers: std::collections::BTreeMap::new(),
    };
    let provider = CatalogProvider {
        name: "Example".to_owned(),
        doc: None,
        environment_keys: vec![],
        wires: vec![wire.clone()],
    };
    let model = model("m", "example");
    let spec = ModelSpec::from_entry(&Config::default(), &provider, &model, None).expect("spec");
    assert!(spec.headers.is_empty());

    wire.headers
        .insert("X-Custom-Header".to_owned(), "value".to_owned());
    let provider = CatalogProvider {
        name: "Example".to_owned(),
        doc: None,
        environment_keys: vec![],
        wires: vec![wire],
    };
    let spec = ModelSpec::from_entry(&Config::default(), &provider, &model, None).expect("spec");
    assert_eq!(
        spec.headers.get("X-Custom-Header").map(String::as_str),
        Some("value")
    );
}

#[test]
fn model_and_endpoint_quirks_are_merged_only_for_the_selected_wire() {
    use norte::http::Quirk::{NoPromptCacheBreakpoints, NoPromptCacheKey, NoStreamUsage};

    let mut provider = provider("gateway", &[WireSchema::OpenAI, WireSchema::Responses]);
    provider.wires[0].quirks.insert(NoStreamUsage);
    provider.wires[1].quirks.insert(NoPromptCacheKey);
    let mut model = model("m", "gateway");
    model
        .quirks
        .insert(WireSchema::Responses, [NoPromptCacheBreakpoints].into());
    let chat = ModelSpec::from_entry(
        &Config::default(),
        &provider,
        &model,
        Some(WireSchema::OpenAI),
    )
    .expect("chat");
    assert_eq!(chat.quirks, [NoStreamUsage].into());
    let responses = ModelSpec::from_entry(
        &Config::default(),
        &provider,
        &model,
        Some(WireSchema::Responses),
    )
    .expect("responses");
    assert_eq!(
        responses.quirks,
        [NoPromptCacheBreakpoints, NoPromptCacheKey].into()
    );
    let profile = profile(&responses).expect("profile");
    assert_eq!(profile.quirks(), &responses.quirks);
}

#[test]
fn a_quirk_of_the_model_and_the_wire_that_share_a_variant_is_refused() {
    use norte::http::Quirk::NoPromptCacheKey;

    // The model's declaration is the more specific one, but a set cannot hold
    // two values of one variant: the merge would silently keep one of them.
    let mut provider = provider("gateway", &[WireSchema::OpenAI]);
    provider.wires[0].quirks.insert(NoPromptCacheKey);
    let mut model = model("m", "gateway");
    model
        .quirks
        .insert(WireSchema::OpenAI, [NoPromptCacheKey].into());
    let error = ModelSpec::from_entry(
        &Config::default(),
        &provider,
        &model,
        Some(WireSchema::OpenAI),
    )
    .expect_err("a repeated variant must be refused");
    assert!(
        matches!(error, ServiceError::Catalog(_)),
        "the catalogue refuses it before the adapter: {error:?}"
    );
}

#[test]
fn a_parameterized_quirk_the_wire_cannot_apply_is_refused() {
    use norte::http::MaxTokensField as Field;
    use norte::http::Quirk::{MaxTokensField, ReasoningEffortMap};

    // Gemini has no output-limit rename and no effort map: the predicate is the
    // adapter's, so a quirk it does not implement is refused when the adapter
    // is built, not silently ignored.
    let capabilities = GenerationCapabilities::default();
    let mut provider = provider("gemini", &[WireSchema::Google]);
    provider.wires[0]
        .quirks
        .insert(MaxTokensField(Field::MaxCompletionTokens));
    let model = model("m", "gemini");
    let spec = ModelSpec::from_entry(&Config::default(), &provider, &model, None).expect("spec");
    assert!(
        VendorModels.build(&spec, &capabilities).is_err(),
        "an unsupported quirk is refused"
    );
    provider.wires[0].quirks.clear();
    provider.wires[0].quirks.insert(ReasoningEffortMap(
        [("high".to_owned(), "heavy".to_owned())].into(),
    ));
    let spec = ModelSpec::from_entry(&Config::default(), &provider, &model, None).expect("spec");
    assert!(
        VendorModels.build(&spec, &capabilities).is_err(),
        "a parameterized quirk is judged by its value"
    );
}

#[test]
fn every_wire_builds_from_its_endpoint() {
    // One path for all three: the endpoint is the provider's own, and what
    // the adapter speaks is the schema it declared.
    let capabilities = GenerationCapabilities::default();
    for (name, schema) in [
        ("compatible", WireSchema::OpenAI),
        ("anthropic", WireSchema::Anthropic),
        ("google", WireSchema::Google),
    ] {
        let provider = provider(name, &[schema]);
        let model = model("m", name);
        let spec =
            ModelSpec::from_entry(&Config::default(), &provider, &model, None).expect("spec");
        assert_eq!(spec.schema, schema, "{name}");
        assert_eq!(spec.endpoint, format!("https://{name}.invalid/v1"));
        let built = VendorModels.build(&spec, &capabilities);
        assert!(built.is_ok(), "{name} did not build: {:?}", built.err());
    }
}

#[test]
fn every_catalogue_profile_declares_its_real_inference_route() {
    use norte::http::Endpoint;
    for (schema, endpoint, path) in [
        (WireSchema::OpenAI, Endpoint::Inference, "chat/completions"),
        (WireSchema::Responses, Endpoint::Responses, "responses"),
        (WireSchema::Anthropic, Endpoint::Inference, "messages"),
        (
            WireSchema::Google,
            Endpoint::Inference,
            "models/m:streamGenerateContent?alt=sse",
        ),
        (
            WireSchema::Bedrock,
            Endpoint::Inference,
            "model/m/converse-stream",
        ),
    ] {
        let mut catalogue = provider("fixture", &[schema]);
        catalogue.wires.first_mut().expect("one wire").auth = Some(AuthKind::Disabled);
        let spec =
            ModelSpec::from_entry(&Config::default(), &catalogue, &model("m", "fixture"), None)
                .expect("fixture spec");
        let configured = profile(&spec).expect("profile");
        let model = VendorModels
            .build(&spec, &spec.capabilities)
            .expect("adapter");
        assert_eq!(model.reference().provider.as_str(), "fixture");
        assert_eq!(configured.base_url().as_str(), "https://fixture.invalid/v1");
        assert!(matches!(configured.auth(), AuthScheme::None));
        let actual = configured
            .endpoint_for(model.reference(), endpoint)
            .expect("declared inference route");
        assert_eq!(actual, path, "{schema:?}");
    }
}

#[test]
fn a_named_schema_is_honoured_and_an_absent_one_is_refused() {
    // A provider may serve several surfaces; naming one picks it, and
    // naming one it does not serve is an error that says what it has.
    let provider = provider("both", &[WireSchema::Anthropic, WireSchema::Google]);
    let model = model("m", "both");

    let google = ModelSpec::from_entry(
        &Config::default(),
        &provider,
        &model,
        Some(WireSchema::Google),
    )
    .expect("google");
    assert_eq!(google.schema, WireSchema::Google);

    let error = ModelSpec::from_entry(
        &Config::default(),
        &provider,
        &model,
        Some(WireSchema::OpenAI),
    )
    .expect_err("no openai wire");
    let message = error.to_string();
    assert!(message.contains("openai"), "{message}");
    assert!(message.contains("anthropic"), "{message}");
}

#[test]
fn the_preferred_wire_is_used_when_nobody_named_one() {
    // OpenAI first, then Anthropic, then Google: what a person gets when
    // they did not say, and what the picker describes.
    let provider = provider(
        "many",
        &[
            WireSchema::Google,
            WireSchema::Anthropic,
            WireSchema::OpenAI,
        ],
    );
    let model = model("m", "many");
    let spec = ModelSpec::from_entry(&Config::default(), &provider, &model, None).expect("spec");
    assert_eq!(spec.schema, WireSchema::OpenAI);
}

#[test]
fn a_wire_may_name_its_own_credential_header() {
    // A gateway that serves another vendor's shape over its own credential:
    // an Anthropic Messages surface reached with `Authorization: Bearer`.
    // The schema says how the body is shaped and not who is paying, so the
    // wire says which header carries the key, and `None` follows the schema.
    let mut gateway = provider("gateway", &[WireSchema::Anthropic]);
    gateway.wires[0].auth = Some(AuthKind::Bearer);
    let model = model("m", "gateway");
    let spec = ModelSpec::from_entry(&Config::default(), &gateway, &model, None).expect("spec");
    assert_eq!(spec.auth, Some(AuthKind::Bearer));
    let configured = profile(&spec).expect("gateway profile");
    assert!(matches!(configured.auth(), AuthScheme::Bearer(_)));
    assert!(configured.headers().contains_key("anthropic-version"));

    // The default still follows the schema when the wire says nothing.
    let plain = provider("anthropic", &[WireSchema::Anthropic]);
    let spec = ModelSpec::from_entry(&Config::default(), &plain, &model, None).expect("spec");
    assert_eq!(spec.auth, None, "the header follows the schema");
    assert_eq!(
        AuthKind::for_schema(WireSchema::Anthropic),
        AuthKind::XApiKey
    );
    assert_eq!(AuthKind::for_schema(WireSchema::OpenAI), AuthKind::Bearer);
    assert_eq!(
        AuthKind::for_schema(WireSchema::Google),
        AuthKind::XGoogApiKey
    );
    // And a wire may opt out for a local endpoint that wants no credential.
    let mut local = provider("local", &[WireSchema::OpenAI]);
    local.wires[0].auth = Some(AuthKind::Disabled);
    let spec = ModelSpec::from_entry(&Config::default(), &local, &model, None).expect("spec");
    assert_eq!(spec.auth, Some(AuthKind::Disabled));
    assert_eq!(AuthKind::Disabled.header(), None);
}

#[test]
fn a_provider_with_no_wire_cannot_be_reached() {
    let provider = provider("empty", &[]);
    let model = model("m", "empty");
    let error =
        ModelSpec::from_entry(&Config::default(), &provider, &model, None).expect_err("no wire");
    assert!(error.to_string().contains("empty"), "{error}");
}

#[test]
fn a_provider_that_names_no_variable_needs_no_key() {
    // A local endpoint is the case: there is nothing to look up, so nothing
    // is missing.
    let provider = provider("local", &[WireSchema::OpenAI]);
    let model = model("m", "local");
    let spec = ModelSpec::from_entry(&Config::default(), &provider, &model, None).expect("spec");
    assert_eq!(spec.api_key.expose(), "", "nothing to send");
}

#[test]
fn the_label_is_the_reference_a_person_writes() {
    let provider = provider("p", &[WireSchema::OpenAI]);
    let model = model("m", "p");
    let spec = ModelSpec::from_entry(&Config::default(), &provider, &model, None).expect("spec");
    assert_eq!(spec.label(), "p/m");
}

#[test]
fn the_credential_a_spec_asks_for_follows_its_scheme() {
    // The provider names a variable that is not set, so only a wire whose
    // scheme does not ask for a key may build a spec: Bearer, x-api-key and
    // x-goog-api-key need one, Bedrock signs with AWS credentials and a
    // disabled wire needs nothing.
    const UNSET: &str = "NORTE_PROVIDER_SCHEME_TEST_KEY";
    for (schema, needs_key) in [
        (WireSchema::OpenAI, true),
        (WireSchema::Anthropic, true),
        (WireSchema::Google, true),
        (WireSchema::Responses, true),
        (WireSchema::Bedrock, false),
    ] {
        let mut provider = provider("p", &[schema]);
        provider.environment_keys = vec![UNSET.to_owned()];
        let model = model("m", "p");
        let spec = ModelSpec::from_entry(&Config::default(), &provider, &model, None);
        assert_eq!(
            spec.is_err(),
            needs_key,
            "{schema:?}: a key is required only of the header schemes"
        );
    }
    let mut open = provider("open", &[WireSchema::OpenAI]);
    open.environment_keys = vec![UNSET.to_owned()];
    open.wires[0].auth = Some(AuthKind::Disabled);
    let model = model("m", "open");
    let spec = ModelSpec::from_entry(&Config::default(), &open, &model, None).expect("no key");
    assert_eq!(spec.api_key.expose(), "", "a disabled wire sends nothing");
}

#[test]
fn the_region_of_a_bedrock_endpoint_is_read_from_it() {
    assert_eq!(
        aws_region("https://bedrock-runtime.us-east-1.amazonaws.com").expect("region"),
        "us-east-1"
    );
    assert_eq!(
        aws_region("https://bedrock-runtime.eu-west-1.amazonaws.com/model/x/converse")
            .expect("region"),
        "eu-west-1"
    );
    // A gateway under its own name has no region to sign for, and says so
    // instead of signing for a guess.
    assert!(aws_region("https://gateway.invalid/v1").is_err());
}

#[test]
fn bedrock_credentials_come_from_the_host() {
    // The host resolves the credentials and Norte signs: a missing variable is
    // an error that names it, and a session token travels with the pair.
    let environment = |name: &str| match name {
        "AWS_ACCESS_KEY_ID" => Some("AKIA-example".to_owned()),
        "AWS_SECRET_ACCESS_KEY" => Some("secret".to_owned()),
        "AWS_SESSION_TOKEN" => Some("token".to_owned()),
        _ => None,
    };
    let credentials = aws_credentials(&environment).expect("credentials");
    assert_eq!(credentials.access_key_id(), "AKIA-example");
    assert_eq!(credentials.secret_access_key(), "secret");
    assert_eq!(credentials.session_token(), Some("token"));
    // The Debug a log would hold names the key and never the secret.
    let shown = format!("{credentials:?}");
    assert!(!shown.contains("\"secret\""), "{shown}");
    assert!(!shown.contains("\"token\""), "{shown}");

    let error = aws_credentials(&|_| None).expect_err("nothing is set");
    assert!(error.to_string().contains("AWS_ACCESS_KEY_ID"), "{error}");
}

#[test]
fn bedrock_signs_with_the_credentials_of_the_environment() {
    // The host resolves the credentials; Norte signs. The region comes from the
    // endpoint, so a gateway under its own name cannot be signed for a guess.
    assert_eq!(
        AuthKind::for_schema(WireSchema::Bedrock),
        AuthKind::AwsSigV4
    );
    assert_eq!(
        AuthKind::AwsSigV4.header(),
        None,
        "the signature is not one header"
    );
    let mut provider = provider("bedrock", &[WireSchema::Bedrock]);
    provider.wires[0].api = "https://bedrock-runtime.us-east-1.amazonaws.com".to_owned();
    let model = model("m", "bedrock");
    let spec = ModelSpec::from_entry(&Config::default(), &provider, &model, None).expect("spec");
    assert_eq!(
        aws_region(&spec.endpoint).expect("region"),
        "us-east-1",
        "the endpoint is where the region comes from"
    );
}

#[test]
fn a_spec_carries_the_configured_provider_transport_policy() {
    let provider = provider("p", &[WireSchema::OpenAI]);
    let model = model("m", "p");
    let http = ProviderHttpConfig {
        connect_max_retries: 1,
        connect_timeout_ms: 1_234,
        request_timeout_ms: 5_678,
        stream_idle_timeout_ms: 9_012,
    };
    let config = Config {
        provider_http: http,
        ..Config::default()
    };
    let spec = ModelSpec::from_entry(&config, &provider, &model, None).expect("spec");
    assert_eq!(spec.http.connect_max_retries, http.connect_max_retries);
    assert_eq!(spec.http.connect_timeout_ms, http.connect_timeout_ms);
    assert_eq!(spec.http.request_timeout_ms, http.request_timeout_ms);
    assert_eq!(
        spec.http.stream_idle_timeout_ms,
        http.stream_idle_timeout_ms
    );
    assert!(
        VendorModels
            .build(&spec, &GenerationCapabilities::default())
            .is_ok()
    );
}
