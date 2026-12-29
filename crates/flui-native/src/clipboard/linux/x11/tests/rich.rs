//! Markup, pictures and file lists on the selection: offered beside the text,
//! and read by the formats an ask names.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::hand_over::copy;
use super::{
    AnsweringOwner, Answers, STEP, Written, atom, clipboard, convert, server, silent_owner, targets,
};
use crate::host::{MAX_CHUNK, NativeClipboard, TRANSFER_TIMEOUT};
use flui_platform::capability::{Completion, OwnerScope};
use flui_platform::transfer::data::{Mime, TransferLimits, TransferPayload};
use flui_platform::{
    ClipboardAsk, ClipboardError, ClipboardFormat, ClipboardPayloadRead, ClipboardWrite,
};

const PNG: &str = "image/png";
const URIS: &str = "text/uri-list";

fn media(mime: &str) -> ClipboardFormat {
    ClipboardFormat::Media(Mime::new(mime))
}

fn custom(mime: &str, bytes: &[u8]) -> TransferPayload {
    TransferPayload::Custom {
        mime: Mime::new(mime),
        bytes: Arc::from(bytes),
    }
}

fn html(markup: &str) -> TransferPayload {
    TransferPayload::Html(markup.to_owned())
}

fn ask(formats: &[ClipboardFormat]) -> ClipboardAsk {
    ClipboardAsk::formats_only(formats.to_vec())
}

/// `len` bytes no encoding of text holds.
fn picture(len: usize) -> Vec<u8> {
    (0..len)
        .map(|at| u8::try_from(at % 251).expect("BUG: below 251") | 0x80)
        .collect()
}

/// A copy carries its picture, markup and files to another client beside its
/// text, one longer than a request in chunks; a read takes the first format it
/// asks for that the copy holds, under its own limit, and the application's
/// own read answers the same.
#[test]
fn a_copy_crosses_in_the_format_a_read_asks_for_first() {
    let Some(_server) = server() else {
        return;
    };
    let answers = Answers::new();
    let (owner, reader) = (clipboard(), clipboard());
    let long = picture(3 * MAX_CHUNK + 7);
    copy(
        &owner,
        ClipboardWrite::text("words")
            .with(html("<b>слова</b>"))
            .with(custom(PNG, &long))
            .with(custom(URIS, b"file:///a%20b\r\n")),
    );
    let limit = |max| TransferLimits::default().with_max_bytes(max);
    let len = long.len() as u64;
    let text = || TransferPayload::Text("words".to_owned());
    let (markup, any) = (ClipboardFormat::Html, media("image/webp"));
    let table: [(&str, ClipboardAsk, ClipboardPayloadRead); 12] = [
        (
            "markup",
            ask(&[markup.clone(), ClipboardFormat::Text]),
            Ok(Some(html("<b>слова</b>"))),
        ),
        (
            "the text first",
            ask(&[ClipboardFormat::Text, markup.clone()]),
            Ok(Some(text())),
        ),
        (
            "a list of files",
            ask(&[media(URIS)]),
            Ok(Some(custom(URIS, b"file:///a%20b\r\n"))),
        ),
        (
            "a picture after one the copy lacks",
            ask(&[any.clone(), media(PNG), markup]),
            Ok(Some(custom(PNG, &long))),
        ),
        (
            "a picture of exactly the limit",
            ask(&[media(PNG)]).with_limits(limit(len)),
            Ok(Some(custom(PNG, &long))),
        ),
        (
            "a picture past the limit",
            ask(&[media(PNG)]).with_limits(limit(len - 1)),
            Err(ClipboardError::TooLarge),
        ),
        (
            "a list of files under a limit past what the server counts",
            ask(&[media(URIS)]).with_limits(limit(1 << 32)),
            Ok(Some(custom(URIS, b"file:///a%20b\r\n"))),
        ),
        (
            "a picture under such a limit",
            ask(&[media(PNG)]).with_limits(limit(1 << 32)),
            Ok(Some(custom(PNG, &long))),
        ),
        (
            "a picture under a limit of nothing",
            ask(&[media(PNG)]).with_limits(limit(0)),
            Err(ClipboardError::TooLarge),
        ),
        (
            "a short format past the limit by a byte",
            ask(&[media(URIS)]).with_limits(limit(14)),
            Err(ClipboardError::TooLarge),
        ),
        ("a format the copy lacks", ask(&[any]), Ok(None)),
        ("no format at all", ask(&[]), Ok(None)),
    ];
    for (case, ask, expected) in table {
        for (who, clipboard) in [("another client", &reader), ("the application", &owner)] {
            let read = answers.read_formats(clipboard, ask.clone());
            assert!(read == expected, "{case}, read by {who}");
        }
    }
    assert_eq!(answers.read(&reader).as_deref(), Some("words"));
}

