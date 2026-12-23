//! How a byte transport frames the protocol (ADR-0238 §2): lines of at most a reader's limit,
//! and binary payloads behind a header of a mark, their id and length, each a little-endian `u64`,
//! refused when it announces more than the reader takes.

use flui_protocol::framing::{BlobHeader, BlobId, Frame, FrameReader, FramingError};

#[test]
fn a_payload_header_round_trips_and_refuses_what_the_reader_does_not_take() {
    let header = BlobHeader::new(BlobId::new(3), 0x0102_0304);
    let bytes = header.encode();
    assert_eq!(bytes.len(), BlobHeader::SIZE);
    assert_eq!(bytes[0], BlobHeader::MARK);
    assert_eq!(
        &bytes[1..9],
        &3_u64.to_le_bytes(),
        "after the mark comes the id, little-endian"
    );
    assert_eq!(
        &bytes[9..],
        &0x0102_0304_u64.to_le_bytes(),
        "then the length"
    );

    let table: &[(&str, BlobHeader, u64, Result<BlobHeader, FramingError>)] = &[
        ("within the limit", header, 1 << 30, Ok(header)),
        ("exactly the limit", header, 0x0102_0304, Ok(header)),
        (
            "one byte over the limit",
            header,
            0x0102_0303,
            Err(FramingError::PayloadTooLong {
                len: 0x0102_0304,
                max_len: 0x0102_0303,
            }),
        ),
        (
            "a length no reader could allocate",
            BlobHeader::new(BlobId::new(1), u64::MAX),
            1 << 30,
            Err(FramingError::PayloadTooLong {
                len: u64::MAX,
                max_len: 1 << 30,
            }),
        ),
        (
            "payload 0, which no sender uses",
            BlobHeader::new(BlobId::new(0), 4),
            1 << 30,
            Err(FramingError::ZeroId),
        ),
    ];
    for (case, header, max_len, expected) in table {
        assert_eq!(
            BlobHeader::decode(&header.encode(), *max_len),
            *expected,
            "{case}"
        );
    }
}

#[test]
fn the_exit_on_disconnect_switch_is_exactly_one() {
    for (value, on) in [
        ("1", true),
        ("0", false),
        ("", false),
        ("true", false),
        (" 1", false),
    ] {
        assert_eq!(
            flui_protocol::launch::exit_on_disconnect(value),
            on,
            "{value:?}"
        );
    }
    assert_ne!(flui_protocol::launch::EXIT_DISCONNECTED, 0);
    assert_ne!(flui_protocol::launch::EXIT_DISCONNECTED, 101);
}

/// A case's name, the pushes, the lines taken after the last one, and whether the reader
/// refused a line as too long.
type Case<'a> = (&'a str, &'a [&'a [u8]], &'a [&'a [u8]], bool);

#[test]
fn a_line_reader_takes_whole_lines_however_the_bytes_arrive() {
    // Every reader here takes lines of at most 8 bytes.
    let table: &[Case<'_>] = &[
        ("one line", &[b"abc\n"], &[b"abc"], false),
        ("two in one read", &[b"a\nb\n"], &[b"a", b"b"], false),
        ("one over two reads", &[b"ab", b"c\n"], &[b"abc"], false),
        (
            "a carriage return is dropped",
            &[b"abc\r\n"],
            &[b"abc"],
            false,
        ),
        ("an empty line", &[b"\n"], &[b""], false),
        ("a line not yet ended", &[b"abc"], &[], false),
        ("exactly the limit", &[b"12345678\n"], &[b"12345678"], false),
        (
            "exactly the limit with CRLF",
            &[b"12345678\r\n"],
            &[b"12345678"],
            false,
        ),
        (
            "exactly the limit with split CRLF",
            &[b"12345678\r", b"\n"],
            &[b"12345678"],
            false,
        ),
        ("over the limit, ended", &[b"123456789\n"], &[], true),
        ("over the limit with CRLF", &[b"123456789\r\n"], &[], true),
        (
            "limit plus bare CR followed by non-LF",
            &[b"12345678\r", b"x\n"],
            &[],
            true,
        ),
        (
            "over the limit, not yet ended",
            &[b"1234", b"56789"],
            &[],
            true,
        ),
        (
            "a line before a long one",
            &[b"ok\n123456789012"],
            &[b"ok"],
            true,
        ),
    ];
    for (case, pushes, lines, too_long) in table {
        let mut reader = flui_protocol::framing::LineReader::new(8);
        let mut taken = Vec::new();
        let mut refused = false;
        for push in *pushes {
            reader.push(push);
            loop {
                match reader.next_line() {
                    Ok(Some(line)) => taken.push(line),
                    Ok(None) => break,
                    Err(error) => {
                        assert_eq!(error, FramingError::LineTooLong { max_len: 8 }, "{case}");
                        refused = true;
                        break;
                    }
                }
            }
        }
        let expected: Vec<Vec<u8>> = lines.iter().map(|line| line.to_vec()).collect();
        assert_eq!(taken, expected, "{case}: lines");
        assert_eq!(refused, *too_long, "{case}: refused as too long");
    }
}

fn header(id: u64, len: u64) -> Vec<u8> {
    BlobHeader::new(BlobId::new(id), len).encode().to_vec()
}

