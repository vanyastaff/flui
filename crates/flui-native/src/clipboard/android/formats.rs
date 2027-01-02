//! What a read by format answers from the clipboard's clip, and what a write
//! puts into one, with no JNI call, so every host checks them.
//!
//! Text, markup and a list of URIs are in the clip. Android's clip holds no
//! bytes of any other type: a picture is a `content:` URI, whose bytes come
//! from the application that copied it and take as long as that takes. So
//! they are read on threads of their own ([`Readers`]), and a provider that
//! does not answer holds none of the clipboard's other requests.

#![forbid(unsafe_code)]

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::Duration;

use flui_foundation::panic::FirstPanic;
use flui_platform::transfer::{Mime, TransferLimits, TransferPayload};
use flui_platform::{ClipboardAsk, ClipboardError, ClipboardFormat, ClipboardPayloadRead};

use crate::clipboard::lane::{PayloadRead, PendingReply, report};
use crate::drag::offers::{PathStyle, TransferUri};
use crate::host::{MAX_TEXT, MAX_TRANSFERS, TRANSFER_TIMEOUT, admit_payload_bytes};

/// The media type of a list of URIs.
const URI_LIST: &str = "text/uri-list";

/// What a clip answered a read of one of its representations with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ClipReply<T> {
    /// All of it, within the limit.
    Whole(T),
    /// The clip has none.
    Absent,
    /// At least this many bytes, more than the limit: nothing was copied.
    Past(u64),
    /// The clip or its provider failed.
    Failed,
}

impl<T> ClipReply<T> {
    fn map<U>(self, map: impl FnOnce(T) -> U) -> ClipReply<U> {
        match self {
            Self::Whole(whole) => ClipReply::Whole(map(whole)),
            Self::Absent => ClipReply::Absent,
            Self::Past(len) => ClipReply::Past(len),
            Self::Failed => ClipReply::Failed,
        }
    }
}

/// The clipboard's clip as it was when a read asked for it. Each limit is in
/// bytes, of the UTF-8 where it is of text.
pub(super) trait PrimaryClip: Send + Sync + 'static {
    /// The items' text, joined.
    fn text(&self, limit: u64) -> ClipReply<String>;
    /// The first item's markup.
    fn html(&self, limit: u64) -> ClipReply<String>;
    /// The items' URIs, their list within the limit.
    fn uris(&self, limit: u64) -> ClipReply<Vec<String>>;
    /// Whose bytes [`Self::bytes`] has to open.
    fn content(&self) -> Content;
    /// The bytes of a `content:` URI whose provider gives them as `mime`.
    /// Blocks for as long as the provider does.
    fn bytes(&self, mime: &Mime, limit: u64) -> ClipReply<Vec<u8>>;
    /// Make a [`Self::bytes`] under way on another thread come back, where the
    /// provider lets go. May block.
    fn cancel(&self);
}

/// Whose bytes a clip's URIs name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Content {
    None,
    /// This application's alone: files of its own, which the next copy
    /// removes, so they are read at the read's turn.
    Own,
    /// Another application's among them, which answers when it does.
    Foreign,
}

impl Content {
    /// `FluiClip.NO_CONTENT`.
    pub(super) const NONE: i32 = 0;
    /// `FluiClip.OWN_CONTENT`.
    pub(super) const OWN: i32 = 1;

    /// What `FluiClip.content` answered.
    #[cfg(target_os = "android")]
    pub(super) fn of(answered: i32) -> Self {
        match answered {
            Self::NONE => Self::None,
            Self::OWN => Self::Own,
            _ => Self::Foreign,
        }
    }
}

/// How far the calling thread may go for an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// What is in the clip.
    Clip,
    /// Into another application's provider.
    Providers,
}

