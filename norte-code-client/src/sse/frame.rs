use crate::DecodedEvent;

pub(crate) struct SseFrame {
    pub(crate) event: Option<DecodedEvent>,
    /// Why a frame was dropped, when one was.
    pub(crate) lost: Option<String>,
    #[cfg(feature = "native")]
    pub(crate) seq: Option<u64>,
    #[cfg(feature = "native")]
    pub(crate) attached: bool,
    /// The host explicitly invalidated publication; reattach for a fresh snapshot.
    #[cfg(feature = "native")]
    pub(crate) reattach: bool,
}

impl SseFrame {
    /// A frame the reader could not decode, kept so the loss is reported.
    pub(super) fn lost(reason: &str) -> Self {
        Self {
            event: None,
            lost: Some(reason.to_owned()),
            #[cfg(feature = "native")]
            seq: None,
            #[cfg(feature = "native")]
            attached: false,
            #[cfg(feature = "native")]
            reattach: false,
        }
    }
}
