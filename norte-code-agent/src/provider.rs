//! Provider construction: turning a catalogue entry into a Norte model.
//!
//! The catalogue is the only source of provider data: a provider's `wires` say
//! which API surfaces it serves and where each one lives, its
//! `environment_keys` name the variables that may hold the key, and the model
//! supplies the limits, modalities and reasoning it declares. Nothing here
//! hardcodes a vendor URL.
//!
//! The wire is chosen from the provider's own list: the schema a caller named,
//! or the preferred one when nobody said. The endpoint always comes from the
//! wire: a base URL a person owns: and every request goes through a
//! [`VendorProfile`], so there is one path for a vendor this build has never
//! heard of and one for the three everyone knows.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use norte::anthropic::AnthropicMessages;
use norte::gemini::GeminiGenerate;
use norte::http::{
    AuthScheme, AwsCredentials, AwsSigV4, AwsSigningConfig, HttpClient, HttpTransport, Quirks,
    TransportPolicy, VendorProfile,
};
use norte::openai::{OpenAiChat, OpenAiResponses};
use norte::{Capabilities, Model, ModelId, ModelRef, ProviderId, WireFamily};

use norte_code_protocol::catalog::{Catalog, CatalogError};
/// A `providers.json` entry's wire: a base URL and the schema it speaks.
pub use norte_code_wire::catalog::Wire as CatalogWire;
use norte_code_wire::catalog::{
    AuthKind, Model as CatalogModel, Provider as CatalogProvider, WireSchema,
};

use norte_code_protocol::config::{ApiKey, Config, ConfigError, ProviderHttpConfig};

use crate::ServiceError;

/// Everything needed to build one model.
#[derive(Clone, Debug)]
pub struct ModelSpec {
    /// The catalogue's provider id, as in `openai`, `anthropic`, `google`,
    /// `openrouter` or `groq`.
    pub provider: String,
    /// The model id, as the vendor spells it.
    pub model: String,
    /// The base URL the wire's requests go to, from the provider's own entry.
    pub endpoint: String,
    /// The API key. Its `Debug` output is redacted.
    pub api_key: ApiKey,
    /// The schema the provider serves for this model.
    ///
    /// It is what the wire *is*: which adapter speaks it and whether the prompt
    /// cache is explicit follow from it, and so does the credential header -
    /// unless the wire named one of its own, which is `auth`.
    pub schema: WireSchema,
    /// The credential header, when the wire named one its schema does not
    /// imply.
    ///
    /// A gateway that serves another vendor's shape over its own credential -
    /// an Anthropic Messages surface reached with `Authorization: Bearer` -
    /// says so on its wire, and the header here is that. `None` is the common
    /// case: the header follows from the schema.
    pub auth: Option<AuthKind>,
    /// The capability declaration the catalogue entry and config produce.
    pub capabilities: Capabilities,
    /// Endpoint and model wire deviations applied by the adapter.
    pub quirks: Quirks,
    /// The headers sent with every request to this provider.
    pub headers: BTreeMap<String, String>,
    /// The transport policy this provider's adapter follows.
    pub http: ProviderHttpConfig,
}

