//! The catalogue loader: the files, their bounds, and the error a bad one names.

use std::collections::BTreeMap;
use std::path::PathBuf;

use norte::http::{Quirk, Quirks};

use norte_code_wire::catalog::{
    MAX_CATALOG_BYTES, MAX_CONTEXT, MAX_OUTPUT, Model, ModelEntry, Models, Provider, Providers,
    WireSchema,
};

use super::map::WireSchemaExt;

/// Which catalogue file a write error concerns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatalogFile {
    /// `providers.json`.
    Providers,
    /// `models.json`.
    Models,
}

/// Why a wire endpoint cannot be used as an HTTP base URL.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireEndpointError {
    /// The value cannot be parsed as a URL.
    InvalidUrl,
    /// Only HTTP and HTTPS endpoints are supported.
    UnsupportedScheme,
    /// The URL has no host.
    MissingHost,
    /// Credentials must be configured through Norte Code's key handling.
    EmbeddedCredentials,
}

impl std::fmt::Display for WireEndpointError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::InvalidUrl => "not a valid URL",
            Self::UnsupportedScheme => "must use HTTP or HTTPS",
            Self::MissingHost => "must name a host",
            Self::EmbeddedCredentials => "must not contain embedded credentials",
        })
    }
}

impl std::fmt::Display for CatalogFile {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Providers => formatter.write_str("providers"),
            Self::Models => formatter.write_str("models"),
        }
    }
}

/// A failure while reading the catalogue.
#[derive(Debug, thiserror::Error)]
pub enum CatalogError {
    /// A file is larger than this build accepts.
    #[error("{path} is {size} bytes, over the {max}-byte cap")]
    TooLarge {
        /// The file.
        path: PathBuf,
        /// The size found.
        size: usize,
        /// The cap.
        max: usize,
    },
    /// Neither `XDG_CONFIG_HOME` nor `HOME` is set, so there is nowhere to look.
    #[error(transparent)]
    NoDirectory(#[from] super::source::CatalogLocationError),
    /// A file could not be read.
    #[error("could not read {path}: {source}")]
    Read {
        /// The path.
        path: PathBuf,
        /// The underlying error.
        source: std::io::Error,
    },
    /// A file could not be written.
    #[error("could not write {path}: {source}")]
    Write {
        /// The path.
        path: PathBuf,
        /// The underlying error.
        source: std::io::Error,
    },
    /// A file is not valid JSON, or does not match the shape.
    #[error("{path} is not a valid catalogue: {source}")]
    Parse {
        /// The path.
        path: PathBuf,
        /// The underlying error.
        source: serde_json::Error,
    },
    /// No providers are configured.
    #[error(
        "{path} defines no providers; Norte Code needs one with a wire before it can talk to a model"
    )]
    NoProviders {
        /// The path.
        path: PathBuf,
    },
    /// No models are configured.
    #[error(
        "{path} defines no models; Norte Code needs one to open a session on (add an entry, or write the file with a plugin)"
    )]
    NoModels {
        /// The path.
        path: PathBuf,
    },
    /// A model names a provider that is not configured.
    #[error("the model `{model}` names the provider `{provider}`, which {path} does not define")]
    UnknownProvider {
        /// The model.
        model: String,
        /// The provider it names.
        provider: String,
        /// The providers file.
        path: PathBuf,
    },
    /// A model identity occurs more than once.
    #[error("the catalogue defines model `{key}` more than once")]
    DuplicateModel {
        /// The provider/model display key.
        key: String,
    },
    /// A provider lists the same wire schema more than once.
    #[error("provider `{provider}` defines the `{schema}` wire more than once")]
    DuplicateWire {
        /// The provider id.
        provider: String,
        /// The duplicate schema name.
        schema: String,
    },
    /// A declaration names a quirk the selected wire cannot apply.
    #[error("{entry} declares quirk {quirk:?}, which does not apply to the {wire} wire")]
    UnsupportedQuirk {
        /// The provider or model that declared the quirk.
        entry: String,
        /// The selected wire.
        wire: WireSchema,
        /// The quirk that has no implementation on the wire.
        quirk: Quirk,
    },
    /// A model declares quirks for a wire its provider does not serve.
    #[error("model {model} declares quirks for the {wire} wire, which its provider does not serve")]
    MissingQuirkWire {
        /// The provider and model identity.
        model: String,
        /// The wire named in the model declaration.
        wire: WireSchema,
    },
    /// The wire and the model declare the same quirk variant for one wire.
    #[error(
        "{entry} repeats a quirk variant the provider already declares for the {wire} wire; \
         a set cannot hold both, so the conflict is refused instead of resolved by order"
    )]
    ConflictingQuirk {
        /// The provider and model identity.
        entry: String,
        /// The wire both declarations are for.
        wire: WireSchema,
    },
    /// A provider wire endpoint is not a safe HTTP base URL.
    #[error("provider `{provider}` has an invalid API endpoint `{api}`: {reason}")]
    InvalidWireEndpoint {
        /// The provider id.
        provider: String,
        /// The configured endpoint.
        api: String,
        /// Why the endpoint is invalid.
        reason: WireEndpointError,
    },
    /// A provider id is empty or malformed.
    #[error("invalid provider id `{id}` in the catalogue")]
    InvalidProviderId {
        /// The invalid provider id.
        id: String,
    },
    /// A model id is empty or has surrounding whitespace.
    #[error("invalid model id `{id}` in the catalogue")]
    InvalidModelId {
        /// The invalid value.
        id: String,
    },
    /// A catalogue shape could not be serialized before writing.
    #[error("could not serialize {file} catalogue: {source}")]
    Serialize {
        /// The file being serialized.
        file: CatalogFile,
        /// The serialization error.
        source: serde_json::Error,
    },
    /// A model is served by a provider with no wire of the requested schema.
    #[error(
        "the provider `{provider}` serves no `{wanted}` wire; it offers {offered}. Name one with --wire"
    )]
    NoSuchWire {
        /// The provider.
        provider: String,
        /// The schema that was wanted.
        wanted: String,
        /// The schemas it does offer, as a list.
        offered: String,
    },
}

