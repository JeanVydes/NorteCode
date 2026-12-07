use serde::{Deserialize, Serialize};
/// A canonical `agent_catalog` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalAgentCatalog<T> {
    /// The `entries` value.
    pub entries: T,
}

/// The `entries` of a `skills` catalogue.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct SkillCatalogEntries {
    #[serde(default)]
    /// The `skills` value.
    pub skills: Vec<crate::SkillInfo>,
    #[serde(default)]
    /// The `warnings` value.
    pub warnings: Vec<String>,
}

/// A canonical `session_renamed` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalSessionRenamed {
    /// The `title` value.
    pub title: String,
}

/// A canonical `session_stats` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalSessionStats {
    /// The `input_tokens` value.
    pub input_tokens: u64,
    /// The `output_tokens` value.
    pub output_tokens: u64,
    /// The `cache_read_tokens` value.
    pub cache_read_tokens: u64,
    /// The `cache_write_tokens` value.
    pub cache_write_tokens: u64,
    /// The `cost_usd` value.
    pub cost_usd: f64,
    /// The `requests` value.
    pub requests: u64,
    /// The `context_used` value.
    pub context_used: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `context_window` value.
    pub context_window: Option<u64>,
}

/// A canonical `job_list` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalJobList {
    #[serde(default)]
    /// The `jobs` value.
    pub jobs: Vec<crate::JobInfo>,
}

/// The details of a canonical `catalog_updated` agent change.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct CatalogUpdatedDetails {
    /// The number of models in the catalogue.
    pub models: usize,
}

/// The details of a canonical `skills_updated` agent change.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct SkillsUpdatedDetails {
    /// The number of installed skills.
    pub skills: usize,
}

/// Provider and model entries in a canonical providers catalogue.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CatalogDetailPayload {
    /// Providers and their configuration origins.
    pub providers: Vec<crate::CatalogProviderInfo>,
    /// Models declared by those providers.
    pub models: Vec<crate::CatalogModelInfo>,
}