/// What the first of `formats` that `clip` holds answers, `None` where that is
/// a provider's to say and `reach` is the clip alone. A format the clip or its
/// provider fails to give is passed over for the next; where there is none the
/// read failed.
fn first_held(
    clip: &impl PrimaryClip,
    formats: &[ClipboardFormat],
    limits: TransferLimits,
    reach: Reach,
) -> Option<ClipboardPayloadRead> {
    let limit = limits.max_bytes;
    let mut failed = false;
    for format in formats {
        let clip_reply = match format {
            ClipboardFormat::Text => clip
                .text(limit.min(MAX_TEXT as u64))
                .map(TransferPayload::Text),
            ClipboardFormat::Html => clip.html(limit).map(TransferPayload::Html),
            ClipboardFormat::Media(mime) if mime.as_str() == URI_LIST => {
                clip.uris(limit).map(|uris| {
                    TransferUri::list_payload(
                        uris.into_iter().map(TransferUri::Uri),
                        PathStyle::Posix,
                    )
                })
            }
            ClipboardFormat::Media(mime) => {
                match clip.content() {
                    Content::None => continue,
                    Content::Foreign if reach == Reach::Clip => return None,
                    Content::Own | Content::Foreign => {}
                }
                clip.bytes(mime, limit)
                    .map(|bytes| TransferPayload::Custom {
                        mime: mime.clone(),
                        bytes: Arc::from(bytes),
                    })
            }
            _ => ClipReply::Absent,
        };
        match clip_reply {
            ClipReply::Absent => {}
            ClipReply::Failed => failed = true,
            ClipReply::Whole(payload) => {
                return Some(
                    admit_payload_bytes(payload.byte_len(), limits).map(|()| Some(payload)),
                );
            }
            ClipReply::Past(len) => {
                return Some(Err(admit_payload_bytes(len, limits)
                    .err()
                    .unwrap_or(ClipboardError::TooLarge)));
            }
        }
    }
    Some(if failed {
        Err(ClipboardError::Unavailable)
    } else {
        Ok(None)
    })
}

/// The threads that read other applications' providers. A provider that never
/// lets go keeps its threads, so there are [`MAX_TRANSFERS`] reads at most:
/// one more is refused.
#[derive(Debug, Default)]
pub(super) struct Readers {
    /// Held once here and once by each read ([`Place`]).
    running: Arc<()>,
}

/// A read's place among [`Readers`], given back once both its threads ended.
type Place = Arc<Arc<()>>;

impl Readers {
    /// What `ask` reads of `clip`: the first of its formats the clip holds,
    /// refused past its limit. What a provider has to give comes from a
    /// thread that waits for it up to [`TRANSFER_TIMEOUT`], and answers
    /// [`ClipboardError::Timeout`] past it: the clipboard's thread serves the
    /// next request meanwhile.
    pub(super) fn read<C: PrimaryClip>(&self, clip: C, ask: &ClipboardAsk) -> PayloadRead {
        self.read_within(clip, ask, TRANSFER_TIMEOUT)
    }

    fn read_within<C: PrimaryClip>(
        &self,
        clip: C,
        ask: &ClipboardAsk,
        within: Duration,
    ) -> PayloadRead {
        let limits = ask.limits();
        if let Some(answer) = first_held(&clip, ask.formats(), limits, Reach::Clip) {
            return answer.into();
        }
        if Arc::strong_count(&self.running) > MAX_TRANSFERS {
            tracing::warn!("a clipboard read was refused: providers hold every reader");
            return Err(ClipboardError::Unavailable).into();
        }
        let place: Place = Arc::new(Arc::clone(&self.running));
        let formats = ask.formats().to_vec();
        let (told, asker) = mpsc::sync_channel(1);
        let waiting = std::thread::Builder::new()
            .name("flui-clip-wait".to_owned())
            .spawn(move || wait(&asker, clip, formats, limits, within, place));
        if let Err(error) = waiting {
            tracing::warn!(%error, "no thread to wait for the clipboard's content");
            return Err(ClipboardError::Unavailable).into();
        }
        PayloadRead::Elsewhere(told)
    }
}