impl ModelSpec {
    /// Builds a spec from a catalogue provider and one of its models.
    ///
    /// The provider supplies the wire, its base URL and the variables that may
    /// hold the key; the model supplies the limits, modalities, parameters and
    /// reasoning it declares. `schema` is the wire the caller named with
    /// `--wire`, and `None` takes the provider's preferred one.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError`] when the provider serves no wire of the named
    /// schema, when it serves none at all, or when no key can be resolved.
    pub fn from_entry(
        config: &Config,
        provider: &CatalogProvider,
        model: &CatalogModel,
        schema: Option<WireSchema>,
    ) -> Result<Self, ServiceError> {
        let wire = select_wire(provider, model, schema)?;
        // The credential depends on the scheme: a Bedrock wire signs with AWS
        // credentials and has no API key, and a wire that needs none must not
        // be asked for one either.
        let auth = wire
            .auth
            .unwrap_or_else(|| AuthKind::for_schema(wire.schema));
        let api_key = match auth {
            AuthKind::AwsSigV4 | AuthKind::Disabled => ApiKey::new(String::new()),
            AuthKind::Bearer | AuthKind::XApiKey | AuthKind::XGoogApiKey => {
                config.resolve_api_key(&model.provider_id, &provider.environment_keys)?
            }
        };
        // The wire and the model each declare quirks for this wire, and a set
        // cannot hold two values of one variant: the second would be dropped
        // without a word, and which one survived would be enum order. The
        // catalogue validates each side alone, so the union is checked here.
        let quirks = Quirks::from_iter(
            wire.quirks
                .iter()
                .chain(model.quirks.get(&wire.schema).into_iter().flatten())
                .cloned(),
        );
        let declared = wire.quirks.len() + model.quirks.get(&wire.schema).map_or(0, BTreeSet::len);
        if declared != quirks.len() {
            return Err(ServiceError::Catalog(CatalogError::ConflictingQuirk {
                entry: model.key(),
                wire: wire.schema,
            }));
        }
        Ok(Self {
            provider: model.provider_id.clone(),
            model: model.id.clone(),
            endpoint: wire.api.clone(),
            api_key,
            schema: wire.schema,
            auth: wire.auth,
            capabilities: norte_code_protocol::catalog::capabilities(model, wire.schema),
            quirks,
            headers: wire.headers.clone(),
            http: config.provider_http,
        })
    }

    /// Looks a provider and a model up in the catalogue and builds it.
    ///
    /// The two arrive apart: a provider is its own key and a model id may carry
    /// slashes of its own, so the pair is never carried as one string that has
    /// to be taken apart again.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError`] when the provider or the model is not in the
    /// catalogue, or no key is available.
    pub fn from_catalog(
        config: &Config,
        catalog: &Catalog,
        provider_id: &str,
        model_id: &str,
        schema: Option<WireSchema>,
    ) -> Result<Self, ServiceError> {
        if catalog.providers().is_empty() {
            // The catalogue files are a person's, not a download: an empty
            // one is a setup step that has not been done. A catalogue plugin
            // may still have fed the service an in-memory catalogue, in which
            // case this branch is unreachable: the service tries that first.
            return Err(ServiceError::Unsupported(
                "no provider is configured. Add one to providers.json (or install a \
                 catalogue plugin that offers one), then re-read the catalogue.",
            ));
        }
        let provider = catalog
            .provider(provider_id)
            .ok_or_else(|| ServiceError::UnknownProvider(provider_id.to_owned()))?;
        let model =
            catalog
                .find(provider_id, model_id)
                .ok_or_else(|| ServiceError::UnknownModel {
                    provider: provider_id.to_owned(),
                    model: model_id.to_owned(),
                })?;
        Self::from_entry(config, provider, model, schema)
    }

    /// The `provider/model` label.
    #[must_use]
    pub fn label(&self) -> String {
        format!("{}/{}", self.provider, self.model)
    }
}

/// The wire a model is reached over.
///
/// A named schema resolves against the provider's list and a schema it does not
/// serve is an error that says what it does serve. With nothing named the
/// provider's preferred wire is taken, which is its `OpenAI` surface when it has
/// one. A provider with no wires at all has nowhere to send a request.
fn select_wire<'a>(
    provider: &'a CatalogProvider,
    model: &CatalogModel,
    schema: Option<WireSchema>,
) -> Result<&'a CatalogWire, ServiceError> {
    match schema {
        Some(schema) => provider.wire(schema).ok_or_else(|| {
            ServiceError::Catalog(CatalogError::NoSuchWire {
                provider: model.provider_id.clone(),
                wanted: schema.label().to_owned(),
                offered: provider.offered(),
            })
        }),
        None => provider.preferred_wire().ok_or_else(|| {
            ServiceError::Catalog(CatalogError::NoSuchWire {
                provider: model.provider_id.clone(),
                wanted: WireSchema::OpenAI.label().to_owned(),
                offered: "nothing".to_owned(),
            })
        }),
    }
}

