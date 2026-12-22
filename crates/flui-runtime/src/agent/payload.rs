//! What a request came to as the conversation writes it: the answer's JSON, and the payload that
//! follows it (ADR-0238 §2).
//!
//! A capture reaches the conversation as pixels and leaves it as a PNG. It is encoded here, where
//! the conversation answers: a host that drives its conversations on threads of their own draws
//! frames meanwhile.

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

/// A capture as the conversation answers it: its PNG follows, numbered by `payloads`.
#[expect(
    clippy::result_large_err,
    reason = "an error object is the reply, returned once per request"
)]
pub(super) fn capture(
    mut shot: Screenshot,
    payloads: &mut Payloads,
) -> Result<Answered, ErrorObject> {
    let failed = |why: String| {
        ErrorObject::new(
            ErrorCode::Platform,
            format!("the capture did not encode: {why}"),
        )
    };
    let pixels = std::mem::take(&mut shot.pixels);
    let bytes = png(shot.width, shot.height, pixels.as_rgba8())
        .map_err(|error| failed(error.to_string()))?;
    let len = bytes.len() as u64;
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
    let value =
        serde_json::to_value(shot.announced(id, len)).map_err(|error| failed(error.to_string()))?;
    Ok(Answered {
        value,
        payload: Some(Frame::Payload { id, bytes }),
    })
}

/// `rgba`, rows of 8-bit sRGB from the top, as a PNG, compressed for speed: it crosses a local
/// connection once.
fn png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, png::EncodingError> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    encoder.set_source_srgb(png::SrgbRenderingIntent::RelativeColorimetric);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(rgba)?;
    writer.finish()?;
    Ok(bytes)
}