/// The catalogue: the providers and the models, read from their two files.
///
/// It is built from bytes and holds no path and no way to refresh itself. What
/// it is read from, when it is re-read and what to do when it is missing are
/// the caller's questions, and keeping them out is what lets a plugin build the
/// same type in memory from an endpoint of its own.
#[derive(Clone, Debug, Default)]
pub struct Catalog {
    providers: BTreeMap<String, Provider>,
    /// Every model, in the order the file listed them.
    models: Vec<Model>,
    /// Provider/model identity to its place in `models`.
    index: BTreeMap<String, BTreeMap<String, usize>>,
    warnings: Vec<String>,
}

impl Catalog {
    /// The providers, keyed by id.
    #[must_use]
    pub fn provider_entries(&self) -> &BTreeMap<String, Provider> {
        &self.providers
    }

    /// Every model, in file order.
    #[must_use]
    pub fn model_entries(&self) -> &[Model] {
        &self.models
    }

    /// Warnings for catalogue limits that were ignored during construction.
    #[must_use]
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// Reads the two files a person owns.
    ///
    /// # Errors
    ///
    /// Returns [`CatalogError`] when either file is unreadable, too large, not
    /// valid JSON, or carries nothing: a catalogue with no providers or no
    /// models cannot open a session, and failing here says which file to write
    /// rather than failing later on the first message.
    pub fn load(
        providers: &std::path::Path,
        models: &std::path::Path,
    ) -> Result<Self, CatalogError> {
        let provider_bytes = read_limited(providers)?;
        let model_bytes = read_limited(models)?;
        let listed: Providers = parse(providers, &provider_bytes)?;
        let entries: Models = parse(models, &model_bytes)?;
        // The file that is empty is named here, because this is the error a
        // person meets on a first run and the path is what tells them where to
        // write. `new` has no file to name: it builds a catalogue in memory.
        if listed.providers.is_empty() {
            return Err(CatalogError::NoProviders {
                path: providers.to_path_buf(),
            });
        }
        if entries.models.is_empty() {
            return Err(CatalogError::NoModels {
                path: models.to_path_buf(),
            });
        }
        Self::new(listed, entries)
    }