/// What a copy carries is offered under its own names, once each, a type the
/// application wrote itself standing before the text's own form; the next
/// copy offers none of it, and a name no atom can have is left out.
#[test]
fn a_copy_offers_what_it_carries_and_the_next_one_nothing_of_it() {
    let Some(_server) = server() else {
        return;
    };
    let owner = clipboard();
    copy(
        &owner,
        ClipboardWrite::text("words")
            .with(html("<i>words</i>"))
            .with(custom("text/plain", b"plain words"))
            .with(custom(&format!("x/{}", "y".repeat(70_000)), b"never")),
    );
    let offered = targets();
    for name in ["TARGETS", "UTF8_STRING", "text/html", "text/plain"] {
        let target = atom(name);
        assert_eq!(
            offered.iter().filter(|atom| **atom == target).count(),
            1,
            "{name}"
        );
    }
    assert_eq!(
        convert(b"text/html"),
        Some((atom("text/html"), b"<i>words</i>".to_vec()))
    );
    assert_eq!(
        convert(b"text/plain"),
        Some((atom("text/plain"), b"plain words".to_vec()))
    );

    copy(&owner, ClipboardWrite::text("more"));
    assert!(!targets().contains(&atom("text/html")));
    assert_eq!(convert(b"text/html"), None);
    assert_eq!(
        convert(b"text/plain"),
        Some((atom("text/plain"), b"more".to_vec()))
    );
}

/// A picture longer than the transfers may hold together goes out alone.
#[test]
fn a_picture_past_the_transfers_budget_is_served() {
    let Some(_server) = server() else {
        return;
    };
    let owner = clipboard();
    let huge = vec![0_u8; 2 * crate::host::MAX_TEXT + 1];
    copy(
        &owner,
        ClipboardWrite::text("words").with(custom(PNG, &huge)),
    );
    let (kind, _) = convert(PNG.as_bytes()).expect("the picture is not refused");
    assert_eq!(kind, atom("INCR"));
}

/// A read asks an owner for nothing it does not list, and for each format in
/// turn where it lists nothing or lists it as something else; an answer of
/// another type is passed over, one that is no markup is malformed.
#[test]
fn a_read_asks_an_owner_for_what_it_lists() {
    use Written::{Atoms, Bytes, Words};
    const TEXT: &str = "UTF8_STRING";
    const HTML: &str = "text/html";
    const PIXELS: &[u8] = b"\x89PNG";
    let Some(_server) = server() else {
        return;
    };
    let pixels = || Ok(Some(custom(PNG, PIXELS)));
    let words = || Ok(Some(TransferPayload::Text("words".to_owned())));
    type Row = (
        &'static str,
        &'static [(&'static str, Written)],
        ClipboardPayloadRead,
        &'static [&'static str],
    );
    let table: [Row; 8] = [
        (
            "an owner that lists a picture",
            &[
                ("TARGETS", Atoms(&["TARGETS", TEXT, PNG])),
                (PNG, Bytes(PNG, PIXELS)),
            ],
            pixels(),
            &["TARGETS", PNG],
        ),
        (
            "one that lists text alone",
            &[("TARGETS", Atoms(&[TEXT])), (TEXT, Bytes(TEXT, b"words"))],
            words(),
            &["TARGETS", TEXT],
        ),
        (
            "one that lists none of it",
            &[
                ("TARGETS", Atoms(&["PIXMAP"])),
                (TEXT, Bytes(TEXT, b"words")),
            ],
            Ok(None),
            &["TARGETS"],
        ),
        (
            "one that refuses to list",
            &[(PNG, Bytes(PNG, PIXELS))],
            pixels(),
            &["TARGETS", HTML, PNG],
        ),
        (
            "one whose list comes in chunks, and none of them",
            &[("TARGETS", Words("INCR", &[0])), (PNG, Bytes(PNG, PIXELS))],
            pixels(),
            &["TARGETS", HTML, PNG],
        ),
        (
            "one that answers everything with its text",
            &[
                ("TARGETS", Bytes(TEXT, b"words")),
                (HTML, Bytes(TEXT, b"words")),
                (PNG, Words("INTEGER", &[1, 2])),
                (TEXT, Bytes(TEXT, b"words")),
            ],
            words(),
            &["TARGETS", HTML, PNG, TEXT],
        ),
        (
            "markup in UTF-16",
            &[
                ("TARGETS", Atoms(&[HTML])),
                (HTML, Bytes(HTML, b"\xff\xfe<\0p\0>\0")),
            ],
            Ok(Some(html("<p>"))),
            &["TARGETS", HTML],
        ),
        (
            "markup that is no text",
            &[("TARGETS", Atoms(&[HTML])), (HTML, Bytes(HTML, b"\xe9"))],
            Err(ClipboardError::Malformed),
            &["TARGETS", HTML],
        ),
    ];
    for (case, written, expected, asked) in table {
        let owner = AnsweringOwner::start(written);
        let answers = Answers::new();
        let reader = clipboard();
        let formats = [ClipboardFormat::Html, media(PNG), ClipboardFormat::Text];
        assert_eq!(
            answers.read_formats(&reader, ask(&formats)),
            expected,
            "{case}"
        );
        let asked: Vec<_> = asked.iter().map(|name| atom(name)).collect();
        assert_eq!(
            *owner.asked.lock(),
            asked,
            "{case}: what the owner was asked for"
        );
    }
}

