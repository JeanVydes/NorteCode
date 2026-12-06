//! Gate every upload on the host and active model capabilities.

use super::error::AttachmentError;
use norte_code_wire::Modality;

use super::mime::MimeType;
use crate::ui_model::UiModel;

/// Verify that the active host and model can take this media type.
///
/// An unknown model is refused. A client must not guess what a model accepts.
pub(crate) fn validate(model: &UiModel, mime: &MimeType) -> Result<Modality, AttachmentError> {
    let kind = modality_of_mime(mime)?;
    if !model
        .server_info
        .as_ref()
        .is_some_and(|info| info.capabilities.iter().any(|name| name == "uploads"))
    {
        return Err(AttachmentError::UploadsUnavailable);
    }
    let Some(info) = model.active_model_info() else {
        return Err(AttachmentError::ModelUnknown);
    };
    if !info.input.contains(&kind) {
        return Err(AttachmentError::ModalityRejected {
            kind: kind_word(kind),
            model: info.model.clone(),
        });
    }
    Ok(kind)
}

/// The modality a media type carries, under the host's strict rules.
///
/// The client helper also accepts `application/json`, but the host rejects it,
/// so the stricter host rule is the one used here.
pub(crate) fn modality_of_mime(mime: &MimeType) -> Result<Modality, AttachmentError> {
    let value = mime.as_str();
    if value.starts_with("image/") {
        Ok(Modality::Image)
    } else if value.starts_with("audio/") {
        Ok(Modality::Audio)
    } else if value.starts_with("video/") {
        Ok(Modality::Video)
    } else if matches!(value, "application/pdf" | "text/plain" | "text/markdown") {
        Ok(Modality::Document)
    } else {
        Err(AttachmentError::UnsupportedMime {
            mime: mime.clone(),
            path: None,
        })
    }
}

/// The word a person reads for a modality.
pub(crate) const fn kind_word(kind: Modality) -> &'static str {
    match kind {
        Modality::Image => "image",
        Modality::Document => "file",
        Modality::Audio => "audio",
        Modality::Video => "video",
        _ => "content",
    }
}

/// The fixed slot a modality occupies in attachment counts.
pub(crate) const fn slot_of(kind: Modality) -> usize {
    match kind {
        Modality::Document => 1,
        Modality::Audio => 2,
        Modality::Video => 3,
        _ => 0,
    }
}