/// Read `formats` of `clip` on a thread of its own, give `asker` what it found
/// or, past `within`, that it was late, and then stop it.
fn wait<C: PrimaryClip>(
    asker: &Receiver<PendingReply<ClipboardPayloadRead>>,
    clip: C,
    formats: Vec<ClipboardFormat>,
    limits: TransferLimits,
    within: Duration,
    place: Place,
) {
    let clip = Arc::new(clip);
    let (reading, held) = (Arc::clone(&clip), Arc::clone(&place));
    let (answer, answered) = mpsc::sync_channel(1);
    let started = std::thread::Builder::new()
        .name("flui-clip-read".to_owned())
        .spawn(move || {
            let found = first_held(&*reading, &formats, limits, Reach::Providers)
                .expect("BUG: a read of providers leaves no format unasked");
            // Nobody listens for one that came too late.
            let _ = answer.send(found);
            drop(held);
        });
    let found = match started {
        Ok(_) => answered.recv_timeout(within),
        Err(error) => {
            tracing::warn!(%error, "no thread to read the clipboard's content");
            Err(RecvTimeoutError::Disconnected)
        }
    };
    let late = matches!(found, Err(RecvTimeoutError::Timeout));
    let found = found.unwrap_or_else(|error| {
        Err(match error {
            RecvTimeoutError::Timeout => ClipboardError::Timeout,
            // The reader panicked, which its thread reported, or never began.
            RecvTimeoutError::Disconnected => ClipboardError::Unavailable,
        })
    });
    let mut failure = FirstPanic::new();
    if let Ok(mut pending_reply) = asker.recv() {
        // Runs the asker's waker.
        failure.contain(|| pending_reply.give(found));
    }
    if late {
        // After the answer: it is a call to the provider too, and may block.
        failure.contain(|| clip.cancel());
    }
    report(failure);
    drop(place);
}

/// What a write puts into a clip, its bytes aside.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct ClipParts {
    /// The media types the clip is described by.
    pub(super) mime_types: Vec<String>,
    pub(super) text: Option<String>,
    pub(super) html: Option<String>,
    /// One item each. A `file:` URI is none of them: Android lets no clip
    /// carry one out of the process.
    pub(super) uris: Vec<String>,
}

/// A media type and its bytes.
pub(super) type Media = (Mime, Arc<[u8]>);

/// Whether `uri` names a file by its path; a scheme is written in either case.
fn is_of_a_file(uri: &str) -> bool {
    uri.get(..5)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("file:"))
}

/// The clip a write of `text` and the representations `beside` it makes, and
/// the bytes among them, which a clip carries as URIs of their own. The last
/// of a type stands for it. An empty text with something beside it is left
/// out: an application that pastes the first item would paste nothing.
pub(super) fn parts_of(text: String, beside: Vec<TransferPayload>) -> (ClipParts, Vec<Media>) {
    let alone = beside.is_empty();
    let mut parts = ClipParts::default();
    let mut media: Vec<Media> = Vec::new();
    for payload in beside {
        if let Some(uris) = TransferUri::list_of(&payload, PathStyle::Posix) {
            parts.uris = uris
                .into_iter()
                .filter_map(|uri| match uri {
                    TransferUri::Uri(uri) if !is_of_a_file(&uri) => Some(uri),
                    _ => None,
                })
                .collect();
            continue;
        }
        match payload {
            TransferPayload::Text(_) => {}
            TransferPayload::Html(html) => parts.html = Some(html),
            TransferPayload::Custom { mime, bytes } => {
                match media.iter_mut().find(|(known, _)| *known == mime) {
                    Some((_, held)) => *held = bytes,
                    None => media.push((mime, bytes)),
                }
            }
        }
    }

    if !text.is_empty() || alone {
        parts.mime_types.push("text/plain".to_owned());
        parts.text = Some(text);
    }
    if parts.html.is_some() {
        parts.mime_types.push("text/html".to_owned());
    }
    if !parts.uris.is_empty() {
        parts.mime_types.push(URI_LIST.to_owned());
    }
    (parts, media)
}

#[cfg(test)]
mod tests;