/// A read's own limit holds for text as for the other formats, and to the
/// byte: text an owner announces past it is refused before any of it comes,
/// and a value a few bytes past it is refused though the decoded one would
/// fit.
#[test]
fn a_reads_limit_holds_before_the_value_comes_and_to_the_byte() {
    use Written::{Atoms, Bytes, Words};
    const TEXT: &str = "UTF8_STRING";
    const HTML: &str = "text/html";
    let Some(_server) = server() else {
        return;
    };
    let table: [(&[(&str, Written)], u64); 2] = [
        (
            &[("TARGETS", Atoms(&[TEXT])), (TEXT, Words("INCR", &[2048]))],
            1024,
        ),
        (
            &[
                ("TARGETS", Atoms(&[HTML])),
                (HTML, Bytes(HTML, b"\xef\xbb\xbf<p>a\0")),
            ],
            5,
        ),
    ];
    for (written, limit) in table {
        let _owner = AnsweringOwner::start(written);
        let limits = TransferLimits::default().with_max_bytes(limit);
        let ask = ClipboardAsk::new(vec![ClipboardFormat::Html, ClipboardFormat::Text], limits);
        assert_eq!(
            Answers::new().read_formats(&clipboard(), ask),
            Err(ClipboardError::TooLarge),
            "within {limit} bytes"
        );
    }
}

/// A read that asks for nothing X11 has a name for is answered at once: an
/// owner that answers no request is not waited for.
#[test]
fn a_read_for_nothing_waits_for_no_owner() {
    let Some(_server) = server() else {
        return;
    };
    let _silent = silent_owner();
    let reader = clipboard();
    let nameless = format!("image/{}", "x".repeat(usize::from(u16::MAX)));
    for formats in [vec![], vec![media(&nameless)]] {
        let started = Instant::now();
        assert_eq!(
            Answers::new().read_formats(&reader, ask(&formats)),
            Ok(None),
            "{} formats",
            formats.len()
        );
        let took = started.elapsed();
        assert!(took < TRANSFER_TIMEOUT, "the read took {took:?}");
    }
}

/// An owner that announced markup in chunks and then says it has none is
/// read to the end: its chunks come into the property all the same, and the
/// next format is not asked for into it.
#[test]
fn a_transfer_under_way_is_not_refused_after_all() {
    use Written::{Atoms, Bytes, Words};
    const TEXT: &str = "UTF8_STRING";
    const HTML: &str = "text/html";
    let Some(_server) = server() else {
        return;
    };
    let owner = AnsweringOwner::start(&[
        ("TARGETS", Atoms(&[HTML, TEXT])),
        (HTML, Words("INCR", &[0])),
        (TEXT, Bytes(TEXT, b"words")),
    ]);
    assert_eq!(
        Answers::new().read_formats(
            &clipboard(),
            ask(&[ClipboardFormat::Html, ClipboardFormat::Text])
        ),
        Ok(Some(html("")))
    );
    assert_eq!(*owner.asked.lock(), [atom("TARGETS"), atom(HTML)]);
}

