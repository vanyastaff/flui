//! What the web host's page holds of the clipboard: the text of its last
//! write the clipboard took, which a read the browser refuses answers.
//!
//! The browser settles each `writeText` later, and may refuse it. The page
//! keeps a write's text only once the system clipboard took it, so a refused
//! write is never what a later read in the page answers (ADR-0337 §1), and a
//! page with no Clipboard API at all keeps every write for itself, which its
//! write answers `ApplicationOnly`. Writes settle in
//! any order: a write's
//! text is kept only if no later write's text was kept before it.

#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::cell::RefCell;
use std::sync::Arc;

use flui_platform::{
    ClipboardAsk, ClipboardError, ClipboardFormat, ClipboardPayloadRead, ClipboardRead,
    ClipboardWritten,
    transfer::data::{Mime, TransferPayload},
};

use crate::host::{admit_payload_bytes, owned_text};

/// The page's own clipboard. Shared by the clipboard and the tasks that wait
/// for the browser's promises, on the page's one thread.
#[derive(Default)]
pub(crate) struct PageClipboard {
    state: RefCell<State>,
}

#[derive(Default)]
struct State {
    /// The entry the page holds, with the number of the write that left it.
    entry: Option<(u64, PageEntry)>,
    /// How many writes the page began.
    begun: u64,
}

#[derive(Clone, Debug)]
struct PageEntry {
    text: Arc<str>,
    html: Option<Arc<str>>,
    media: Vec<(Mime, Arc<[u8]>)>,
}

/// One write the page began, waiting for the browser's answer.
#[derive(Debug)]
pub(crate) struct PageWrite {
    number: u64,
    entry: PageEntry,
}

impl PageClipboard {
    /// Begin a plain-text write; its number orders it among the others.
    #[cfg(test)]
    pub(crate) fn begin(&self, text: Arc<str>) -> PageWrite {
        self.begin_rich(text, Vec::new())
    }

    /// Begin a multi-format write; its number orders it among the others.
    pub(crate) fn begin_rich(&self, mut text: Arc<str>, extra: Vec<TransferPayload>) -> PageWrite {
        let mut html = None;
        let mut media: Vec<(Mime, Arc<[u8]>)> = Vec::new();
        for payload in extra {
            match payload {
                TransferPayload::Text(t) => text = Arc::from(t),
                TransferPayload::Html(h) => html = Some(Arc::from(h)),
                TransferPayload::Custom { mime, bytes } => {
                    if let Some((_, existing)) = media.iter_mut().find(|(m, _)| *m == mime) {
                        *existing = bytes;
                    } else {
                        media.push((mime, bytes));
                    }
                }
            }
        }
        let mut state = self.state.borrow_mut();
        state.begun = state.begun.saturating_add(1);
        PageWrite {
            number: state.begun,
            entry: PageEntry { text, html, media },
        }
    }

    /// The browser answered `write` with `written`: the page keeps its entry
    /// when the system clipboard took it, or the page alone keeps it
    /// (`ApplicationOnly`), and no later write's entry is kept.
    /// Returns `written`, the write's answer.
    pub(crate) fn settle(&self, write: PageWrite, written: ClipboardWritten) -> ClipboardWritten {
        if matches!(written, Ok(()) | Err(ClipboardError::ApplicationOnly)) {
            let mut state = self.state.borrow_mut();
            let newer_kept = state
                .entry
                .as_ref()
                .is_some_and(|(number, _)| *number > write.number);
            if !newer_kept {
                state.entry = Some((write.number, write.entry));
            }
        }
        written
    }

    /// What a read the browser did not answer gives: the text the page
    /// holds, or `error` when it holds none.
    pub(crate) fn refused_read(&self, error: ClipboardError) -> ClipboardRead {
        // The borrow ends before the read is admitted: a refusal logs, and
        // a subscriber is user code.
        let held = self
            .state
            .borrow()
            .entry
            .as_ref()
            .map(|(_, entry)| Arc::clone(&entry.text));
        held.as_ref().map_or(Err(error), owned_text)
    }