fn line(text: &str) -> Frame {
    Frame::Line(text.as_bytes().to_vec())
}

fn payload(id: u64, bytes: &[u8]) -> Frame {
    Frame::Payload {
        id: BlobId::new(id),
        bytes: bytes.to_vec(),
    }
}

/// Lines and payloads come out in the order they were written, whatever a payload holds (a
/// newline, another header) and however the reads cut the stream.
#[test]
fn a_frame_reader_tells_payloads_from_lines_however_the_bytes_arrive() {
    let written = [
        line(r#"{"id":1}"#),
        payload(1, b"a\nb\0c"),
        payload(2, b""),
        line(r#"{"id":2}"#),
        payload(3, &header(4, 9)),
        line(r#"{"id":3}"#),
    ];
    let stream: Vec<u8> = written
        .iter()
        .cloned()
        .flat_map(|frame| frame.into_runs().concat())
        .collect();
    for step in 1..=stream.len() {
        let mut reader = FrameReader::new(32, 32);
        let mut read = Vec::new();
        for chunk in stream.chunks(step) {
            reader.push(chunk);
            while let Some(frame) = reader
                .next_frame()
                .expect("every frame is within the limits")
            {
                read.push(frame);
            }
        }
        assert_eq!(read, written, "read {step} bytes at a time");
        assert_eq!(reader.buffered(), 0, "read {step} bytes at a time");
    }
}

/// What was read of a frame is counted until the frame is taken, a payload's bytes once its header
/// was read: a connection that ends with some left was cut inside a frame.
#[test]
fn a_frame_reader_counts_what_it_holds_of_a_frame_cut_short() {
    let mut reader = FrameReader::new(32, 32);
    let whole = payload(1, b"abcdef").into_runs().concat();
    let header_len = whole.len() - 6;
    reader.push(&whole[..header_len + 2]);
    assert_eq!(reader.buffered(), header_len + 2, "nothing was taken yet");
    assert_eq!(reader.next_frame(), Ok(None));
    assert_eq!(reader.buffered(), 2, "the payload's bytes that came");
    reader.push(b"cd");
    assert_eq!(reader.buffered(), 4, "and those not looked at yet");
    reader.push(b"ef{}");
    assert_eq!(reader.next_frame(), Ok(Some(payload(1, b"abcdef"))));
    assert_eq!(reader.buffered(), 2, "the line after it has no end yet");
}

/// A payload past the limit is refused from its header, before a byte of it is taken, and the
/// stream stays refused; the frames before it were handed over.
#[test]
fn a_frame_reader_refuses_a_payload_from_its_header() {
    let refused: &[(&str, Vec<u8>, FramingError)] = &[
        (
            "longer than the limit",
            header(1, 33),
            FramingError::PayloadTooLong {
                len: 33,
                max_len: 32,
            },
        ),
        ("payload 0", header(0, 4), FramingError::ZeroId),
        (
            "a line longer than the limit",
            b"{\"id\":\"0123456789\"}".to_vec(),
            FramingError::LineTooLong { max_len: 8 },
        ),
    ];
    for (case, bytes, error) in refused {
        let mut reader = FrameReader::new(8, 32);
        reader.push(b"{}\n");
        reader.push(bytes);
        assert_eq!(reader.next_frame(), Ok(Some(line("{}"))), "{case}");
        assert_eq!(reader.next_frame(), Err(*error), "{case}");
        reader.push(b"{}\n");
        assert_eq!(reader.next_frame(), Err(*error), "{case}: it stays refused");
    }
}

/// A page's script is handed strings: a line as it is, a payload as base64 of its whole frame,
/// and each reads back as what was written.
#[test]
fn a_page_message_is_a_line_or_a_payload() {
    for frame in [
        line(r#"{"id":1,"result":"é"}"#),
        payload(7, b"\0\n{binary}\xff"),
        payload(8, b""),
    ] {
        let message = frame.clone().into_page_message();
        assert!(!message.contains('\n'), "{message:?}");
        assert_eq!(Frame::of_page_message(&message, 32), Ok(frame.clone()));
        assert_eq!(
            Frame::of_page_message(&message, u64::MAX),
            Ok(frame),
            "and by a reader with no limit of its own"
        );
    }
    let message = |bytes: &[u8]| {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.encode(bytes)
    };
    let short = [header(1, 4), b"abc".to_vec()].concat();
    let long = [header(1, 2), b"abc".to_vec()].concat();
    let refused: &[(&str, String, FramingError)] = &[
        ("neither", "hello".into(), FramingError::NotBase64),
        ("empty", String::new(), FramingError::Cut),
        ("shorter than it says", message(&short), FramingError::Cut),
        ("longer than it says", message(&long), FramingError::Cut),
        (
            "no mark",
            message(&[1; BlobHeader::SIZE]),
            FramingError::NoMark,
        ),
        (
            "over the limit, undecoded",
            "!".repeat(72),
            FramingError::PayloadTooLong {
                len: 54,
                max_len: 32,
            },
        ),
        (
            "over the limit by its header",
            message(&[header(1, 33), vec![0; 33]].concat()),
            FramingError::PayloadTooLong {
                len: 33,
                max_len: 32,
            },
        ),
    ];
    for (case, message, error) in refused {
        assert_eq!(Frame::of_page_message(message, 32), Err(*error), "{case}");
    }
}
