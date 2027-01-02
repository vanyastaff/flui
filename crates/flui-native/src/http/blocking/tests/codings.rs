//! What a request offers and what its answer's coding comes to, over the
//! scripted stack.

use std::collections::VecDeque;
use std::io::Write;

use super::*;

/// `bytes` in gzip, in chunks of `chunk` bytes.
pub(super) fn gzip(bytes: &[u8], chunk: usize) -> VecDeque<Vec<u8>> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    encoder.write_all(bytes).expect("a vector takes every byte");
    let coded = encoder.finish().expect("a vector takes every byte");
    coded.chunks(chunk).map(<[u8]>::to_vec).collect()
}

/// The client offers gzip, whatever the application named, and hands the body
/// decoded under a head that says nothing of the coding. A range is asked for
/// uncoded: it counts the bytes that are sent.
///
/// Red-check: leave `content-length` (it is the coded body's); hand the first
/// chunk's bytes on as they came.
/// ```diff
/// src/http/decoded.rs
/// -        headers.remove(CONTENT_LENGTH);
/// ```
/// ```diff
/// src/http/blocking/body.rs
///                          if encoded_body.peek(1)?.is_empty() {
///                              return Ok(None);
///                          }
/// -                        *self = Self::Member(Box::new(GzDecoder::new(encoded_body)));
/// +                        return Ok(Some(std::mem::take(&mut encoded_body.chunk)));
/// ```
#[test]
fn a_gzip_body_arrives_decoded() {
    let document: Vec<u8> = (0..100_000_u32).flat_map(u32::to_le_bytes).collect();
    for coding in ["gzip", "GZIP", "x-gzip"] {
        let coded = gzip(&document, 1000);
        let length = coded.iter().map(Vec::len).sum::<usize>().to_string();
        let reply = Reply::new(200, Body::Sent(coded))
            .header("content-encoding", coding)
            .header("content-length", &length)
            .header("content-type", "text/plain");
        let named = get("https://example.test/a").header(
            HeaderName::try_new("Accept-Encoding").expect("a token"),
            HeaderValue::try_new("br").expect("a value"),
        );
        let (response, counters) = answer(reply, named);
        let response = response.expect("the stack answers");
        assert_eq!(text(&response, "content-encoding"), None);
        assert_eq!(text(&response, "content-length"), None);
        assert_eq!(text(&response, "content-type"), Some("text/plain"));
        let body = block_on(response.into_body().into_bytes()).expect("the body arrives");
        assert!(body == document, "{coding}: {} bytes", body.len());
        let sent = counters.sent.lock();
        let offered: Vec<&[u8]> = sent[0]
            .headers
            .iter()
            .filter(|(name, _)| name.as_str() == "accept-encoding")
            .map(|(_, value)| value.as_bytes())
            .collect();
        assert_eq!(offered, [b"gzip"]);
    }

    let range = get("https://example.test/a").header(
        HeaderName::try_new("range").expect("a token"),
        HeaderValue::try_new("bytes=0-7").expect("a value"),
    );
    let (response, counters) = answer(Reply::new(206, Body::Chunks(1)), range);
    assert_eq!(response.map(|response| response.status().as_u16()), Ok(206));
    let sent = counters.sent.lock();
    assert_eq!(
        sent[0]
            .headers
            .get("accept-encoding")
            .and_then(HeaderValue::to_str),
        Some("identity")
    );
}

/// How a coded body can go wrong: none of it, bytes that are no gzip, one cut
/// short, a connection lost inside it, and a coding nobody offered, which
/// arrives as it was sent under the head that names it.
///
/// Red-check: report the decoder's end of input for a lost connection.
/// ```diff
/// src/http/blocking/body.rs
/// -                                let failure = decoder.get_mut().failure.take();
/// +                                let failure = None::<HttpError>;
/// ```
#[test]
fn a_broken_gzip_body_fails_where_it_breaks() {
    let coded = |body: Body| {
        let reply = Reply::new(200, body).header("content-encoding", "gzip");
        let (response, _) = answer(reply, get("https://example.test/a"));
        block_on(response.expect("the head arrives").into_body().into_bytes())
    };
    assert_eq!(coded(Body::Chunks(0)), Ok(Vec::new()));
    let broken = |body: Result<Vec<u8>, HttpError>| matches!(&body, Err(HttpError::Protocol { detail }) if detail.contains("gzip"));
    assert!(broken(coded(Body::Chunks(2))));
    let mut cut = gzip(b"a document", 4);
    cut.pop_back();
    assert!(broken(coded(Body::Sent(cut.clone()))));
    assert_eq!(
        coded(Body::Lost(cut)),
        Err(HttpError::Protocol {
            detail: "lost".to_owned()
        })
    );

    let brotli = Reply::new(200, Body::Chunks(1))
        .header("content-encoding", "br")
        .header("content-length", "8");
    let (response, _) = answer(brotli, get("https://example.test/a"));
    let response = response.expect("the head arrives");
    assert_eq!(text(&response, "content-encoding"), Some("br"));
    assert_eq!(text(&response, "content-length"), Some("8"));
    assert_eq!(block_on(response.into_body().into_bytes()), Ok(vec![7; 8]));
}

