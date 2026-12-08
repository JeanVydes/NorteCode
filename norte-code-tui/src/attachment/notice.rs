//! Short reader-facing notices for failed attachments.

use super::error::AttachmentError;

/// How strongly a notice should be shown.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NoticeTone {
    /// The message was not attached, but nothing else broke.
    Warn,
    /// An operation failed.
    Error,
}

/// What happened to an attachment the reader tried to add.
///
/// It is the error itself, plus the two failures that happen outside the
/// attachment pipeline (the upload and the clipboard). The text comes from the
/// error's own `Display`, so a message is written once.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum AttachmentNotice {
    /// A failure of the attachment pipeline.
    Failed(AttachmentError),
    /// The upload did not complete.
    UploadFailed {
        /// The reason the host reported.
        reason: String,
    },
    /// The system clipboard is not available.
    ClipboardUnavailable {
        /// The reason the platform reported.
        reason: String,
    },
}

impl AttachmentNotice {
    /// Build the reader-facing text.
    pub(crate) fn text(&self) -> String {
        match self {
            Self::Failed(error) => error.to_string(),
            Self::UploadFailed { reason } => format!("upload failed: {reason}"),
            Self::ClipboardUnavailable { reason } => format!("clipboard unavailable: {reason}"),
        }
    }

    /// How strongly the app should show this notice.
    pub(crate) const fn tone(&self) -> NoticeTone {
        match self {
            Self::UploadFailed { .. } | Self::ClipboardUnavailable { .. } => NoticeTone::Error,
            Self::Failed(_) => NoticeTone::Warn,
        }
    }
}

impl From<AttachmentError> for AttachmentNotice {
    fn from(error: AttachmentError) -> Self {
        Self::Failed(error)
    }
}
