//! How a transport frames the protocol (ADR-0238 §2): newline-delimited JSON lines of at most
//! [`MAX_LINE`] bytes, and binary payloads as frames of their own ([`Frame`]).
//!
//! A result that carries a payload announces it with a [`BlobRef`](crate::window::BlobRef); right
//! after that result's line the payload follows as one frame: a [`BlobHeader`] of
//! [`BlobHeader::SIZE`] bytes, then exactly `len` bytes. The header opens with
//! [`BlobHeader::MARK`], which no line begins with, so a reader tells the two apart by the first
//! byte ([`FrameReader`]) and one that does not want a payload passes over it whole. It checks
//! `len` against its own limit before it takes a byte of the payload.
//!
//! A page's script takes strings alone, so there a line is a message without its newline and a
//! payload the base64 of its whole frame (`Frame::into_page_message`, feature `page`):
//! base64 has no `{`, which every line begins with.

use std::fmt;

/// The longest line either side reads, in bytes, without its newline.
pub const MAX_LINE: usize = 1 << 20;

/// The longest payload a reader takes, in bytes.
pub const MAX_PAYLOAD: u64 = 64 << 20;

/// A payload's number on its connection, counted from 1 by the side that sends it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(transparent)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema), schemars(inline))]
pub struct BlobId(u64);

impl BlobId {
    /// Payload `id`.
    #[must_use]
    pub const fn new(id: u64) -> Self {
        Self(id)
    }

    /// The number.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl fmt::Display for BlobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// The header in front of a payload: [`Self::MARK`], then its [`BlobId`] and its length, each a
/// little-endian `u64`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct BlobHeader {
    /// The payload the result announced.
    pub id: BlobId,
    /// How many bytes follow the header.
    pub len: u64,
}

impl BlobHeader {
    /// The header's size on the wire, in bytes.
    pub const SIZE: usize = 17;

    /// The byte a header opens with: a line is a JSON object, which never begins with it.
    pub const MARK: u8 = 0;

    /// The header of payload `id`, `len` bytes long.
    #[must_use]
    pub const fn new(id: BlobId, len: u64) -> Self {
        Self { id, len }
    }

    /// The header's bytes.
    #[must_use]
    pub fn encode(&self) -> [u8; Self::SIZE] {
        let mut bytes = [Self::MARK; Self::SIZE];
        bytes[1..9].copy_from_slice(&self.id.get().to_le_bytes());
        bytes[9..].copy_from_slice(&self.len.to_le_bytes());
        bytes
    }

    /// The header in `bytes`, whose payload a reader takes only when it is at most
    /// `max_len` bytes long.
    ///
    /// # Errors
    ///
    /// [`FramingError::NoMark`] for bytes that do not open with [`Self::MARK`],
    /// [`FramingError::PayloadTooLong`] when the header announces more than `max_len` bytes,
    /// and [`FramingError::ZeroId`] for id `0`, which no sender uses.
    pub fn decode(bytes: &[u8; Self::SIZE], max_len: u64) -> Result<Self, FramingError> {
        if bytes[0] != Self::MARK {
            return Err(FramingError::NoMark);
        }
        let mut id = [0_u8; 8];
        id.copy_from_slice(&bytes[1..9]);
        let mut len = [0_u8; 8];
        len.copy_from_slice(&bytes[9..]);
        let id = u64::from_le_bytes(id);
        let len = u64::from_le_bytes(len);
        if id == 0 {
            return Err(FramingError::ZeroId);
        }
        if len > max_len {
            return Err(FramingError::PayloadTooLong { len, max_len });
        }
        Ok(Self::new(BlobId::new(id), len))
    }
}

/// What one side writes and the other reads: a line, or the payload the line before announced.
#[derive(Clone, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a stream is lines and payloads (ADR-0238 §2); a third kind is another framing"
)]
pub enum Frame {
    /// A line, without its newline.
    Line(Vec<u8>),
    /// A payload.
    Payload {
        /// The number its [`BlobRef`](crate::window::BlobRef) announced.
        id: BlobId,
        /// Its bytes.
        bytes: Vec<u8>,
    },
}