/// A gzip body that goes on decoding to nothing fails: no limit of the
/// reader's would end it.
///
/// Red-check: read on until something is decoded (every chunk is read).
/// ```diff
/// src/http/blocking/body.rs
/// -                if self.quiet > EMPTY {
/// +                if false {
/// ```
#[test]
fn a_gzip_body_of_nothing_without_end_is_cut_off() {
    let empty_members: Vec<u8> = gzip(b"", 1000).into_iter().flatten().collect();
    // A member's head, then stored blocks of no bytes, none of them the last.
    let head = &empty_members[..10];
    let empty_blocks = [head, &[0, 0, 0, 0xff, 0xff].repeat(1000)].concat();
    for (first, again) in [
        (empty_members.clone(), empty_members.repeat(1000)),
        (empty_blocks.clone(), empty_blocks[head.len()..].to_vec()),
    ] {
        let mut sent = VecDeque::from([first]);
        sent.extend(std::iter::repeat_n(again, 1000));
        let chunks = sent.len();
        let reply = Reply::new(200, Body::Sent(sent)).header("content-encoding", "gzip");
        let (response, counters) = answer(reply, get("https://example.test/a"));
        let body = response.expect("the head arrives").into_body();
        assert_eq!(
            block_on(body.into_bytes()),
            Err(HttpError::Protocol {
                detail: "the gzip body decodes to nothing".to_owned()
            })
        );
        let read = counters.read.load(AtomicOrdering::SeqCst);
        assert!(read < chunks, "{read} of {chunks} chunks were read");
    }
}

/// A system that decodes hands a body on under a head that says nothing of its
/// coding nor of the length it was sent in, which is the longer one for a short
/// document; one it does not decode keeps both. It offers its own codings,
/// except where the bytes sent are counted.
///
/// Red-check: hold a decoded body to the length the head gave (it is cut off).
/// ```diff
/// src/http/blocking/body.rs
/// +        wire.left = length;
///          if coding_offer == CodingOffer::BySystem && describe_by_system(headers) {
/// ```
#[test]
fn a_system_that_decodes_hands_on_what_it_does_not() {
    let range = get("https://example.test/a").header(
        HeaderName::try_new("range").expect("a token"),
        HeaderValue::try_new("bytes=0-7").expect("a value"),
    );
    for (request, coding, length, left, offered) in [
        (get("https://example.test/a"), "gzip", "28", None, None),
        (range, "br", "3", None, Some("identity")),
        (
            get("https://example.test/a"),
            "aws-chunked",
            "8",
            Some("aws-chunked"),
            None,
        ),
        (get("https://example.test/a"), "identity", "8", None, None),
    ] {
        let reply = Reply::new(200, Body::Chunks(1))
            .header("content-encoding", coding)
            .header("content-length", length);
        let (stack, counters) = Scripted::answering(move |_| Ok(reply.clone()));
        let http = Http::new(Arc::new(BlockingClient::new(Decoding(stack), None)));
        let response = block_on(http.send(request)).expect("the stack answers");
        assert_eq!(text(&response, "content-encoding"), left, "{coding}");
        assert_eq!(
            text(&response, "content-length"),
            (length == "8").then_some(length),
            "{coding}"
        );
        assert_eq!(block_on(response.into_body().into_bytes()), Ok(vec![7; 8]));
        let sent = counters.sent.lock();
        assert_eq!(
            sent[0]
                .headers
                .get("accept-encoding")
                .and_then(HeaderValue::to_str),
            offered
        );
    }
}

