use raep_types::{AttachMode, ClientCapabilities, FrameId};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum AttachmentLifetime {
    Standalone,
    Stream,
}

pub(super) struct Attachment {
    pub(super) id: FrameId,
    pub(super) client_id: Option<String>,
    pub(super) mode: AttachMode,
    pub(super) capabilities: ClientCapabilities,
    pub(super) lifetime: AttachmentLifetime,
}

pub(super) struct Attachments(Vec<Attachment>);

impl Attachments {
    pub(super) fn new(attachment: Attachment) -> Self {
        Self(vec![attachment])
    }

    pub(super) fn open(&mut self, attachment: Attachment) -> Vec<String> {
        let mut revoked = Vec::new();
        // A takeover moves control without dropping the previous event stream.
        // Keep observers connected so they can watch the same live session.
        if attachment.mode == AttachMode::Controller {
            for held in &mut self.0 {
                if held.mode == AttachMode::Controller && held.client_id != attachment.client_id {
                    held.mode = AttachMode::Observer;
                    if let Some(client_id) = held.client_id.as_ref()
                        && !revoked.contains(client_id)
                    {
                        revoked.push(client_id.clone());
                    }
                }
            }
        }
        // Only a live connection can resume control after a takeover.
        self.0
            .retain(|held| held.lifetime == AttachmentLifetime::Stream && held.id != attachment.id);
        self.0.push(attachment);
        revoked
    }

    pub(super) fn current(&self) -> Option<&Attachment> {
        self.controller().or_else(|| self.0.last())
    }

    pub(super) fn controller(&self) -> Option<&Attachment> {
        self.0
            .iter()
            .rev()
            .find(|attachment| attachment.mode == AttachMode::Controller)
    }

    pub(super) fn has_controller_other_than(&self, client_id: Option<&str>) -> bool {
        self.0.iter().any(|attachment| {
            attachment.mode == AttachMode::Controller
                && (client_id.is_none() || attachment.client_id.as_deref() != client_id)
        })
    }

    pub(super) fn for_client(&self, client_id: &str) -> Option<&Attachment> {
        self.0
            .iter()
            .rev()
            .find(|attachment| attachment.client_id.as_deref() == Some(client_id))
    }

    pub(super) fn close(&mut self, id: &FrameId) {
        self.0.retain(|attachment| &attachment.id != id);
    }
}
