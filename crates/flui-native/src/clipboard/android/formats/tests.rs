//! The order of formats, their limits, and a provider that does not answer.

use std::sync::atomic::{AtomicUsize, Ordering};

use flui_foundation::sync::{CrossThreadCondvar, CrossThreadMutex};

use super::*;

const PNG: &str = "image/png";
const PDF: &str = "application/pdf";

/// How a clip's provider answers a read of bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Provider {
    /// At once.
    Answers,
    /// Once the read is cancelled.
    LetsGo,
    /// Not before the test opens the gate, whatever is cancelled.
    Holds,
    /// By a refusal, whatever it is asked for.
    Refuses,
    /// By a panic.
    Panics,
}

/// What a clip's provider was asked, and what holds it.
#[derive(Debug, Default)]
struct Provided {
    asked: CrossThreadMutex<Vec<(String, u64)>>,
    /// The limit the clip's own text was asked under.
    text_limit: CrossThreadMutex<Option<u64>>,
    /// Whether the provider may answer.
    open: CrossThreadMutex<bool>,
    opened: CrossThreadCondvar,
    cancelled: AtomicUsize,
}

impl Provided {
    fn open(&self) {
        *self.open.lock() = true;
        self.opened.notify_all();
    }

    fn wait(&self) {
        let mut open = self.open.lock();
        while !*open {
            self.opened.wait(&mut open);
        }
    }
}

/// A clip of the given parts.
struct Clip {
    text: Option<&'static str>,
    html: Option<&'static str>,
    uris: &'static [&'static str],
    /// Whether this application copied it.
    own: bool,
    /// The types its provider gives, with their bytes.
    media: &'static [(&'static str, &'static [u8])],
    provider: Provider,
    provided: Arc<Provided>,
}

impl Clip {
    fn new() -> Self {
        Self {
            text: None,
            html: None,
            uris: &[],
            own: false,
            media: &[],
            provider: Provider::Answers,
            provided: Arc::default(),
        }
    }

    /// What a browser copies with a picture: its address, the markup around
    /// it, and the picture.
    fn picture() -> Self {
        Self {
            text: Some("https://flui.dev/a.png"),
            html: Some("<img>"),
            uris: &["content://web/1"],
            media: &[(PNG, b"picture")],
            ..Self::new()
        }
    }
}

fn within<T>(whole: Option<T>, len: usize, limit: u64) -> ClipReply<T> {
    match whole {
        None => ClipReply::Absent,
        Some(_) if len as u64 > limit => ClipReply::Past(len as u64),
        Some(whole) => ClipReply::Whole(whole),
    }
}

impl PrimaryClip for Clip {
    fn text(&self, limit: u64) -> ClipReply<String> {
        *self.provided.text_limit.lock() = Some(limit);
        let text = self.text.map(str::to_owned);
        within(text, self.text.map_or(0, str::len), limit)
    }

    fn html(&self, limit: u64) -> ClipReply<String> {
        let html = self.html.map(str::to_owned);
        within(html, self.html.map_or(0, str::len), limit)
    }

    fn uris(&self, limit: u64) -> ClipReply<Vec<String>> {
        let uris: Vec<String> = self.uris.iter().map(|&uri| uri.to_owned()).collect();
        let len = uris.iter().map(|uri| uri.len() + 2).sum();
        within((!uris.is_empty()).then_some(uris), len, limit)
    }

    fn content(&self) -> Content {
        if !self.uris.iter().any(|uri| uri.starts_with("content:")) {
            Content::None
        } else if self.own {
            Content::Own
        } else {
            Content::Foreign
        }
    }

    fn bytes(&self, mime: &Mime, limit: u64) -> ClipReply<Vec<u8>> {
        self.provided
            .asked
            .lock()
            .push((mime.as_str().to_owned(), limit));
        match self.provider {
            Provider::Answers => {}
            Provider::LetsGo | Provider::Holds => self.provided.wait(),
            Provider::Refuses => return ClipReply::Failed,
            Provider::Panics => panic!("the provider's binding failed"),
        }
        let bytes = self.media.iter().find(|(held, _)| *held == mime.as_str());
        within(
            bytes.map(|(_, bytes)| bytes.to_vec()),
            bytes.map_or(0, |(_, bytes)| bytes.len()),
            limit,
        )
    }

