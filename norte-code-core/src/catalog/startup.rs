//! The startup catalogue policy and private-safe JSON reader.
use super::{Catalog, CatalogError, schema::read_limited};

impl Catalog {
    /// Builds the host's initial catalogue without any file or network writes.
    /// Missing files use the same bundled documents the host installs; an empty
    /// catalogue allows a host whose providers are supplied later by plugins.
    ///
    /// # Errors
    ///
    /// Existing unreadable, malformed and inconsistent catalogues are reported.
    pub fn for_startup(
        providers: &std::path::Path,
        models: &std::path::Path,
    ) -> Result<Self, CatalogError> {
        fn read<T: serde::de::DeserializeOwned + norte_code_wire::document::JsonSchema>(
            path: &std::path::Path,
            bundled: &str,
        ) -> Result<T, CatalogError> {
            match read_limited(path) {
                Ok(bytes) => parse(path, &bytes),
                Err(CatalogError::Read { source, .. })
                    if source.kind() == std::io::ErrorKind::NotFound =>
                {
                    parse(path, bundled.as_bytes())
                }
                Err(other) => Err(other),
            }
        }
        let providers = read(providers, super::source::DEFAULT_PROVIDERS)?;
        let models = read(models, super::source::DEFAULT_MODELS)?;
        match Self::new(providers, models) {
            Err(CatalogError::NoProviders { .. } | CatalogError::NoModels { .. }) => {
                Ok(Self::default())
            }
            result => result,
        }
    }
}

/// Parses one of the two files, naming it in the error.
pub(super) fn parse<T: serde::de::DeserializeOwned + norte_code_wire::document::JsonSchema>(
    path: &std::path::Path,
    bytes: &[u8],
) -> Result<T, CatalogError> {
    let mut decoder = serde_json::Deserializer::from_slice(bytes);
    let model =
        serde_path_to_error::deserialize(&mut decoder).map_err(|error| CatalogError::Parse {
            path: path.to_path_buf(),
            field: norte_code_wire::document::field_path::<T>(error.path()),
            line: error.inner().line(),
            column: error.inner().column(),
        })?;
    decoder.end().map_err(|source| CatalogError::Parse {
        path: path.to_path_buf(),
        field: "document end".to_owned(),
        line: source.line(),
        column: source.column(),
    })?;
    Ok(model)
}