    /// What a rich read the browser did not answer gives: the first matching
    /// format the page holds (enforcing `ask.limits()`), `Ok(None)` if the
    /// page holds an entry without any requested format, or `error` when the
    /// page holds nothing.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn refused_read_payload(
        &self,
        ask: &ClipboardAsk,
        error: ClipboardError,
    ) -> ClipboardPayloadRead {
        let entry = self
            .state
            .borrow()
            .entry
            .as_ref()
            .map(|(_, entry)| entry.clone());
        let Some(entry) = entry else {
            return Err(error);
        };
        for fmt in ask.formats() {
            match fmt {
                ClipboardFormat::Text => {
                    admit_payload_bytes(entry.text.len() as u64, ask.limits())?;
                    return Ok(Some(TransferPayload::Text(entry.text.to_string())));
                }
                ClipboardFormat::Html => {
                    if let Some(html) = &entry.html {
                        admit_payload_bytes(html.len() as u64, ask.limits())?;
                        return Ok(Some(TransferPayload::Html(html.to_string())));
                    }
                }
                ClipboardFormat::Media(mime) => {
                    if let Some((_, bytes)) = entry.media.iter().find(|(m, _)| m == mime) {
                        admit_payload_bytes(bytes.len() as u64, ask.limits())?;
                        return Ok(Some(TransferPayload::Custom {
                            mime: mime.clone(),
                            bytes: Arc::clone(bytes),
                        }));
                    }
                }
                _ => {}
            }
        }
        Ok(None)
    }
}

/// The type the Clipboard API names a media type by: the types every browser
/// reads and writes as they are, any other as a custom one (`web ` before it).
pub(crate) fn web_type(mime: &str) -> Cow<'_, str> {
    match mime {
        "text/plain" | "text/html" | "image/png" => Cow::Borrowed(mime),
        custom if custom.starts_with("web ") => Cow::Borrowed(custom),
        other => Cow::Owned(format!("web {other}")),
    }
}

