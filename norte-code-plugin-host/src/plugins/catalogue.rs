//! Merge catalogue entries offered by plugins.
use norte_code_wire::catalog::{Model, Provider};
use std::collections::BTreeMap;

/// What a plugin offers the catalogue.
///
/// The same two shapes `providers.json` and `models.json` carry, so a plugin
/// that has them as JSON deserializes them and hands them over: the format a
/// person writes is the format a plugin speaks.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Catalogue {
    /// The providers, by id.
    #[serde(default)]
    pub providers: BTreeMap<String, Provider>,
    /// The models, in the order the plugin listed them.
    #[serde(default)]
    pub models: Vec<Model>,
}

impl Catalogue {
    /// Keep the first declaration of each key, in load order.
    pub(crate) fn merge(offers: impl IntoIterator<Item = Catalogue>) -> Self {
        let mut catalogue = Self::default();
        let mut keys = std::collections::BTreeSet::new();
        for offered in offers {
            for (id, provider) in offered.providers {
                catalogue.providers.entry(id).or_insert(provider);
            }
            catalogue
                .models
                .extend(offered.models.into_iter().filter(|m| keys.insert(m.key())));
        }
        catalogue
    }
}