    fn cancel(&self) {
        self.provided.cancelled.fetch_add(1, Ordering::SeqCst);
        if self.provider == Provider::LetsGo {
            self.provided.open();
        }
    }
}

fn media(mime: &str) -> ClipboardFormat {
    ClipboardFormat::Media(Mime::new(mime))
}

fn custom(mime: &str, bytes: &[u8]) -> TransferPayload {
    TransferPayload::Custom {
        mime: Mime::new(mime),
        bytes: Arc::from(bytes),
    }
}

fn ask<const N: usize>(formats: [ClipboardFormat; N]) -> ClipboardAsk {
    ClipboardAsk::new(formats.to_vec(), TransferLimits::default())
}

/// What `read` is answered with, on whichever thread.
fn answer(read: PayloadRead) -> ClipboardPayloadRead {
    let reader = match read {
        PayloadRead::Found(found) => return found,
        PayloadRead::Elsewhere(reader) => reader,
    };
    let (pending_reply, answered) = PendingReply::to_waiter();
    drop(reader.send(pending_reply));
    answered.recv_timeout(LONG).expect("the read is answered")
}

/// Longer than any answer takes.
const LONG: Duration = Duration::from_secs(30);
/// Long enough for the reader's thread to have asked.
const SHORT: Duration = Duration::from_millis(50);

fn read(clip: Clip, formats: &[ClipboardFormat]) -> ClipboardPayloadRead {
    let ask = ClipboardAsk::new(formats.to_vec(), TransferLimits::default());
    answer(Readers::default().read(clip, &ask))
}

/// A read answers the first format of its list that the clip holds, whoever
/// gives it, and the provider is asked in the list's order and no further.
#[test]
fn a_read_answers_the_first_format_the_clip_holds() {
    let cases: [(&[ClipboardFormat], Option<TransferPayload>, &[&str]); 8] = [
        (
            &[media(PNG), ClipboardFormat::Html, ClipboardFormat::Text],
            Some(custom(PNG, b"picture")),
            &[PNG],
        ),
        (
            &[media(PDF), ClipboardFormat::Html, media(PNG)],
            Some(TransferPayload::Html("<img>".to_owned())),
            &[PDF],
        ),
        (
            &[media(PDF), media(PNG)],
            Some(custom(PNG, b"picture")),
            &[PDF, PNG],
        ),
        (
            &[ClipboardFormat::Html, media(PNG)],
            Some(TransferPayload::Html("<img>".to_owned())),
            &[],
        ),
        (
            &[ClipboardFormat::Text, media(PNG)],
            Some(TransferPayload::Text("https://flui.dev/a.png".to_owned())),
            &[],
        ),
        (
            &[media("text/uri-list"), media(PNG)],
            Some(custom("text/uri-list", b"content://web/1\r\n")),
            &[],
        ),
        (&[media(PDF)], None, &[PDF]),
        (&[], None, &[]),
    ];
    for (formats, expected, asked) in cases {
        let clip = Clip::picture();
        let provided = Arc::clone(&clip.provided);
        assert_eq!(read(clip, formats), Ok(expected), "{formats:?}");
        let types: Vec<String> = std::mem::take(&mut *provided.asked.lock())
            .into_iter()
            .map(|(mime, _)| mime)
            .collect();
        assert_eq!(types, asked, "{formats:?}");
    }
}

/// A clip without a `content:` URI has no provider to ask: a picture is
/// looked for nowhere, and the next format answers.
#[test]
fn a_clip_without_content_asks_no_provider() {
    let clip = Clip {
        text: Some("words"),
        uris: &["https://flui.dev"],
        provider: Provider::Holds,
        ..Clip::new()
    };
    assert_eq!(
        read(clip, &[media(PNG), ClipboardFormat::Text]),
        Ok(Some(TransferPayload::Text("words".to_owned())))
    );
}