/// A text read asks an owner that lists its targets for text alone: one that
/// holds a picture, which may answer whatever it is asked with it, is asked
/// for none, and one that names no charset is read all the same.
#[test]
fn a_text_read_asks_an_owner_for_text_it_lists() {
    use Written::{Atoms, Bytes};
    let Some(_server) = server() else {
        return;
    };
    type Row = (
        &'static [(&'static str, Written)],
        Option<&'static str>,
        &'static [&'static str],
    );
    let table: [Row; 2] = [
        (
            &[
                ("TARGETS", Atoms(&["TARGETS", PNG])),
                ("UTF8_STRING", Bytes("UTF8_STRING", b"no text")),
            ],
            None,
            &["TARGETS"],
        ),
        (
            &[
                ("TARGETS", Atoms(&["text/plain", "STRING"])),
                ("text/plain", Bytes("text/plain", b"plain")),
            ],
            Some("plain"),
            &["TARGETS", "text/plain"],
        ),
    ];
    for (written, expected, asked) in table {
        let owner = AnsweringOwner::start(written);
        let answers = Answers::new();
        assert_eq!(answers.read(&clipboard()).as_deref(), expected);
        let asked: Vec<_> = asked.iter().map(|name| atom(name)).collect();
        assert_eq!(*owner.asked.lock(), asked);
    }
}

/// Reads that want different formats, all sent at once, each get their own.
#[test]
fn reads_of_different_formats_at_once_each_get_their_own() {
    let Some(_server) = server() else {
        return;
    };
    let answers = Answers::new();
    let (owner, reader) = (clipboard(), clipboard());
    let long = picture(2 * MAX_CHUNK);
    copy(
        &owner,
        ClipboardWrite::text("words")
            .with(html("<b>words</b>"))
            .with(custom(PNG, &long)),
    );
    let asks = [
        (ask(&[media(PNG)]), custom(PNG, &long)),
        (ask(&[ClipboardFormat::Html]), html("<b>words</b>")),
        (ask(&[media(PNG)]), custom(PNG, &long)),
        (
            ask(&[ClipboardFormat::Text]),
            TransferPayload::Text("words".to_owned()),
        ),
    ];
    let reads = asks.map(|(ask, expected)| {
        let (completion, answer) = answers.source.pending::<ClipboardPayloadRead>();
        NativeClipboard::read(&reader, ask, answer);
        (completion, expected)
    });
    for (at, (mut read, expected)) in reads.into_iter().enumerate() {
        assert!(
            settled(&answers, &mut read, STEP) == Ok(Some(expected)),
            "read {at}"
        );
    }
}

/// An owner that answers nothing keeps every read waiting on it for one
/// timeout in all, whatever each wants, and the next copy is read whole.
#[test]
fn a_silent_owner_holds_reads_of_every_format_for_one_timeout() {
    let Some(_server) = server() else {
        return;
    };
    let silent = silent_owner();
    let answers = Answers::new();
    let (owner, reader) = (clipboard(), clipboard());
    let started = Instant::now();
    let reads = [media(PNG), ClipboardFormat::Html, ClipboardFormat::Text].map(|format| {
        let (completion, answer) = answers.source.pending::<ClipboardPayloadRead>();
        NativeClipboard::read(&reader, ask(&[format]), answer);
        completion
    });
    for mut read in reads {
        let patience = TRANSFER_TIMEOUT + Duration::from_secs(3);
        assert_eq!(
            settled(&answers, &mut read, patience),
            Err(ClipboardError::Timeout)
        );
    }
    let took = started.elapsed();
    assert!(took < TRANSFER_TIMEOUT * 2, "the reads took {took:?}");
    drop(silent);
    copy(
        &owner,
        ClipboardWrite::text("words").with(html("<b>words</b>")),
    );
    assert_eq!(
        answers.read_formats(&reader, ask(&[ClipboardFormat::Html])),
        Ok(Some(html("<b>words</b>")))
    );
}

/// What `read` is answered with within `patience`.
fn settled(
    answers: &Answers,
    read: &mut Completion<ClipboardPayloadRead>,
    patience: Duration,
) -> ClipboardPayloadRead {
    let deadline = Instant::now() + patience;
    loop {
        let jobs = std::mem::take(&mut *answers.queue.lock());
        let scope = OwnerScope::new(&answers.pending);
        for job in jobs {
            job.run(&scope);
        }
        if let Some(outcome) = read.poll() {
            return outcome.expect("the read is answered, not abandoned");
        }
        assert!(Instant::now() < deadline, "timed out waiting for the read");
        std::thread::sleep(Duration::from_millis(5));
    }
}