/// Builds a Norte model from a [`ModelSpec`]. Tests implement this to inject a
/// scripted model.
pub trait ModelFactory: Send + Sync {
    /// Builds the model with the host's capability declaration.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError`] when the provider is unknown or its
    /// configuration is invalid.
    fn build(
        &self,
        spec: &ModelSpec,
        capabilities: &Capabilities,
    ) -> Result<Arc<dyn Model>, ServiceError>;
}

/// Builds every provider the catalogue names.
#[derive(Clone, Copy, Debug, Default)]
pub struct VendorModels;

impl ModelFactory for VendorModels {
    fn build(
        &self,
        spec: &ModelSpec,
        capabilities: &Capabilities,
    ) -> Result<Arc<dyn Model>, ServiceError> {
        let key = spec.api_key.expose().to_owned();
        if spec.provider.trim().is_empty() || spec.model.trim().is_empty() {
            return Err(ServiceError::NoModelConfigured);
        }
        let provider = ProviderId::new(spec.provider.clone())?;
        let model_id = ModelId::new(spec.model.clone())?;
        let reference = ModelRef::new(provider.clone(), model_id);
        // One path for every provider: the endpoint is the one its own entry
        // named, and the profile carries the credential header the schema
        // implies. There is no branch for a vendor this build has heard of,
        // because knowing the vendor is not what makes the request work: the
        // wire is.
        let profile = profile(spec, provider, key)?;
        build_with_profile(
            spec.schema,
            reference,
            profile,
            capabilities.clone(),
            transport(&spec.http)?,
        )
    }
}

/// The transport every adapter of this host sends through.
///
/// It is built once, from the typed policy, and handed to the adapter as the
/// [`HttpTransport`] port: a later transport (one that records for
/// OpenTelemetry, or a host's own) is composed here and the adapters do not
/// change. There is one HTTP client in this process, and this is where it is
/// made.
fn transport(policy: &ProviderHttpConfig) -> Result<Arc<dyn HttpTransport>, ServiceError> {
    let client = HttpClient::with_policy(TransportPolicy {
        max_retries: policy.connect_max_retries,
        base: Duration::from_millis(500),
        max: Duration::from_secs(8),
        connect_timeout: Duration::from_millis(policy.connect_timeout_ms),
        request_timeout: Some(Duration::from_millis(policy.request_timeout_ms)),
        stream_idle_timeout: Some(Duration::from_millis(policy.stream_idle_timeout_ms)),
    })?;
    Ok(Arc::new(client))
}

