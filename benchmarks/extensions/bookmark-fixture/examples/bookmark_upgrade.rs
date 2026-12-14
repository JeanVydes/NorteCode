//! Reinstall-only fixture: version migration is performed by the plugin, never the host.
use norte_code_plugin_api::{
    ActionContribution, CommandArgument, CommandName, CommandSpec, ExtensionError,
    PluginCapability, PluginId, PluginManifest, SessionAction, SessionExtension, SessionOperations,
    StateSnapshot, StateValue,
};
use std::sync::Arc;

struct V2;
struct Bookmark {
    sequence: u64,
    item: String,
}
const FUTURE: &[u8] = b"future-format:preserve-me";
fn read_v1(raw: &[u8]) -> Result<Bookmark, ExtensionError> {
    let (sequence, item) = raw
        .split_first_chunk::<8>()
        .ok_or(ExtensionError::Invalid)?;
    let item = std::str::from_utf8(item).map_err(|_| ExtensionError::Invalid)?;
    if item.is_empty() {
        return Err(ExtensionError::Invalid);
    }
    Ok(Bookmark {
        sequence: u64::from_be_bytes(*sequence),
        item: item.to_owned(),
    })
}
fn v2_report(s: &StateSnapshot) -> Result<String, ExtensionError> {
    let value = s.value.as_ref().ok_or(ExtensionError::Invalid)?;
    if value.schema() != 2 {
        return Err(ExtensionError::Invalid);
    }
    let raw = value
        .bytes()
        .strip_prefix(b"BKM2:")
        .ok_or(ExtensionError::Invalid)?;
    let (id, seq) = raw.split_last_chunk::<8>().ok_or(ExtensionError::Invalid)?;
    let parsed = Bookmark {
        item: std::str::from_utf8(id)
            .map_err(|_| ExtensionError::Invalid)?
            .to_owned(),
        sequence: u64::from_le_bytes(*seq),
    };
    if parsed.item.is_empty() {
        return Err(ExtensionError::Invalid);
    }
    Ok(format!(
        "v2 revision={} sequence={} item={}",
        s.revision, parsed.sequence, parsed.item
    ))
}
#[async_trait::async_trait]
impl SessionAction for V2 {
    async fn run(
        &self,
        args: &[String],
        ops: &dyn SessionOperations,
    ) -> Result<String, ExtensionError> {
        let [operation] = args else {
            return Err(ExtensionError::Invalid);
        };
        let old = ops.state().await?;
        let value = old.value.as_ref();
        if operation == "seed-future-control" && value.is_none() {
            let seeded = ops
                .compare_exchange(old.revision, StateValue::new(3, FUTURE.to_vec())?)
                .await?;
            return Ok(format!("seeded fixture revision={}", seeded.revision));
        }
        if operation == "inspect-future-control" {
            let value = value.ok_or(ExtensionError::Invalid)?;
            if value.schema() != 3 || value.bytes() != FUTURE {
                return Err(ExtensionError::Invalid);
            }
            return Ok(format!("future fixture intact revision={}", old.revision));
        }
        if !matches!(operation.as_str(), "get" | "upgrade") {
            return Err(ExtensionError::Invalid);
        }
        let value = value.ok_or(ExtensionError::Invalid)?;
        match value.schema() {
            2 => v2_report(&old),
            1 if operation == "upgrade" => {
                let parsed = read_v1(value.bytes())?;
                let mut bytes = b"BKM2:".to_vec();
                bytes.extend_from_slice(parsed.item.as_bytes());
                bytes.extend_from_slice(&parsed.sequence.to_le_bytes());
                let next = ops
                    .compare_exchange(old.revision, StateValue::new(2, bytes)?)
                    .await?;
                v2_report(&next)
            }
            1 => Ok(format!("upgrade required revision={}", old.revision)),
            _ if operation == "upgrade" => Err(ExtensionError::Invalid),
            other => Ok(format!(
                "unsupported schema={other} revision={}",
                old.revision
            )),
        }
    }
}
impl SessionExtension for V2 {
    fn manifest(&self) -> PluginManifest {
        let mut m = PluginManifest::new(PluginId::new("public-bookmark"));
        m.capabilities
            .extend([PluginCapability::ReadState, PluginCapability::WriteState]);
        m
    }
    fn actions(&self) -> Vec<ActionContribution> {
        let Ok(name) = CommandName::new("bookmark-upgrade") else {
            return Vec::new();
        };
        vec![ActionContribution {
            command: CommandSpec {
                name,
                description: "Upgrade a supported bookmark by CAS.".into(),
                arguments: vec![CommandArgument {
                    name: "operation".into(),
                    description: "Fixture action".into(),
                    required: true,
                    choices: [
                        "get",
                        "upgrade",
                        "seed-future-control",
                        "inspect-future-control",
                    ]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                }],
            },
            action: Arc::new(V2),
        }]
    }
}
norte_code_plugin_host::export_plugin!(norte_code_plugin_host::ExtensionPlugin::new(&V2));