/// A frame names its kind and length: a line can carry labels and values, and a payload is long.
impl fmt::Debug for Frame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Line(line) => write!(f, "Line({} bytes)", line.len()),
            Self::Payload { id, bytes } => write!(f, "Payload({id}, {} bytes)", bytes.len()),
        }
    }
}

impl Frame {
    /// The frame as a byte transport writes it, one run after the other: a line and its newline,
    /// then nothing; or a payload's header, then the payload in its own buffer, so that nobody
    /// copies megabytes to put 17 bytes in front of them.
    #[must_use]
    pub fn into_runs(self) -> [Vec<u8>; 2] {
        match self {
            Self::Line(mut line) => {
                line.push(b'\n');
                [line, Vec::new()]
            }
            Self::Payload { id, bytes } => {
                let header = BlobHeader::new(id, bytes.len() as u64).encode();
                [header.to_vec(), bytes]
            }
        }
    }

    /// The frame as a page's script is handed it: a line's text, or the base64 of a payload's
    /// whole frame.
    #[cfg(feature = "page")]
    #[must_use]
    pub fn into_page_message(self) -> String {
        use base64::engine::general_purpose::STANDARD;
        use base64::write::EncoderStringWriter;
        use std::io::Write as _;
        if let Self::Line(line) = self {
            return String::from_utf8(line)
                .unwrap_or_else(|broken| String::from_utf8_lossy(broken.as_bytes()).into_owned());
        }
        let [header, payload] = self.into_runs();
        let room = String::with_capacity(base64_len((header.len() + payload.len()) as u64));
        let mut message = EncoderStringWriter::from_consumer(room, &STANDARD);
        for run in [header, payload] {
            #[expect(
                clippy::expect_used,
                reason = "EncoderStringWriter over an in-memory String never fails with I/O errors"
            )]
            message
                .write_all(&run)
                .expect("BUG: a string takes every byte written to it");
        }
        message.into_inner()
    }

    /// The frame in `message`, what a page handed its `onLine`: a payload when it does not begin
    /// as a line does.
    ///
    /// # Errors
    ///
    /// [`FramingError::NotBase64`] for a message that is neither, [`FramingError::Cut`] for a
    /// payload that is not as long as its header says, and what [`BlobHeader::decode`] refuses.
    #[cfg(feature = "page")]
    pub fn of_page_message(message: &str, max_payload: u64) -> Result<Self, FramingError> {
        use base64::Engine as _;
        if message.starts_with('{') {
            return Ok(Self::Line(message.as_bytes().to_vec()));
        }
        // A longer message is refused undecoded.
        let longest = base64_len(max_payload.saturating_add(BlobHeader::SIZE as u64));
        if message.len() > longest {
            return Err(FramingError::PayloadTooLong {
                len: (message.len() / 4 * 3) as u64,
                max_len: max_payload,
            });
        }
        let mut whole = base64::engine::general_purpose::STANDARD
            .decode(message)
            .map_err(|_| FramingError::NotBase64)?;
        let header = whole
            .first_chunk::<{ BlobHeader::SIZE }>()
            .ok_or(FramingError::Cut)?;
        let header = BlobHeader::decode(header, max_payload)?;
        whole.drain(..BlobHeader::SIZE);
        if whole.len() as u64 != header.len {
            return Err(FramingError::Cut);
        }
        Ok(Self::Payload {
            id: header.id,
            bytes: whole,
        })
    }
}

/// How many characters the base64 of `len` bytes is: four for each three, the last padded. As many
/// as a string can hold when that is fewer.
#[cfg(feature = "page")]
fn base64_len(len: u64) -> usize {
    usize::try_from(len.div_ceil(3).saturating_mul(4)).unwrap_or(usize::MAX)
}

/// Splits a byte stream into [`Frame`]s, with no I/O of its own: a [`LineReader`] that also takes
/// the payloads between lines.
#[derive(Debug, Clone)]
pub struct FrameReader {
    lines: LineReader,
    max_payload: u64,
    /// The payload being read, and what it still lacks.
    payload: Option<(BlobId, Vec<u8>, usize)>,
}