/// What a write offers the browser beside its text, by the type the Clipboard
/// API names it: all but the types the browser does not take. Handed one of
/// those, it refuses the whole write, the text with it.
pub(crate) fn beside_text(
    extra: &[TransferPayload],
    is_supported: impl Fn(&str) -> bool,
) -> Vec<(Cow<'_, str>, &[u8])> {
    extra
        .iter()
        .map(|payload| match payload {
            TransferPayload::Text(text) => (Cow::Borrowed("text/plain"), text.as_bytes()),
            TransferPayload::Html(html) => (Cow::Borrowed("text/html"), html.as_bytes()),
            TransferPayload::Custom { mime, bytes } => (web_type(mime.as_str()), &**bytes),
        })
        .filter(|(mime, _)| {
            let supported = is_supported(mime);
            if !supported {
                tracing::warn!(%mime, "a clipboard write goes without a type the browser refuses");
            }
            supported
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(read: ClipboardRead) -> Result<Option<String>, ClipboardError> {
        read.map(|text| text.as_deref().map(str::to_owned))
    }

    /// A write the browser refused is not what a later refused read answers:
    /// the page keeps the text of the last write the clipboard took.
    #[test]
    fn a_refused_write_is_not_read_back() {
        let page = PageClipboard::default();
        let taken = page.begin(Arc::from("taken"));
        assert_eq!(page.settle(taken, Ok(())), Ok(()));
        let refused = page.begin(Arc::from("refused"));
        assert_eq!(
            page.settle(refused, Err(ClipboardError::Denied)),
            Err(ClipboardError::Denied)
        );
        assert_eq!(
            text(page.refused_read(ClipboardError::Denied)),
            Ok(Some("taken".to_owned()))
        );
    }

    /// A write no system clipboard could take answers `ApplicationOnly`, not
    /// `Ok`, and the page's own reads answer its text.
    #[test]
    fn a_write_the_page_alone_keeps_is_not_ok_but_is_read_back() {
        let page = PageClipboard::default();
        let kept = page.begin(Arc::from("kept"));
        assert_eq!(
            page.settle(kept, Err(ClipboardError::ApplicationOnly)),
            Err(ClipboardError::ApplicationOnly)
        );
        assert_eq!(
            text(page.refused_read(ClipboardError::Unavailable)),
            Ok(Some("kept".to_owned()))
        );
    }

    /// Before any write was taken, a refused read answers its refusal.
    #[test]
    fn a_page_that_holds_nothing_answers_the_refusal() {
        let page = PageClipboard::default();
        let refused = page.begin(Arc::from("refused"));
        let _ = page.settle(refused, Err(ClipboardError::Unavailable));
        assert_eq!(
            text(page.refused_read(ClipboardError::Denied)),
            Err(ClipboardError::Denied)
        );
    }

    /// Writes the browser answers out of order leave the later write's text.
    #[test]
    fn a_write_answered_late_does_not_replace_a_later_one() {
        let page = PageClipboard::default();
        let first = page.begin(Arc::from("first"));
        let second = page.begin(Arc::from("second"));
        let _ = page.settle(second, Ok(()));
        let _ = page.settle(first, Ok(()));
        assert_eq!(
            text(page.refused_read(ClipboardError::Denied)),
            Ok(Some("second".to_owned()))
        );
    }

    /// A type the browser does not take is left out of the write, which it
    /// would refuse whole; the others go, a custom one under its `web ` name.
    #[test]
    fn a_write_leaves_out_the_types_the_browser_does_not_take() {
        let media = |mime: &str| TransferPayload::Custom {
            mime: Mime::new(mime),
            bytes: Arc::from(mime.as_bytes()),
        };
        let extra = [
            TransferPayload::Html("<b>a</b>".into()),
            media("image/png"),
            media("application/x-flui"),
            media("web text/csv"),
        ];
        let offered = |is_supported: fn(&str) -> bool| -> Vec<String> {
            beside_text(&extra, is_supported)
                .iter()
                .map(|(mime, _)| mime.as_ref().to_owned())
                .collect()
        };
        assert_eq!(
            offered(|_| true),
            [
                "text/html",
                "image/png",
                "web application/x-flui",
                "web text/csv"
            ]
        );
        assert_eq!(
            offered(|mime| !mime.starts_with("web ")),
            ["text/html", "image/png"]
        );
        let png = beside_text(&extra, |mime| mime == "image/png");
        assert_eq!(png, [(Cow::Borrowed("image/png"), &b"image/png"[..])]);
    }

    #[test]
    fn a_rich_page_write_is_read_back_with_limits() {
        use flui_platform::transfer::data::TransferLimits;

        let page = PageClipboard::default();
        let mime = Mime::new("application/x-flui-page");
        let pending = page.begin_rich(
            Arc::from("plain"),
            vec![
                TransferPayload::Html("<b>web</b>".into()),
                TransferPayload::Custom {
                    mime: mime.clone(),
                    bytes: Arc::from([7_u8, 8, 9]),
                },
            ],
        );
        assert_eq!(
            page.settle(pending, Err(ClipboardError::ApplicationOnly)),
            Err(ClipboardError::ApplicationOnly)
        );
        let html = page.refused_read_payload(
            &ClipboardAsk::new(
                vec![ClipboardFormat::Html, ClipboardFormat::Text],
                TransferLimits::default(),
            ),
            ClipboardError::Unavailable,
        );
        assert_eq!(html, Ok(Some(TransferPayload::Html("<b>web</b>".into()))));
        let custom = page.refused_read_payload(
            &ClipboardAsk::new(
                vec![ClipboardFormat::Media(mime.clone())],
                TransferLimits::default(),
            ),
            ClipboardError::Unavailable,
        );
        assert_eq!(
            custom,
            Ok(Some(TransferPayload::Custom {
                mime: mime.clone(),
                bytes: Arc::from([7_u8, 8, 9]),
            }))
        );
        let capped = page.refused_read_payload(
            &ClipboardAsk::new(
                vec![ClipboardFormat::Media(mime)],
                TransferLimits::default().with_max_bytes(2),
            ),
            ClipboardError::Unavailable,
        );
        assert_eq!(capped, Err(ClipboardError::TooLarge));
    }
}
