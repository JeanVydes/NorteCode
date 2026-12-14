//! Who is attached to one session, and who controls it.
//!
//! Control is one value, not a flag on several entries: a session has at most
//! one controller, and a takeover replaces it instead of leaving a second one
//! behind. The observers are a map by attachment, so closing one connection is
//! exactly one removal.

use std::collections::BTreeMap;

use raep_types::{AttachMode, ClientCapabilities, FrameId};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AttachmentLifetime {
    Standalone,
    Stream,
}

#[derive(Clone, Debug)]
pub(super) struct Attachment {
    pub(super) id: FrameId,
    pub(super) client_id: Option<String>,
    pub(super) mode: AttachMode,
    pub(super) capabilities: ClientCapabilities,
    pub(super) lifetime: AttachmentLifetime,
}

impl Attachment {
    fn client(&self) -> Option<&str> {
        self.client_id.as_deref()
    }
}

/// One session's connections.
#[derive(Default)]
pub(super) struct Attachments {
    controller: Option<Attachment>,
    observers: BTreeMap<FrameId, Attachment>,
}

/// What opening an attachment changed.
#[derive(Debug, Default)]
pub(super) struct Opened {
    /// The clients whose control was taken away by a takeover.
    pub(super) revoked: Vec<String>,
}

impl Attachments {
    #[cfg(test)]
    pub(super) fn new(attachment: Attachment) -> Self {
        let mut leases = Self::default();
        leases.open(attachment);
        leases
    }

    /// Adds one connection, taking control if it asks for it.
    ///
    /// A takeover moves control without dropping the previous event stream:
    /// the old controller becomes an observer so it can still watch the
    /// session it lost.
    pub(super) fn open(&mut self, attachment: Attachment) -> Opened {
        let mut opened = Opened::default();
        // An explicit attach replaces a previous standalone observation; live
        // stream records belong to their connections until disconnect.
        self.observers.retain(|_, held| {
            held.lifetime == AttachmentLifetime::Stream || held.client() != attachment.client()
        });
        if attachment.mode == AttachMode::Controller {
            if let Some(previous) = self.controller.replace(attachment.clone()) {
                if let Some(client) = previous.client()
                    && Some(client) != attachment.client()
                {
                    opened.revoked.push(client.to_owned());
                }
                if previous.lifetime == AttachmentLifetime::Stream {
                    // Demoted, not merely kept: the observer list must never
                    // hold a second entry that still reads as controller.
                    let demoted = Attachment {
                        mode: AttachMode::Observer,
                        ..previous
                    };
                    self.observers.insert(demoted.id.clone(), demoted);
                }
            }
        } else {
            self.observers.insert(attachment.id.clone(), attachment);
        }
        opened
    }

    /// The controller, which is the only connection that may change a session.
    pub(super) fn controller(&self) -> Option<&Attachment> {
        self.controller.as_ref()
    }

    /// What the session reads as: its controller, or the newest observer when
    /// it has none.
    pub(super) fn current(&self) -> Option<&Attachment> {
        self.controller()
            .or_else(|| self.observers.values().next_back())
    }

    /// Whether someone else controls this session.
    ///
    /// An unnamed client matches anyone: it cannot prove it is the controller.
    pub(super) fn has_controller_other_than(&self, client_id: Option<&str>) -> bool {
        self.controller
            .as_ref()
            .is_some_and(|controller| client_id.is_none() || controller.client() != client_id)
    }

    /// The newest attachment of one client, controller or observer.
    pub(super) fn for_client(&self, client_id: &str) -> Option<&Attachment> {
        self.controller
            .as_ref()
            .filter(|held| held.client() == Some(client_id))
            .or_else(|| {
                self.observers
                    .values()
                    .rev()
                    .find(|held| held.client() == Some(client_id))
            })
    }

    /// Resolve only a lease owned by this caller. An unnamed legacy client
    /// can use an unnamed lease, never another client's named controller.
    pub(super) fn owned_by(&self, client: Option<&str>) -> Option<&Attachment> {
        match client {
            Some(client) => self.for_client(client),
            None => self.current().filter(|held| held.client().is_none()),
        }
    }

    /// Recheck just this stream's attachment identity, including a demoted controller.
    pub(super) fn holds_stream(&self, id: &FrameId) -> bool {
        self.controller()
            .filter(|held| &held.id == id)
            .or_else(|| self.observers.get(id))
            .is_some_and(|held| held.lifetime == AttachmentLifetime::Stream)
    }

    /// Closes one connection by its attachment id.
    pub(super) fn close(&mut self, id: &FrameId) {
        if self.controller.as_ref().is_some_and(|held| &held.id == id) {
            self.controller = None;
        }
        self.observers.remove(id);
    }

    /// The observer connections, controller or not.
    #[cfg(test)]
    pub(super) fn observers(&self) -> impl Iterator<Item = &Attachment> {
        self.observers.values()
    }

    /// Whether no connection is left.
    pub(super) fn is_empty(&self) -> bool {
        self.controller.is_none() && self.observers.is_empty()
    }
}