    /// Builds a catalogue in memory, for a plugin that read the data itself.
    ///
    /// # Errors
    ///
    /// Returns [`CatalogError`] for the same reasons [`Catalog::load`] does,
    /// except that nothing was read from disk: the two shapes must still name
    /// providers that exist and carry at least one of each.
    pub fn new(providers: Providers, models: Models) -> Result<Self, CatalogError> {
        let source = PathBuf::from("the catalogue");
        if providers.providers.is_empty() {
            return Err(CatalogError::NoProviders { path: source });
        }
        if models.models.is_empty() {
            return Err(CatalogError::NoModels { path: source });
        }
        let mut catalog = Self {
            providers: providers.providers,
            models: models.models,
            index: BTreeMap::new(),
            warnings: Vec::new(),
        };
        catalog.normalize()?;
        catalog.warnings = catalog.validate();
        Ok(catalog)
    }

    /// Adds the providers and models a plugin offered.
    ///
    /// What is added lives for this run: the files a person owns are not
    /// written and do not have to be. A provider the files already carry is
    /// left as it is — the file is what the person chose — and so is a model
    /// whose key is taken.
    ///
    /// What was left out is returned, and it says why: a model that silently
    /// did not arrive is a model somebody will look for in the list and not
    /// find.
    pub fn extend(
        &mut self,
        providers: std::collections::BTreeMap<String, Provider>,
        models: Vec<Model>,
    ) -> Vec<String> {
        let mut skipped = Vec::new();
        for (id, provider) in providers {
            if let Err(error) = validate_provider(&id, &provider) {
                skipped.push(error.to_string());
                continue;
            }
            if self.providers.contains_key(&id) {
                skipped.push(format!("provider {id}: the catalogue already carries one"));
                continue;
            }
            self.providers.insert(id, provider);
        }
        for mut model in models {
            if model.id.trim().is_empty() || model.id.trim() != model.id {
                skipped.push(format!("model `{}`: invalid model id", model.id));
                continue;
            }
            if model.provider_id.trim().is_empty() || model.provider_id.trim() != model.provider_id
            {
                skipped.push(format!(
                    "model `{}`: invalid provider id `{}`",
                    model.id, model.provider_id
                ));
                continue;
            }
            let Some(provider) = self.providers.get(&model.provider_id) else {
                skipped.push(format!(
                    "model {}: no provider named `{}`",
                    model.id, model.provider_id
                ));
                continue;
            };
            if let Err(error) = validate_model_quirks(&model, provider) {
                skipped.push(error.to_string());
                continue;
            }
            let key = model.key();
            if self
                .index
                .get(&model.provider_id)
                .is_some_and(|models| models.contains_key(&model.id))
            {
                skipped.push(format!("model {key}: the catalogue already carries one"));
                continue;
            }
            if model.name.trim().is_empty() {
                model.name.clone_from(&model.id);
            }
            if model.canonical_slug.trim().is_empty() {
                model.canonical_slug.clone_from(&key);
            }
            self.index
                .entry(model.provider_id.clone())
                .or_default()
                .insert(model.id.clone(), self.models.len());
            self.models.push(model);
        }
        let warnings = self.validate();
        self.warnings.extend(warnings);
        skipped
    }

