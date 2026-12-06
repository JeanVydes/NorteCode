//! Validation of portable session bundles.

use serde_json::Value;

use super::{HostError, PortableHistoryItem};

pub(crate) fn parse_portable_history(
    bytes: &[u8],
) -> Result<Vec<norte_code_agent::service::ImportedHistoryItem>, HostError> {
    let mut items = Vec::new();
    for line in bytes
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
    {
        let item: PortableHistoryItem = serde_json::from_slice(line)?;
        if item.rewound {
            return Err(HostError::InvalidFrame(
                "BUNDLE_UNSUPPORTED: rewound history cannot be restored by this host".to_owned(),
            ));
        }
        let content = match item.content {
            Value::String(content) => content,
            Value::Array(parts) => {
                let mut content = String::new();
                for part in parts {
                    if part.get("type").and_then(Value::as_str) != Some("text") {
                        return Err(HostError::InvalidFrame(
                            "BUNDLE_UNSUPPORTED: non-text history parts are not supported"
                                .to_owned(),
                        ));
                    }
                    let text = part.get("text").and_then(Value::as_str).ok_or_else(|| {
                        HostError::InvalidFrame(
                            "BUNDLE_INVALID: text content part has no text".to_owned(),
                        )
                    })?;
                    content.push_str(text);
                }
                content
            }
            _ => {
                return Err(HostError::InvalidFrame(
                    "BUNDLE_INVALID: history content must be text".to_owned(),
                ));
            }
        };
        items.push(norte_code_agent::service::ImportedHistoryItem {
            role: item.role,
            content,
            turn_id: item.turn_id,
            timestamp: item.timestamp,
            origin: item.origin.or(item.provenance),
        });
        if items.len() > 100_000 {
            return Err(HostError::InvalidFrame(
                "BUNDLE_INVALID: too many history items".to_owned(),
            ));
        }
    }
    Ok(items)
}