/// The AWS credentials a lookup resolves.
///
/// Norte never reads them: resolving a credential is the host's job, and this
/// is where this host does it, from the environment the process runs in. The
/// temporary-credential token is passed when it is set, because a session
/// credential is useless without it.
fn aws_credentials(
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Result<AwsCredentials, ServiceError> {
    let read = |name: &str| {
        lookup(name).ok_or_else(|| {
            ServiceError::Config(ConfigError::Secret {
                provider: "bedrock".to_owned(),
                message: format!("{name} is not set"),
            })
        })
    };
    let credentials =
        AwsCredentials::new(read("AWS_ACCESS_KEY_ID")?, read("AWS_SECRET_ACCESS_KEY")?);
    Ok(match lookup("AWS_SESSION_TOKEN") {
        Some(token) => credentials.with_session_token(token),
        None => credentials,
    })
}

/// The AWS region a Bedrock endpoint names, such as the `us-east-1` of
/// `https://bedrock-runtime.us-east-1.amazonaws.com`.
///
/// It is read from the endpoint the catalogue already carries rather than from
/// the environment: the URL is where the request goes, so it is the one that
/// says which region signs it. A gateway that serves Bedrock under its own name
/// has no region in its URL, and says so rather than signing for the wrong one.
fn aws_region(endpoint: &str) -> Result<String, ServiceError> {
    let host = endpoint
        .split("//")
        .nth(1)
        .and_then(|rest| rest.split('/').next())
        .unwrap_or_default();
    let region = host
        .split('.')
        .find(|label| {
            label.len() > 2
                && label.starts_with(|c: char| c.is_ascii_lowercase())
                && label.contains('-')
                && label
                    .rsplit('-')
                    .next()
                    .is_some_and(|tail| tail.chars().all(|c| c.is_ascii_digit()))
        })
        .ok_or_else(|| {
            ServiceError::Config(ConfigError::Invalid {
                path: "provider.endpoint".to_owned(),
                message: format!(
                    "`{endpoint}` names no AWS region; a Bedrock endpoint is \
                     `https://bedrock-runtime.<region>.amazonaws.com`"
                ),
            })
        })?;
    Ok(region.to_owned())
}

/// Adds the headers a spec carries to a vendor profile.
fn with_headers(profile: VendorProfile, headers: &BTreeMap<String, String>) -> VendorProfile {
    let mut profile = profile;
    for (name, value) in headers {
        profile = profile.with_header(name.clone(), value.clone());
    }
    profile
}

/// Builds the vendor profile for a catalogue entry: wire family, base URL and
/// the credential header the wire expects.
///
/// The header follows from the schema, which is what a vendor that speaks its
/// own shape expects; a wire that named one of its own overrides it, because a
/// gateway may serve another vendor's body over its own credential. The wire is
/// the only place that may say so: the configuration cannot, and a value it
/// could set would only make the request wrong.
fn profile(
    spec: &ModelSpec,
    provider: ProviderId,
    key: String,
) -> Result<VendorProfile, ServiceError> {
    let schema = spec.schema;
    let mut profile = VendorProfile::new(
        provider,
        WireFamily::new(norte_code_protocol::catalog::map::WireSchemaExt::family(
            schema,
        ))?,
        &spec.endpoint,
    )?;
    profile.quirks.clone_from(&spec.quirks);
    let profile = match spec.auth.unwrap_or_else(|| AuthKind::for_schema(schema)) {
        AuthKind::Bearer => profile.with_auth(AuthScheme::bearer(key)),
        AuthKind::XApiKey => profile.with_auth(AuthScheme::header("x-api-key", key)),
        AuthKind::XGoogApiKey => profile.with_auth(AuthScheme::header("x-goog-api-key", key)),
        // The signature covers the whole request, so it is the profile's
        // scheme, not a header: the host resolves the credentials and Norte
        // signs. A Bedrock endpoint reached with a plain key is a gateway's
        // `Bearer`, which the wire names explicitly.
        AuthKind::AwsSigV4 => {
            let credentials = aws_credentials(&|name| std::env::var(name).ok())?;
            let region = aws_region(&spec.endpoint)?;
            profile.with_auth(AuthScheme::AwsSigV4(AwsSigV4::new(
                credentials,
                AwsSigningConfig::new(region, "bedrock"),
            )))
        }
        AuthKind::Disabled => profile,
    };
    let profile = if schema == WireSchema::Anthropic {
        profile.with_header("anthropic-version", "2023-06-01")
    } else {
        profile
    };
    Ok(with_headers(profile, &spec.headers))
}

/// Builds the adapter that speaks `schema` over `profile`, sending through
/// `transport`.
fn build_with_profile(
    schema: WireSchema,
    reference: ModelRef,
    profile: VendorProfile,
    capabilities: Capabilities,
    transport: Arc<dyn HttpTransport>,
) -> Result<Arc<dyn Model>, ServiceError> {
    use norte::http::WireAdapter as _;
    Ok(match schema {
        WireSchema::OpenAI => {
            Arc::new(OpenAiChat::new(reference, profile, capabilities)?.with_transport(transport))
        }
        WireSchema::Anthropic => Arc::new(
            AnthropicMessages::new(reference, profile, capabilities)?.with_transport(transport),
        ),
        WireSchema::Google => Arc::new(
            GeminiGenerate::new(reference, profile, capabilities)?.with_transport(transport),
        ),
        WireSchema::Responses => Arc::new(
            OpenAiResponses::new(reference, profile, capabilities)?.with_transport(transport),
        ),
        WireSchema::Bedrock => Arc::new(
            norte::bedrock::BedrockConverse::new(reference, profile, capabilities)?
                .with_transport(transport),
        ),
    })
}

#[cfg(test)]
#[path = "../tests/unit/provider.rs"]
mod tests;
