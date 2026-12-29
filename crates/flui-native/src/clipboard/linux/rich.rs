//! What a write carries beside its text, as both Linux hosts offer it: each
//! representation's bytes under the MIME type the selection names it by.

use std::sync::Arc;

use flui_platform::{
    ClipboardAsk, ClipboardFormat, ClipboardPayloadRead, transfer::data::TransferPayload,
};

use crate::clipboard::text::decode_html;
use crate::host::{admit_payload_bytes, owned_text, text_read_as_payload};

/// The MIME type of markup.
pub(crate) const HTML: &str = "text/html";

/// The representations a write carries beside its text, by MIME type.
pub(crate) type ExtraPayloads = Arc<[(String, Arc<[u8]>)]>;

/// `payloads` by MIME type, the last of a type standing for it.
pub(crate) fn extra_from_payloads(payloads: Vec<TransferPayload>) -> ExtraPayloads {
    let mut out: Vec<(String, Arc<[u8]>)> = Vec::with_capacity(payloads.len());
    for payload in payloads {
        let (mime, bytes) = match payload {
            TransferPayload::Text(_) => continue,
            TransferPayload::Html(html) => (HTML.to_owned(), Arc::<[u8]>::from(html.into_bytes())),
            TransferPayload::Custom { mime, bytes } => (mime.as_str().to_owned(), bytes),
        };
        if let Some((_, existing)) = out.iter_mut().find(|(m, _)| *m == mime) {
            *existing = bytes;
        } else {
            out.push((mime, bytes));
        }
    }
    Arc::from(out)
}

/// What a read by format answers while the application's own write, `text`
/// and `extra`, is the selection: the first format asked for that it carries,
/// refused past the ask's limit before it is copied.
pub(crate) fn read_owned_payload(
    text: &Arc<str>,
    extra: &ExtraPayloads,
    ask: &ClipboardAsk,
) -> ClipboardPayloadRead {
    let carried = |mime: &str| {
        let (_, bytes) = extra.iter().find(|(m, _)| m.eq_ignore_ascii_case(mime))?;
        Some(Arc::clone(bytes))
    };
    for format in ask.formats() {
        let payload = match format {
            ClipboardFormat::Text => {
                return text_read_as_payload(owned_text(text), ask.limits());
            }
            ClipboardFormat::Html => carried(HTML).map(|bytes| {
                admit_payload_bytes(bytes.len() as u64, ask.limits())?;
                let html = decode_html(bytes.to_vec())?;
                admit_payload_bytes(html.len() as u64, ask.limits())?;
                Ok(TransferPayload::Html(html))
            }),
            ClipboardFormat::Media(mime) => carried(mime.as_str()).map(|bytes| {
                admit_payload_bytes(bytes.len() as u64, ask.limits())?;
                Ok(TransferPayload::Custom {
                    mime: mime.clone(),
                    bytes,
                })
            }),
            _ => None,
        };
        if let Some(payload) = payload {
            return payload.map(Some);
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use flui_platform::{ClipboardError, transfer::data::TransferLimits};

    use super::*;

    /// Markup is held to the read's limit as the text it is given as too,
    /// which three bytes a character make longer than its UTF-16.
    #[test]
    fn markup_longer_as_text_than_in_its_encoding_is_held_to_the_limit() {
        let bytes: Vec<u8> = "\u{feff}漢字漢字"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(bytes.len(), 10);
        let extra: ExtraPayloads = Arc::from([(HTML.to_owned(), Arc::from(bytes))]);
        for (limit, expected) in [
            (11, Err(ClipboardError::TooLarge)),
            (12, Ok(Some(TransferPayload::Html("漢字漢字".to_owned())))),
        ] {
            let ask = ClipboardAsk::formats_only(vec![ClipboardFormat::Html])
                .with_limits(TransferLimits::default().with_max_bytes(limit));
            assert_eq!(
                read_owned_payload(&Arc::from(""), &extra, &ask),
                expected,
                "{limit} bytes"
            );
        }
    }
}
