//! Attachments: media types, capabilities and reader-facing failures.

pub(crate) mod capability;
mod error;
mod mime;
mod notice;
mod prepared;

pub(crate) use capability::{slot_of, validate};
pub(crate) use error::AttachmentError;
pub(crate) use mime::MimeType;
pub(crate) use notice::{AttachmentNotice, NoticeTone};
pub(crate) use prepared::{AttachmentSource, ComposerAction, PreparedAttachment};

#[cfg(test)]
#[path = "../../tests/unit/attachment/attachment.rs"]
mod tests;