    /// Fills in the names a file left empty and indexes the models.
    fn normalize(&mut self) -> Result<(), CatalogError> {
        for (id, provider) in &mut self.providers {
            validate_provider(id, provider)?;
            if provider.name.trim().is_empty() {
                provider.name.clone_from(id);
            }
        }
        self.index.clear();
        for (position, model) in self.models.iter_mut().enumerate() {
            if model.id.trim().is_empty() || model.id.trim() != model.id {
                return Err(CatalogError::InvalidModelId {
                    id: model.id.clone(),
                });
            }
            if model.provider_id.trim().is_empty() || model.provider_id.trim() != model.provider_id
            {
                return Err(CatalogError::InvalidProviderId {
                    id: model.provider_id.clone(),
                });
            }
            let provider = self.providers.get(&model.provider_id).ok_or_else(|| {
                CatalogError::UnknownProvider {
                    model: model.id.clone(),
                    provider: model.provider_id.clone(),
                    path: PathBuf::from("providers.json"),
                }
            })?;
            validate_model_quirks(model, provider)?;
            if model.name.trim().is_empty() {
                model.name.clone_from(&model.id);
            }
            if model.canonical_slug.trim().is_empty() {
                model.canonical_slug = model.key();
            }
            if self
                .index
                .entry(model.provider_id.clone())
                .or_default()
                .insert(model.id.clone(), position)
                .is_some()
            {
                return Err(CatalogError::DuplicateModel { key: model.key() });
            }
        }
        Ok(())
    }

    /// Checks the numbers and drops implausible ones, returning what changed.
    ///
    /// A missing context window makes compaction refuse for that model instead
    /// of guessing. Zero is the catalogue's way of saying "not applicable" for
    /// image, audio and embedding models, so it is cleared silently; only a
    /// genuinely absurd number is worth a warning.
    pub fn validate(&mut self) -> Vec<String> {
        let mut warnings = Vec::new();
        for model in &mut self.models {
            if let Some(context) = model.limit.context {
                if context == 0 {
                    model.limit.context = None;
                } else if context > MAX_CONTEXT {
                    warnings.push(format!(
                        "{}: ignoring an implausible context window of {context}",
                        model.key()
                    ));
                    model.limit.context = None;
                }
            }
            if let Some(output) = model.limit.output {
                if output == 0 {
                    model.limit.output = None;
                } else if output > MAX_OUTPUT {
                    warnings.push(format!(
                        "{}: ignoring an implausible output limit of {output}",
                        model.key()
                    ));
                    model.limit.output = None;
                }
            }
        }
        warnings
    }

    /// Every model, with the provider that serves it.
    pub fn models(&self) -> impl Iterator<Item = ModelEntry<'_>> {
        self.models.iter().filter_map(|model| {
            self.providers
                .get(&model.provider_id)
                .map(|provider| ModelEntry { provider, model })
        })
    }

    /// One model, by provider id and model id.
    #[must_use]
    pub fn find(&self, provider: &str, model: &str) -> Option<&Model> {
        self.index
            .get(provider)
            .and_then(|models| models.get(model))
            .and_then(|position| self.models.get(*position))
    }

    /// Every model a provider serves, in file order.
    pub fn models_of(&self, provider: &str) -> impl Iterator<Item = &Model> {
        self.models
            .iter()
            .filter(move |model| model.provider_id == provider)
    }

    /// The models whose id is exactly this, from any provider.
    ///
    /// Two providers may serve the same id, and an id alone does not say which
    /// is meant: the caller that has only a name gets every candidate and is
    /// the one that knows whether a choice is needed.
    #[must_use]
    pub fn find_by_id(&self, model: &str) -> Vec<&Model> {
        self.models
            .iter()
            .filter(|entry| entry.id == model)
            .collect()
    }

    /// One provider, by id.
    #[must_use]
    pub fn provider(&self, provider: &str) -> Option<&Provider> {
        self.providers.get(provider)
    }

    /// Every provider, by id.
    #[must_use]
    pub fn providers(&self) -> &BTreeMap<String, Provider> {
        &self.providers
    }

    /// Every model, in file order.
    #[must_use]
    pub fn all_models(&self) -> &[Model] {
        &self.models
    }

    /// How many models the catalogue carries.
    #[must_use]
    pub fn model_count(&self) -> usize {
        self.models.len()
    }
}