impl FrameReader {
    /// A reader that takes lines of at most `max_line` bytes and payloads of at most
    /// `max_payload`.
    #[must_use]
    pub const fn new(max_line: usize, max_payload: u64) -> Self {
        Self {
            lines: LineReader::new(max_line),
            max_payload,
            payload: None,
        }
    }

    /// Adds what the transport read.
    pub fn push(&mut self, bytes: &[u8]) {
        self.lines.push(bytes);
    }

    /// The next whole frame, or `None` while the bytes read hold none.
    ///
    /// # Errors
    ///
    /// What [`LineReader::next_line`] and [`BlobHeader::decode`] refuse, on this call and every
    /// later one: the stream cannot be framed again.
    pub fn next_frame(&mut self) -> Result<Option<Frame>, FramingError> {
        if self.payload.is_none() {
            // The first byte not yet taken says what the frame is, however little of it has come.
            if self.lines.pending().first() != Some(&BlobHeader::MARK) {
                return Ok(self.lines.next_line()?.map(Frame::Line));
            }
            let Some(header) = self.lines.pending().first_chunk() else {
                return Ok(None);
            };
            let header = BlobHeader::decode(header, self.max_payload)?;
            let len = usize::try_from(header.len).map_err(|_| FramingError::PayloadTooLong {
                len: header.len,
                max_len: self.max_payload,
            })?;
            self.lines.take(BlobHeader::SIZE);
            // The room is what has come, not what the header promises.
            self.payload = Some((header.id, Vec::new(), len));
        }
        let Some((_, bytes, lacks)) = &mut self.payload else {
            return Ok(None);
        };
        let come = self.lines.pending();
        let taken = come.len().min(*lacks);
        bytes.extend_from_slice(&come[..taken]);
        *lacks -= taken;
        let whole = *lacks == 0;
        self.lines.take(taken);
        Ok(whole
            .then(|| self.payload.take())
            .flatten()
            .map(|(id, bytes, _)| Frame::Payload { id, bytes }))
    }

    /// Whether a payload has begun and its end has not come: its sender writes nothing else, and
    /// may read nothing, until it is out.
    #[must_use]
    pub const fn is_in_payload(&self) -> bool {
        self.payload.is_some()
    }

    /// How many bytes are buffered and not yet taken as a frame.
    #[must_use]
    pub fn buffered(&self) -> usize {
        let payload = self.payload.as_ref().map_or(0, |(_, bytes, _)| bytes.len());
        self.lines.buffered() + payload
    }
}

/// Splits a byte stream into the protocol's lines, with no I/O of its own: a transport
/// [pushes](Self::push) what each read returned and [takes](Self::next_line) the whole lines.
///
/// A line ends at `\n`; a `\r` before it is dropped. A line longer than the reader's limit,
/// without its newline, is refused as soon as the buffer shows it, without waiting for its end.
/// After that the stream cannot be framed again: the transport closes it.
#[derive(Debug, Clone)]
pub struct LineReader {
    buffer: Vec<u8>,
    /// Where the bytes not yet taken as a line start. A line is copied out and passed over, and the
    /// buffer drops what was taken once per [`push`](Self::push), so a read holding many lines
    /// costs work linear in its length.
    start: usize,
    /// How much of the buffer past `start` is known to hold no newline.
    scanned: usize,
    max_len: usize,
}

impl LineReader {
    /// A reader that takes lines of at most `max_len` bytes, such as [`MAX_LINE`].
    #[must_use]
    pub const fn new(max_len: usize) -> Self {
        Self {
            buffer: Vec::new(),
            start: 0,
            scanned: 0,
            max_len,
        }
    }

    /// Adds what the transport read.
    pub fn push(&mut self, bytes: &[u8]) {
        self.buffer.drain(..self.start);
        self.start = 0;
        self.buffer.extend_from_slice(bytes);
    }