/// What is past the read's limit is refused with its size, in the clip and
/// behind a provider, and the next format does not stand in for it.
#[test]
fn a_format_past_the_limit_is_refused() {
    let limits = TransferLimits::default().with_max_bytes(4);
    for first in [
        ClipboardFormat::Text,
        ClipboardFormat::Html,
        media("text/uri-list"),
        media(PNG),
    ] {
        let clip = Clip::picture();
        let provided = Arc::clone(&clip.provided);
        let ask = ClipboardAsk::new(vec![first.clone(), ClipboardFormat::Text], limits);
        assert_eq!(
            answer(Readers::default().read_within(clip, &ask, LONG)),
            Err(ClipboardError::TooLarge),
            "{first:?}"
        );
        for (_, limit) in provided.asked.lock().iter() {
            assert_eq!(*limit, 4, "the provider's read stops at the limit");
        }
    }
}

/// Text is copied out of the clip up to the clipboard's own limit, however
/// much more the read allows.
#[test]
fn text_keeps_the_clipboards_limit() {
    let clip = Clip::picture();
    let provided = Arc::clone(&clip.provided);
    let limits = TransferLimits::default().with_max_bytes(u64::MAX);
    let ask = ClipboardAsk::new(vec![ClipboardFormat::Text], limits);
    answer(Readers::default().read(clip, &ask)).expect("the text");
    let limit = *provided.text_limit.lock();
    assert_eq!(limit, Some(MAX_TEXT as u64));
}

/// A provider that refuses costs the read its format alone: the next one the
/// clip holds answers, and where there is none the read failed, which is not
/// the answer of a clip that holds nothing of it.
#[test]
fn a_format_that_fails_gives_way_to_the_next() {
    let refusing = || Clip {
        provider: Provider::Refuses,
        ..Clip::picture()
    };
    assert_eq!(
        read(refusing(), &[media(PNG), ClipboardFormat::Text]),
        Ok(Some(TransferPayload::Text(
            "https://flui.dev/a.png".to_owned()
        )))
    );
    let empty = Clip {
        text: None,
        ..refusing()
    };
    assert_eq!(
        read(empty, &[media(PNG), ClipboardFormat::Text]),
        Err(ClipboardError::Unavailable)
    );
}

/// The clipboard's thread has its read back while the provider is still to
/// answer, and the one who asked is answered when it does.
#[test]
fn a_provider_holds_none_of_the_clipboards_requests() {
    let clip = Clip {
        provider: Provider::Holds,
        ..Clip::picture()
    };
    let provided = Arc::clone(&clip.provided);
    let reading = Readers::default().read_within(clip, &ask([media(PNG)]), LONG);
    assert!(
        matches!(reading, PayloadRead::Elsewhere(_)),
        "the read goes on elsewhere"
    );
    provided.open();
    assert_eq!(answer(reading), Ok(Some(custom(PNG, b"picture"))));
}

/// What this application copied itself is read at the read's turn: the next
/// copy removes its files.
#[test]
fn an_own_picture_is_read_before_the_next_request() {
    let clip = Clip {
        own: true,
        ..Clip::picture()
    };
    match Readers::default().read(clip, &ask([media(PNG)])) {
        PayloadRead::Found(found) => assert_eq!(found, Ok(Some(custom(PNG, b"picture")))),
        PayloadRead::Elsewhere(_) => panic!("the read outlives its turn"),
    }
}

/// A provider that does not answer costs the read its time: the read is
/// refused, the provider's read is cancelled, and the thread it held is free
/// again.
#[test]
fn a_provider_that_does_not_answer_is_cancelled() {
    let readers = Readers::default();
    let clip = Clip {
        provider: Provider::LetsGo,
        ..Clip::picture()
    };
    let provided = Arc::clone(&clip.provided);
    let ask = ask([media(PNG), ClipboardFormat::Text]);
    assert_eq!(
        answer(readers.read_within(clip, &ask, SHORT)),
        Err(ClipboardError::Timeout)
    );
    // The cancellation alone lets the reader go.
    wait_for_readers(&readers, 0);
    assert_eq!(provided.cancelled.load(Ordering::SeqCst), 1);
}

fn wait_for_readers(readers: &Readers, expected: usize) {
    let deadline = std::time::Instant::now() + LONG;
    while Arc::strong_count(&readers.running) != expected + 1 {
        assert!(std::time::Instant::now() < deadline, "{readers:?}");
        std::thread::yield_now();
    }
}

