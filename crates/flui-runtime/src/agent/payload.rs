//! What a request came to as the conversation writes it: the answer's JSON, and the payload that
//! follows it (ADR-0238 §2).
//!
//! A capture leaves as the pixels it is. No image format is written here: an encoder would be in
//! every app for the sake of a client that has one (ADR-0472 §4).

use flui_protocol::framing::{BlobId, Frame, MAX_PAYLOAD};
use flui_protocol::{error::ErrorCode, error::ErrorObject, window::Screenshot};
use serde_json::Value;

/// A request's answer.
pub(super) struct Answered {
    pub(super) value: Value,
    /// The payload the value announces.
    pub(super) payload: Option<Frame>,
}

impl From<Value> for Answered {
    fn from(value: Value) -> Self {
        Self {
            value,
            payload: None,
        }
    }
}

/// The payloads one conversation sent, numbered from 1.
#[derive(Default)]
pub(super) struct Payloads {
    sent: u64,
}

/// A capture as the conversation answers it: its pixels follow, numbered by `payloads`.
#[allow(
    clippy::result_large_err,
    reason = "an error object is the reply, returned once per request; it is over the \
              lint's size on 64-bit targets alone"
)]
pub(super) fn capture(shot: Screenshot, payloads: &mut Payloads) -> Result<Answered, ErrorObject> {
    let failed = |why: String| {
        ErrorObject::new(
            ErrorCode::Platform,
            format!("the capture cannot be sent: {why}"),
        )
    };
    let len = shot.pixels.as_rgba8().len() as u64;
    if len > MAX_PAYLOAD {
        return Err(failed(format!(
            "it is {len} bytes, over the {MAX_PAYLOAD} a client reads; name a region"
        )));
    }
    payloads.sent = payloads
        .sent
        .checked_add(1)
        .ok_or_else(|| failed("the connection's payload numbers ran out".to_owned()))?;
    let id = BlobId::new(payloads.sent);
    let (shot, bytes) = shot.announced(id);
    let value = serde_json::to_value(shot).map_err(|error| failed(error.to_string()))?;
    Ok(Answered {
        value,
        payload: Some(Frame::Payload { id, bytes }),
    })
}
