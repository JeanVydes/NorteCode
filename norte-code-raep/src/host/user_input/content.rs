//! Validate and resolve pasted and uploaded content before admission.
use super::{
    AcceptedContentPart, AcceptedPartKind, AcceptedSource, ArtifactError, AssetSourceKind, HashMap,
    HostError, NorteCodeRaepHost, validate_media_mime,
};
pub(super) struct ResolvedContent {
    pub(super) text: String,
    pub(super) attachments: Vec<norte_code_wire::Attachment>,
    pub(super) upload_ids: Vec<String>,
}

impl NorteCodeRaepHost {
    #[allow(clippy::too_many_lines)]
    pub(super) async fn resolve_input_content(
        &self,
        session_id: &str,
        owner: Option<&str>,
        prompt: Option<String>,
        content: Option<Vec<AcceptedContentPart>>,
        session_spec: Option<&norte_code_agent::ModelSpec>,
        supported: &[norte::Modality],
    ) -> Result<ResolvedContent, HostError> {
        let mut upload_ids = Vec::new();
        let (text, attachments) = match (prompt, content) {
            (Some(text), None) => (text, Vec::new()),
            (None, Some(parts)) => {
                let mut text = String::new();
                let mut attachments = Vec::new();
                let mut modality_counts = HashMap::<norte::Modality, u32>::new();
                for (part_index, part) in parts.into_iter().enumerate() {
                    if part.kind == AcceptedPartKind::Text {
                        text.push_str(part.text.as_deref().ok_or_else(|| {
                            HostError::InvalidFrame("text content part is missing text".to_owned())
                        })?);
                        continue;
                    }
                    let modality = part.kind;
                    if !supported.contains(&modality) {
                        return Err(HostError::InvalidFrame(format!(
                            "UNSUPPORTED_MODALITY: part {part_index} requires {modality:?}; supported: {supported:?}"
                        )));
                    }
                    let modality_count = modality_counts.entry(modality).or_default();
                    *modality_count = modality_count.saturating_add(1);
                    let modality_limits = session_spec
                        .as_ref()
                        .and_then(|spec| spec.capabilities.modalities().limits(modality));
                    if modality_limits
                        .and_then(norte::ModalityLimits::max_count)
                        .is_some_and(|max| *modality_count > max)
                    {
                        return Err(HostError::InvalidFrame(format!(
                            "UNSUPPORTED_MODALITY: too many {modality:?} parts"
                        )));
                    }
                    let mime = part.mime_type.clone().ok_or_else(|| {
                        HostError::InvalidFrame("media content requires mime_type".to_owned())
                    })?;
                    validate_media_mime(part.kind, &mime).map_err(HostError::InvalidFrame)?;
                    let mime_type = norte::MimeType::new(mime.clone())
                        .map_err(|error| HostError::InvalidFrame(error.to_string()))?;
                    if modality_limits.is_some_and(|limits| !limits.accepts_mime(&mime_type)) {
                        return Err(HostError::InvalidFrame(format!(
                            "UNSUPPORTED_MIME_TYPE: part {part_index} does not accept `{mime}`"
                        )));
                    }
                    let (source_kind, asset_id) = match part.source.as_ref() {
                        Some(AcceptedSource::Upload { upload_id }) => {
                            (AssetSourceKind::Upload, upload_id.as_str())
                        }
                        Some(AcceptedSource::Output { output_id }) => {
                            (AssetSourceKind::Output, output_id.as_str())
                        }
                        None => {
                            return Err(HostError::InvalidFrame("source is required".to_owned()));
                        }
                    };
                    let upload = self
                        .resolve_session_asset(
                            session_id,
                            asset_id,
                            owner,
                            source_kind == AssetSourceKind::Output,
                        )
                        .await?;
                    if modality_limits
                        .and_then(norte::ModalityLimits::max_bytes)
                        .is_some_and(|max| upload.bytes > max)
                    {
                        return Err(HostError::InvalidFrame(format!(
                            "MEDIA_TOO_LARGE: part {part_index} exceeds the {modality:?} byte limit"
                        )));
                    }
                    if upload.mime_type != mime {
                        return Err(HostError::InvalidFrame(format!(
                            "upload MIME type `{}` does not match content MIME type `{mime}`",
                            upload.mime_type
                        )));
                    }
                    let blob = upload.blob_id.parse().map_err(|_| {
                        HostError::Artifact(ArtifactError::InvalidId { what: "blob" })
                    })?;
                    let name = part
                        .name
                        .as_deref()
                        .or(part.alt.as_deref())
                        .or_else(|| {
                            upload
                                .details
                                .as_ref()
                                .and_then(|details| details.name.as_deref())
                        })
                        .unwrap_or(asset_id)
                        .to_owned();
                    if let Some(alt) = &part.alt {
                        text.push_str("\n[Media description: ");
                        text.push_str(alt);
                        text.push(']');
                    }
                    if source_kind == AssetSourceKind::Upload {
                        upload_ids.push(asset_id.to_owned());
                    }
                    attachments.push(norte_code_wire::Attachment {
                        path: String::new(),
                        blob: Some(blob),
                        mime,
                        name,
                        duration_ms: part.duration_ms,
                        transcript: part.transcript,
                    });
                }
                (text, attachments)
            }
            _ => {
                return Err(HostError::InvalidFrame(
                    "prompt or non-empty content is required".to_owned(),
                ));
            }
        };
        Ok(ResolvedContent {
            text,
            attachments,
            upload_ids,
        })
    }
}
