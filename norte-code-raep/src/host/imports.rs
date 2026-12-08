//! Importing a portable bundle, as `impl NorteCodeRaepHost` blocks.

use crate::payloads::payload;
use serde_json::Value;

#[allow(clippy::wildcard_imports)]
#[allow(unused_imports)]
use super::*;
use payloads::{ImportAgentAvailability, ImportPreviewPayload, ImportSignatureStatus};

use super::NorteCodeRaepHost;

pub(super) fn purge_expired_imports(state: &mut super::stores::HostState) {
    let now = now_millis();
    let expired: Vec<_> = state
        .imports
        .iter()
        .filter(|(_, import)| import.expires_at <= now)
        .map(|(_, import)| import.path.clone())
        .collect();
    for path in expired {
        bundle_store::remove(&path);
    }
    state.imports.retain(|_, import| import.expires_at > now);
}

impl NorteCodeRaepHost {
    /// Validates a portable bundle and stores a one-hour import preview.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid/oversized bundle, unsupported history
    /// content, or a preview store failure.
    pub async fn preview_import_as(
        &self,
        bytes: &[u8],
        principal: &str,
    ) -> Result<Value, HostError> {
        if bytes.len() > self.config.max_export_bytes {
            return Err(HostError::InvalidFrame(
                "PAYLOAD_TOO_LARGE: import exceeds max_export_bytes".to_owned(),
            ));
        }
        let (manifest, files) = crate::bundle::read_bundle(bytes, self.config.max_export_bytes)
            .map_err(|error| HostError::InvalidFrame(format!("BUNDLE_INVALID: {error}")))?;
        if manifest.sessions.len() != 1
            || manifest.sessions[0].session_id != manifest.root_session_id
            || manifest.sessions[0].parent_session_id.is_some()
            || files.len() != 2
        {
            return Err(HostError::InvalidFrame(
                "BUNDLE_UNSUPPORTED: this host imports a single text-only root session".to_owned(),
            ));
        }
        let session = &manifest.sessions[0];
        let items = parse_portable_history(files.get(&session.history_file).ok_or_else(|| {
            HostError::InvalidFrame("BUNDLE_INVALID: history file is missing".to_owned())
        })?)?;
        let session_json_path = format!("sessions/{}/session.json", session.session_id);
        let session_json: Value =
            serde_json::from_slice(files.get(&session_json_path).ok_or_else(|| {
                HostError::InvalidFrame("BUNDLE_INVALID: session.json is missing".to_owned())
            })?)?;
        let title = session_json
            .get("title")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if title.as_ref().is_some_and(|title| title.len() > 512) {
            return Err(HostError::InvalidFrame(
                "BUNDLE_INVALID: session title exceeds 512 bytes".to_owned(),
            ));
        }
        let agent_id = session
            .agent
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                HostError::InvalidFrame("BUNDLE_INVALID: session agent id is missing".to_owned())
            })?;
        let version = session
            .agent
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let available = self.services.contains_key(agent_id)
            && (version.is_empty() || version == self.config.server_version);
        let expires_at = now_millis().saturating_add(60 * 60 * 1000);
        let import_id = format!("imp_{}", uuid::Uuid::new_v4().simple());
        let path = bundle_store::write_json(
            &self.config.replay_dir.join("imports"),
            &StoredImportPayload {
                manifest: manifest.clone(),
                usage_total: session.usage_total.clone(),
                history: items,
                title,
            },
        )?;
        {
            let mut state = self.state.lock().await;
            purge_expired_imports(&mut state);
            if state.imports.len() >= 4 {
                bundle_store::remove(&path);
                return Err(HostError::InvalidFrame(
                    "IMPORT_STORE_FULL: active preview limit reached".to_owned(),
                ));
            }
            state.imports.insert(
                import_id.clone(),
                StoredImport {
                    path,
                    owner: principal.to_owned(),
                    expires_at,
                },
            );
        }
        Ok(payload(ImportPreviewPayload {
            import_id: &import_id,
            bundle_version: &manifest.bundle_version,
            sessions: manifest.sessions.len(),
            signature: ImportSignatureStatus::Absent,
            agents: vec![ImportAgentAvailability {
                agent_id,
                version,
                available,
            }],
            warnings: [
                "Only plain-text user and assistant history is restored.",
                "Children, uploads, job output, generated outputs, and workspace data are not imported.",
            ],
            expires_at,
        }))
    }
}