/// The limit counts decoded bytes, and a body that decodes past it ends there:
/// a small one that stands for a great deal is not decoded first.
///
/// Red-check: decode the whole body before any of it is handed on.
/// ```diff
/// src/http/blocking/body.rs
/// -                        match decoder.read(&mut chunk) {
/// +                        match decoder.read_to_end(&mut chunk) {
/// ```
#[test]
fn a_gzip_body_that_swells_past_the_limit_is_cut_off() {
    let coded = gzip(&vec![0_u8; 64 * 1024 * 1024], 16 * 1024);
    let chunks = coded.len();
    let reply = Reply::new(200, Body::Sent(coded)).header("content-encoding", "gzip");
    let request = get("https://example.test/a").body_limit(1024 * 1024);
    let (response, counters) = answer(reply, request);
    assert_eq!(
        block_on(response.expect("the head arrives").into_body().into_bytes()),
        Err(HttpError::TooLarge { limit: 1024 * 1024 })
    );
    eventually("the connection is let go", || {
        counters.closed.load(AtomicOrdering::SeqCst) == 1
    });
    let read = counters.read.load(AtomicOrdering::SeqCst);
    assert!(
        (1..chunks).contains(&read),
        "{read} of {chunks} coded chunks were read"
    );
}

/// A gzip body may be several members one after another, and be padded past
/// the last; a chunk may end anywhere, between a member's bytes and the next
/// one's too.
///
/// Red-check: stop at the first member's end (the second document is lost);
/// read the padding as a member (the body is broken).
/// ```diff
/// src/http/blocking/body.rs
/// -                                if encoded_body.peek(MAGIC.len())? != MAGIC {
/// +                                if true {
/// ```
/// ```diff
/// src/http/blocking/body.rs
/// -                                if encoded_body.peek(MAGIC.len())? != MAGIC {
/// +                                if encoded_body.peek(1)?.is_empty() {
/// ```
#[test]
fn a_gzip_body_is_every_member_of_it() {
    for chunk in [1, 7, 1000] {
        let mut coded: Vec<u8> = Vec::new();
        for document in [b"one ".as_slice(), b"", b"two"] {
            coded.extend(gzip(document, 1000).into_iter().flatten());
        }
        coded.extend([0; 5]);
        let sent = coded.chunks(chunk).map(<[u8]>::to_vec).collect();
        let reply = Reply::new(200, Body::Sent(sent)).header("content-encoding", "gzip");
        let (response, _) = answer(reply, get("https://example.test/a"));
        let body = response.expect("the head arrives").into_body();
        assert_eq!(
            block_on(body.into_bytes()),
            Ok(b"one two".to_vec()),
            "in chunks of {chunk}"
        );
    }
}

/// A coding the client did not ask for is part of what is stored: a part of a
/// gzip file, and a body in two codings, arrive as they were sent, under the
/// head that names them. An `identity` names none, and is left out.
///
/// Red-check: decode whatever says gzip (a part from the middle of a file is
/// broken).
/// ```diff
/// src/http/blocking/body.rs
/// -        if coding_offer == CodingOffer::Gzip && coding_of(headers) == Coding::Gzip {
/// +        if coding_of(headers) == Coding::Gzip {
/// ```
#[test]
fn a_coding_nobody_offered_is_left_in_place() {
    let range = get("https://example.test/a.gz").header(
        HeaderName::try_new("range").expect("a token"),
        HeaderValue::try_new("bytes=8-15").expect("a value"),
    );
    let whole = get("https://example.test/a");
    for (request, status, codings, left) in [
        (range, 206, ["gzip"].as_slice(), ["gzip"].as_slice()),
        (whole.clone(), 200, &["gzip", "br"], &["gzip", "br"]),
        (whole, 200, &["identity"], &[]),
    ] {
        let mut reply = Reply::new(status, Body::Chunks(1)).header("content-length", "8");
        for coding in codings {
            reply = reply.header("content-encoding", coding);
        }
        let (response, _) = answer(reply, request);
        let response = response.expect("the head arrives");
        let named: Vec<_> = response
            .headers()
            .iter()
            .filter(|(name, _)| name.as_str() == "content-encoding")
            .filter_map(|(_, value)| value.to_str())
            .collect();
        assert_eq!(named, left);
        assert_eq!(text(&response, "content-length"), Some("8"));
        assert_eq!(block_on(response.into_body().into_bytes()), Ok(vec![7; 8]));
    }
}

/// A body that ends before the length its head gave is cut off, coded or not,
/// whatever its stack makes of it.
#[test]
fn a_body_shorter_than_its_length_is_cut_off() {
    let coded = gzip(b"a document", 1000);
    let length = coded.iter().map(Vec::len).sum::<usize>() + 4;
    for reply in [
        Reply::new(200, Body::Chunks(2)).header("content-length", "20"),
        Reply::new(200, Body::Sent(coded))
            .header("content-encoding", "gzip")
            .header("content-length", &length.to_string()),
    ] {
        let (response, _) = answer(reply, get("https://example.test/a"));
        let body = response.expect("the head arrives").into_body();
        assert_eq!(
            block_on(body.into_bytes()),
            Err(HttpError::Protocol {
                detail: "the body ended 4 bytes before its length".to_owned()
            })
        );
    }
}