/// Providers that never let go hold the threads they were asked on, up to
/// [`MAX_TRANSFERS`]; a read past them is refused without another thread,
/// what is in the clip is read all the same, and a thread that comes back
/// serves again.
#[test]
fn providers_that_never_let_go_hold_so_many_threads_and_no_more() {
    let readers = Readers::default();
    let held: Vec<Arc<Provided>> = (0..MAX_TRANSFERS)
        .map(|_| {
            let clip = Clip {
                provider: Provider::Holds,
                ..Clip::picture()
            };
            let provided = Arc::clone(&clip.provided);
            let ask = ask([media(PNG)]);
            assert_eq!(
                answer(readers.read_within(clip, &ask, Duration::from_millis(1))),
                Err(ClipboardError::Timeout)
            );
            provided
        })
        .collect();
    let next = Clip::picture();
    let asked = Arc::clone(&next.provided);
    let picture = ask([media(PNG)]);
    assert_eq!(
        answer(readers.read_within(next, &picture, LONG)),
        Err(ClipboardError::Unavailable)
    );
    assert!(asked.asked.lock().is_empty());
    assert_eq!(
        answer(readers.read_within(Clip::picture(), &ask([ClipboardFormat::Html]), LONG)),
        Ok(Some(TransferPayload::Html("<img>".to_owned())))
    );

    held[0].open();
    wait_for_readers(&readers, MAX_TRANSFERS - 1);
    assert_eq!(
        answer(readers.read_within(Clip::picture(), &picture, LONG)),
        Ok(Some(custom(PNG, b"picture")))
    );
    for provided in &held {
        provided.open();
    }
    wait_for_readers(&readers, 0);
}

/// A reader that panics answers at once that nothing could be read, and
/// gives its thread's place back.
#[test]
fn a_reader_that_panics_frees_its_place() {
    let readers = Readers::default();
    let clip = Clip {
        provider: Provider::Panics,
        ..Clip::picture()
    };
    let ask = ask([media(PNG)]);
    assert_eq!(
        answer(readers.read_within(clip, &ask, LONG)),
        Err(ClipboardError::Unavailable)
    );
    wait_for_readers(&readers, 0);
}

/// A write describes what its clip holds, in the order an application that
/// pastes looks: text and markup in it, then the URIs, a `file:` one, local or not, which
/// Android lets out of no process, left out. A picture is not in the clip.
#[test]
fn a_clip_is_described_by_what_it_holds() {
    let uris =
        "https://flui.dev\r\nfile:///data/private\r\nFILE://host/share/a\r\ncontent://a/1\r\n";
    let (parts, media) = parts_of(
        "words".to_owned(),
        vec![
            custom(PNG, b"first"),
            custom("text/uri-list", uris.as_bytes()),
            TransferPayload::Html("<b>words</b>".to_owned()),
            custom(PNG, b"last"),
        ],
    );
    assert_eq!(
        parts,
        ClipParts {
            mime_types: ["text/plain", "text/html", "text/uri-list"]
                .map(str::to_owned)
                .to_vec(),
            text: Some("words".to_owned()),
            html: Some("<b>words</b>".to_owned()),
            uris: vec!["https://flui.dev".to_owned(), "content://a/1".to_owned()],
        }
    );
    assert_eq!(media, [(Mime::new(PNG), Arc::from(&b"last"[..]))]);
}

/// An empty text beside something else makes no item of its own, and one
/// alone clears the clipboard's text as a copy of nothing.
#[test]
fn an_empty_text_stands_only_alone() {
    let (alone, _) = parts_of(String::new(), Vec::new());
    assert_eq!(alone.text.as_deref(), Some(""));
    assert_eq!(alone.mime_types, ["text/plain"]);
    let local = custom("text/uri-list", b"file:///data/private\r\n");
    assert_eq!(
        parts_of(String::new(), vec![local]),
        (ClipParts::default(), Vec::new()),
        "a list Android lets out nothing of is not an empty text"
    );
    let (beside, media) = parts_of(String::new(), vec![custom(PNG, b"picture")]);
    assert_eq!(beside, ClipParts::default());
    assert_eq!(media.len(), 1);
}