    /// The next whole line without its newline, or `None` while the buffer holds no whole line.
    ///
    /// # Errors
    ///
    /// [`FramingError::LineTooLong`] once the line being read is longer than the limit, and on
    /// every call after that: the line stays in front of the stream.
    pub fn next_line(&mut self) -> Result<Option<Vec<u8>>, FramingError> {
        let too_long = FramingError::LineTooLong {
            max_len: self.max_len,
        };
        let pending = &self.buffer[self.start..];
        let Some(found) = pending[self.scanned..]
            .iter()
            .position(|byte| *byte == b'\n')
        else {
            self.scanned = pending.len();
            // A pending buffer of `max_len + 1` bytes ending in `\r` may still complete a valid
            // `max_len`-byte CRLF line if the next byte is `\n`.
            let cr_slack = usize::from(pending.ends_with(b"\r"));
            return if pending.len() > self.max_len.saturating_add(cr_slack) {
                Err(too_long)
            } else {
                Ok(None)
            };
        };
        let end = self.scanned + found;
        let mut line = &pending[..end];
        if let [rest @ .., b'\r'] = line {
            line = rest;
        }
        if line.len() > self.max_len {
            return Err(too_long);
        }
        let line = line.to_vec();
        self.take(end + 1);
        Ok(Some(line))
    }

    /// How many bytes are buffered and not yet taken as a line.
    #[must_use]
    pub fn buffered(&self) -> usize {
        self.buffer.len() - self.start
    }

    /// What was read and not yet taken.
    fn pending(&self) -> &[u8] {
        &self.buffer[self.start..]
    }

    /// Passes over the first `count` bytes of what is [`pending`](Self::pending).
    fn take(&mut self, count: usize) {
        self.start += count;
        self.scanned = 0;
        if self.start == self.buffer.len() {
            self.buffer.clear();
            self.start = 0;
        }
    }
}

/// Why a line or a frame header was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FramingError {
    /// A line ran past the reader's limit before its newline.
    LineTooLong {
        /// The reader's limit, in bytes.
        max_len: usize,
    },
    /// The header announced a payload longer than the reader takes.
    PayloadTooLong {
        /// The announced length.
        len: u64,
        /// The reader's limit.
        max_len: u64,
    },
    /// The header named payload `0`.
    ZeroId,
    /// The bytes where a payload's header begins do not open with its mark.
    NoMark,
    /// A page's message is neither a line nor base64.
    NotBase64,
    /// A page's payload is not as long as its header says.
    Cut,
}

impl fmt::Display for FramingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LineTooLong { max_len } => {
                write!(f, "a line is longer than the limit of {max_len} bytes")
            }
            Self::PayloadTooLong { len, max_len } => {
                write!(f, "a payload of {len} bytes is over the limit of {max_len}")
            }
            Self::ZeroId => f.write_str("a payload header named payload 0"),
            Self::NoMark => f.write_str("a payload header does not open with its mark"),
            Self::NotBase64 => f.write_str("a message is neither a line nor base64"),
            Self::Cut => f.write_str("a payload is not as long as its header says"),
        }
    }
}

impl std::error::Error for FramingError {}

#[cfg(test)]
mod crlf_limit_tests {
    use super::*;

    #[test]
    fn line_reader_accepts_max_len_crlf_line_even_across_split_chunks() {
        let mut whole = LineReader::new(5);
        whole.push(b"hello\r\n");
        assert_eq!(whole.next_line(), Ok(Some(b"hello".to_vec())));

        let mut split = LineReader::new(5);
        split.push(b"hello\r");
        assert_eq!(split.next_line(), Ok(None));
        split.push(b"\n");
        assert_eq!(split.next_line(), Ok(Some(b"hello".to_vec())));

        let mut six_byte = LineReader::new(5);
        six_byte.push(b"123456\r\n");
        assert_eq!(
            six_byte.next_line(),
            Err(FramingError::LineTooLong { max_len: 5 })
        );

        let mut fake_cr = LineReader::new(5);
        fake_cr.push(b"hello\r");
        assert_eq!(fake_cr.next_line(), Ok(None));
        fake_cr.push(b"x\n");
        assert_eq!(
            fake_cr.next_line(),
            Err(FramingError::LineTooLong { max_len: 5 })
        );
    }
}
