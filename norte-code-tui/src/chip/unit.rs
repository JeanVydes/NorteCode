//! One atomic piece of the composer draft.

use norte_code_wire::{UploadReceipt, UserInputPart};
use serde::Serialize;

use super::content::{ChipContent, OriginalText, UploadedArtifact};
use super::label::ChipLabel;
use norte_code_wire::Modality;

/// The client's stable identity for a chip.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize)]
#[serde(transparent)]
pub(crate) struct ChipId(u64);

impl ChipId {
    /// Wrap a client-generated identifier.
    pub(crate) const fn new(value: u64) -> Self {
        Self(value)
    }
}

/// One atomic content unit in the composer.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct Chip {
    id: ChipId,
    label: ChipLabel,
    content: ChipContent,
    kind: Modality,
}

impl Chip {
    pub(crate) fn pending(id: ChipId, attachment: crate::attachment::PreparedAttachment) -> Self {
        let kind = attachment.kind;
        Self {
            id,
            label: ChipLabel::uploaded(kind, 1),
            content: ChipContent::Pending(attachment),
            kind,
        }
    }

    pub(crate) fn pending_attachment(&self) -> Option<&crate::attachment::PreparedAttachment> {
        match &self.content {
            ChipContent::Pending(attachment) => Some(attachment),
            _ => None,
        }
    }
    /// A chip that stands for a long paste.
    pub(crate) fn text(id: ChipId, text: OriginalText) -> Self {
        let label = ChipLabel::copied(&text);
        Self {
            id,
            label,
            content: ChipContent::Text(text),
            kind: Modality::Text,
        }
    }

    /// A chip that stands for an uploaded artifact.
    pub(crate) fn upload(
        id: ChipId,
        kind: Modality,
        receipt: UploadReceipt,
        label: ChipLabel,
    ) -> Self {
        Self {
            id,
            label,
            content: ChipContent::Upload(UploadedArtifact::new(kind, receipt)),
            kind,
        }
    }

    /// The chip's identity.
    pub(crate) const fn id(&self) -> ChipId {
        self.id
    }

    /// The chip's drawn label.
    pub(crate) fn label(&self) -> &ChipLabel {
        &self.label
    }

    /// The chip's kind.
    pub(crate) const fn kind(&self) -> Modality {
        self.kind
    }

    /// What the real message contains in this chip's place.
    pub(crate) fn expanded_text(&self) -> String {
        match &self.content {
            ChipContent::Text(text) => text.as_str().to_owned(),
            ChipContent::Upload(_) | ChipContent::Pending(_) => self.label.as_str().to_owned(),
        }
    }

    /// The wire part this chip contributes, when it has one.
    pub(crate) fn wire_part(&self) -> Option<UserInputPart> {
        match &self.content {
            ChipContent::Text(_) | ChipContent::Pending(_) => None,
            ChipContent::Upload(artifact) => Some(artifact.part().clone()),
        }
    }

    /// Replace the label after chips have been renumbered.
    pub(crate) fn set_label(&mut self, label: ChipLabel) {
        self.label = label;
    }
}
