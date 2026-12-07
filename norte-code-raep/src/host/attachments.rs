use raep_types::{AttachMode, ClientCapabilities, FrameId};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum AttachmentLifetime {
    Standalone,
    Stream,
}

pub(super) struct Attachment {
    pub(super) id: FrameId,
    pub(super) mode: AttachMode,
    pub(super) capabilities: ClientCapabilities,
    pub(super) lifetime: AttachmentLifetime,
}

pub(super) struct Attachments(Vec<Attachment>);

impl Attachments {
    pub(super) fn new(attachment: Attachment) -> Self {
        Self(vec![attachment])
    }

    pub(super) fn open(&mut self, attachment: Attachment) {
        // Only a live connection can resume control after a takeover.
        self.0
            .retain(|held| held.lifetime == AttachmentLifetime::Stream && held.id != attachment.id);
        self.0.push(attachment);
    }

    pub(super) fn current(&self) -> Option<&Attachment> {
        self.0.last()
    }

    pub(super) fn close(&mut self, id: &FrameId) {
        self.0.retain(|attachment| &attachment.id != id);
    }
}