fn validate_model_quirks(model: &Model, provider: &Provider) -> Result<(), CatalogError> {
    for (&schema, quirks) in &model.quirks {
        if provider.wire(schema).is_none() {
            return Err(CatalogError::MissingQuirkWire {
                model: model.key(),
                wire: schema,
            });
        }
        validate_quirks(schema, quirks, || format!("model {}", model.key()))?;
    }
    Ok(())
}

fn validate_quirks(
    wire: WireSchema,
    quirks: &Quirks,
    entry: impl FnOnce() -> String,
) -> Result<(), CatalogError> {
    if let Some(quirk) = quirks.iter().find(|quirk| !wire.supports_quirk(quirk)) {
        return Err(CatalogError::UnsupportedQuirk {
            entry: entry(),
            wire,
            quirk: quirk.clone(),
        });
    }
    Ok(())
}

fn validate_provider(id: &str, provider: &Provider) -> Result<(), CatalogError> {
    if id.trim().is_empty() || id.trim() != id {
        return Err(CatalogError::InvalidProviderId { id: id.to_owned() });
    }
    let mut schemas = Vec::new();
    for wire in &provider.wires {
        if schemas.contains(&wire.schema) {
            return Err(CatalogError::DuplicateWire {
                provider: id.to_owned(),
                schema: wire.schema.label().to_owned(),
            });
        }
        schemas.push(wire.schema);
        validate_quirks(wire.schema, &wire.quirks, || format!("provider {id}"))?;
        let url = url::Url::parse(&wire.api).map_err(|_| CatalogError::InvalidWireEndpoint {
            provider: id.to_owned(),
            api: wire.api.clone(),
            reason: WireEndpointError::InvalidUrl,
        })?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(CatalogError::InvalidWireEndpoint {
                provider: id.to_owned(),
                api: wire.api.clone(),
                reason: WireEndpointError::UnsupportedScheme,
            });
        }
        if url.host_str().is_none() {
            return Err(CatalogError::InvalidWireEndpoint {
                provider: id.to_owned(),
                api: wire.api.clone(),
                reason: WireEndpointError::MissingHost,
            });
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(CatalogError::InvalidWireEndpoint {
                provider: id.to_owned(),
                api: wire.api.clone(),
                reason: WireEndpointError::EmbeddedCredentials,
            });
        }
    }
    Ok(())
}

/// Reads the two catalogue files from where they belong.
///
/// It is the one place the paths and the reading meet, so the host and the
/// service cannot disagree about which file is which: both call this. A file
/// that is missing is an error naming it: the host writes the two files when
/// they are not there, and a service that reloads a catalogue somebody deleted
/// keeps the one it has.
///
/// # Errors
///
/// Returns [`CatalogError`] when the configuration directory cannot be located,
/// when either file is missing, unreadable or malformed, or when either
/// carries nothing.
pub fn load_catalog_files() -> Result<Catalog, CatalogError> {
    let providers = super::source::providers_path()?;
    let models = super::source::models_path()?;
    Catalog::load(&providers, &models)
}

/// Reads the two files as they are, for an edit that writes them back.
///
/// Unlike [`Catalog::load`] an empty file is not an error: a person adding the
/// first provider has to start from something.
///
/// # Errors
///
/// Returns [`CatalogError`] when a file is unreadable, too large or malformed.
pub fn load_catalog_raw() -> Result<(Providers, Models), CatalogError> {
    let providers_path = super::source::providers_path()?;
    let models_path = super::source::models_path()?;
    let providers: Providers = match read_limited(&providers_path) {
        Ok(bytes) => parse(&providers_path, &bytes)?,
        Err(CatalogError::Read { .. }) => Providers::default(),
        Err(error) => return Err(error),
    };
    let models: Models = match read_limited(&models_path) {
        Ok(bytes) => parse(&models_path, &bytes)?,
        Err(CatalogError::Read { .. }) => Models::default(),
        Err(error) => return Err(error),
    };
    Ok((providers, models))
}

