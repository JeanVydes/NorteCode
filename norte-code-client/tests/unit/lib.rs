use raep_types::{Envelope, FrameType, StandardFrameType};

use serde_json::Value;

use crate::decode::*;
use crate::remote::*;
use norte_code_wire::ClientRequest;

use crate::sse::*;

/// A typed frame fixture: the envelope is built as `Envelope<Value>`
/// with a typed payload, never as raw JSON.
use norte_code_wire::{ClientRequestKind, SessionKey};

fn frame(kind: FrameType, session_id: &str, payload: serde_json::Value) -> Envelope<Value> {
    let mut frame = Envelope::new(kind, payload, 0);
    frame.session_id = session_id.to_owned();
    frame
}

mod decoding;

mod endpoints;

mod streaming;
