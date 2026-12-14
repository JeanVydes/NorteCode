/// A canonical `cost_updated` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalCostUpdated {
    /// The `total_usd` value.
    pub total_usd: f64,
    /// The `requests` value.
    pub requests: u64,
}

/// A canonical `cost_not_reported` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalCostNotReported {
    /// The `requests` value.
    pub requests: u64,
}

/// A canonical `plugin_list` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalPluginList {
    /// The `plugins` value.
    pub plugins: Vec<crate::PluginInfo>,
}

/// The canonical payload is the public command-result contract, not a second schema.
pub type CanonicalPluginCommandCompleted = crate::PluginCommandCompleted;

/// A canonical `plugin_changed` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalPluginChanged {
    /// The `operation` value.
    pub operation: crate::PluginChangeOperation,
    /// The `name` value.
    pub name: String,
}

/// A canonical `plugin_progress` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalPluginProgress {
    /// The `operation` value.
    pub operation: crate::PluginProgressOperation,
    /// The `step` value.
    pub step: u64,
    /// The `total` value.
    pub total: u64,
    /// The `stage` value.
    pub stage: String,
}

/// A canonical `service_data` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalServiceData<T> {
    /// The `data` value.
    pub data: T,
}