/// Writes the two catalogue files back, after an edit made through the host.
///
/// Each file is written to a unique temporary file, synced and then renamed
/// into place. A directory that does not exist is created.
///
/// # Errors
///
/// Returns [`CatalogError::Write`] when either file cannot be written.
pub fn save_catalog_files(providers: &Providers, models: &Models) -> Result<(), CatalogError> {
    use std::io::Write as _;

    fn write_atomic(path: &std::path::Path, body: &str) -> Result<(), CatalogError> {
        use std::ffi::OsString;
        use std::fs::OpenOptions;

        let parent = path.parent().unwrap_or_else(|| std::path::Path::new("."));
        std::fs::create_dir_all(parent).map_err(|source| CatalogError::Write {
            path: parent.to_path_buf(),
            source,
        })?;
        let mut filename = path
            .file_name()
            .map_or_else(|| OsString::from("catalog"), std::ffi::OsStr::to_os_string);
        filename.push(".");
        filename.push(uuid::Uuid::new_v4().simple().to_string());
        filename.push(".tmp");
        let temp = parent.join(filename);
        let write_result = (|| {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp)?;
            file.write_all(body.as_bytes())?;
            file.sync_all()
        })();
        if let Err(source) = write_result {
            let _ = std::fs::remove_file(&temp);
            return Err(CatalogError::Write { path: temp, source });
        }
        if let Err(source) = std::fs::rename(&temp, path) {
            let _ = std::fs::remove_file(&temp);
            return Err(CatalogError::Write {
                path: path.to_path_buf(),
                source,
            });
        }
        Ok(())
    }

    let providers_path = super::source::providers_path()?;
    let models_path = super::source::models_path()?;

    let providers_body =
        serde_json::to_string_pretty(providers).map_err(|source| CatalogError::Serialize {
            file: CatalogFile::Providers,
            source,
        })?;
    let models_body =
        serde_json::to_string_pretty(models).map_err(|source| CatalogError::Serialize {
            file: CatalogFile::Models,
            source,
        })?;
    write_atomic(&providers_path, &providers_body)?;
    write_atomic(&models_path, &models_body)
}

/// Reads a file with a hard size cap, so a pathological file cannot be read
/// into memory before it is rejected.
fn read_limited(path: &std::path::Path) -> Result<Vec<u8>, CatalogError> {
    let metadata = std::fs::metadata(path).map_err(|source| CatalogError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    if metadata.len() > MAX_CATALOG_BYTES as u64 {
        return Err(CatalogError::TooLarge {
            path: path.to_path_buf(),
            size: usize::try_from(metadata.len()).unwrap_or(usize::MAX),
            max: MAX_CATALOG_BYTES,
        });
    }
    let bytes = std::fs::read(path).map_err(|source| CatalogError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    if bytes.len() > MAX_CATALOG_BYTES {
        return Err(CatalogError::TooLarge {
            path: path.to_path_buf(),
            size: bytes.len(),
            max: MAX_CATALOG_BYTES,
        });
    }
    Ok(bytes)
}

/// Parses one of the two files, naming it in the error.
fn parse<T: serde::de::DeserializeOwned>(
    path: &std::path::Path,
    bytes: &[u8],
) -> Result<T, CatalogError> {
    serde_json::from_slice(bytes).map_err(|source| CatalogError::Parse {
        path: path.to_path_buf(),
        source,
    })
}

#[cfg(test)]
#[path = "../../tests/unit/catalog/schema.rs"]
mod tests;
