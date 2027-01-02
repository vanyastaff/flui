//! A response's body as its reader sees it: whole and decoded, or failed.

use flui_platform::http::{Headers, HttpError};

use super::Connection;
use super::coding::CodingOffer;
use super::exchange::Exchange;
use super::workers::Place;
#[cfg(any(target_os = "windows", target_os = "android", ureq_host, test))]
use crate::http::decoded::{Coding, coding_of, describe_decoded};
use crate::http::decoded::{describe_as_sent, describe_by_system, sent_length};

/// A connection's body, read a chunk at a time.
pub(super) enum Body<'a> {
    /// The bytes as the stack hands them.
    AsRead(Wire<'a>),
    #[cfg(any(target_os = "windows", target_os = "android", ureq_host, test))]
    Gunzip(Box<gunzip::Gunzip<'a>>),
}

impl<'a> Body<'a> {
    /// The body of the response `headers` head, which then describe what the
    /// reader sees. A body in a coding nobody offered stays as it is, its
    /// headers with it.
    pub(super) fn of(mut wire: Wire<'a>, headers: &mut Headers, coding_offer: CodingOffer) -> Self {
        let length = sent_length(headers);
        if coding_offer == CodingOffer::BySystem && describe_by_system(headers) {
            // Decoded, it is longer than what was sent.
            return Self::AsRead(wire);
        }
        wire.left = length;
        #[cfg(any(target_os = "windows", target_os = "android", ureq_host, test))]
        if coding_offer == CodingOffer::Gzip && coding_of(headers) == Coding::Gzip {
            describe_decoded(headers);
            return Self::Gunzip(Box::new(gunzip::Gunzip::new(wire)));
        }
        describe_as_sent(headers);
        Self::AsRead(wire)
    }

    /// The next chunk, `None` at the end.
    pub(super) fn read(&mut self) -> Result<Option<Vec<u8>>, HttpError> {
        match self {
            Self::AsRead(wire) => wire.read(),
            #[cfg(any(target_os = "windows", target_os = "android", ureq_host, test))]
            Self::Gunzip(body) => body.read(),
        }
    }

    /// Tells `place` whether the connection carries other requests beside this
    /// one, once the body ended. That of a body the client decoded is gone by
    /// then: its head told already.
    pub(super) fn tell(&self, place: &Place<'_>) {
        match self {
            Self::AsRead(wire) => place.set_multiplexed(wire.connection.multiplexes()),
            #[cfg(any(target_os = "windows", target_os = "android", ureq_host, test))]
            Self::Gunzip(_) => {}
        }
    }
}

/// A body on its way: the connection's chunks, held to the length the head
/// gave them and to the exchange's idle limit.
pub(super) struct Wire<'a> {
    connection: Box<dyn Connection>,
    exchange: &'a Exchange,
    /// The bytes still to come, when the head said how many.
    left: Option<u64>,
}

impl<'a> Wire<'a> {
    pub(super) fn new(connection: Box<dyn Connection>, exchange: &'a Exchange) -> Self {
        Self {
            connection,
            exchange,
            left: None,
        }
    }

    /// The next chunk, `None` at the end.
    ///
    /// # Errors
    ///
    /// [`HttpError::Protocol`] for a body that ends before its length, and for
    /// a connection that fails inside it: the server was reached.
    pub(super) fn read(&mut self) -> Result<Option<Vec<u8>>, HttpError> {
        self.exchange.listen();
        let read = self.connection.read();
        self.exchange.heard();
        match read {
            Ok(Some(chunk)) => {
                if let Some(left) = &mut self.left {
                    *left = left.saturating_sub(u64::try_from(chunk.len()).unwrap_or(u64::MAX));
                }
                Ok(Some(chunk))
            }
            Ok(None) => match self.left {
                Some(left) if left > 0 => Err(HttpError::Protocol {
                    detail: format!("the body ended {left} bytes before its length"),
                }),
                _ => Ok(None),
            },
            Err(HttpError::Connect { detail } | HttpError::Tls { detail }) => {
                Err(HttpError::Protocol { detail })
            }
            Err(error) => Err(error),
        }
    }
}

/// The client's own decoder, for the stacks that hand a body as it was sent.
#[cfg(any(target_os = "windows", target_os = "android", ureq_host, test))]
mod gunzip {
    use std::io::{BufRead, Read};

    use flate2::bufread::GzDecoder;
    use flui_platform::http::HttpError;

    use super::Wire;

    /// The most decoded bytes one chunk holds. A coded chunk can stand for a
    /// thousand times its size; the reader takes it a piece at a time, so the
    /// request's limit ends it early.
    const CHUNK: usize = 16 * 1024;

    /// The most coded bytes that may decode to nothing in a row: a member of no
    /// bytes is legal and so is a block of none, so a body made of them passes
    /// no limit of the reader's and never ends.
    const EMPTY: usize = 1024 * 1024;

    /// What a gzip member starts with.
    const MAGIC: [u8; 2] = [0x1f, 0x8b];

    /// A gzip body, decoded as it is read: one member, or several one after
    /// another (RFC 1952 §2.2). Bytes past the last member that start no other
    /// are padding some servers send, and no part of the document.
    pub(in crate::http::blocking) enum Gunzip<'a> {
        /// Before the first member: a server may name a coding on a body of
        /// none.
        Start(EncodedBody<'a>),
        Member(Box<GzDecoder<EncodedBody<'a>>>),
        End,
    }

    impl<'a> Gunzip<'a> {
        pub(super) fn new(wire: Wire<'a>) -> Self {
            Self::Start(EncodedBody {
                wire,
                chunk: Vec::new(),
                taken: 0,
                quiet: 0,
                failure: None,
            })
        }

        pub(super) fn read(&mut self) -> Result<Option<Vec<u8>>, HttpError> {
            loop {
                match std::mem::replace(self, Self::End) {
                    Self::Start(mut encoded_body) => {
                        if encoded_body.peek(1)?.is_empty() {
                            return Ok(None);
                        }
                        *self = Self::Member(Box::new(GzDecoder::new(encoded_body)));
                    }
                    Self::Member(mut decoder) => {
                        let mut chunk = vec![0; CHUNK];
                        match decoder.read(&mut chunk) {
                            Ok(0) => {
                                let mut encoded_body = decoder.into_inner();
                                if encoded_body.peek(MAGIC.len())? != MAGIC {
                                    return Ok(None);
                                }
                                *self = Self::Member(Box::new(GzDecoder::new(encoded_body)));
                            }
                            Ok(read) => {
                                decoder.get_mut().quiet = 0;
                                chunk.truncate(read);
                                *self = Self::Member(decoder);
                                return Ok(Some(chunk));
                            }
                            Err(error) => {
                                // The connection's failure, or else the body's.
                                let failure = decoder.get_mut().failure.take();
                                return Err(failure.unwrap_or_else(|| HttpError::Protocol {
                                    detail: format!("the gzip body is broken: {error}"),
                                }));
                            }
                        }
                    }
                    Self::End => return Ok(None),
                }
            }
        }
    }

    /// The body as it was sent, as the decoder's reader.
    pub(in crate::http::blocking) struct EncodedBody<'a> {
        wire: Wire<'a>,
        chunk: Vec<u8>,
        /// How much of `chunk` the decoder took.
        taken: usize,
        /// The bytes that arrived since the last decoded one.
        quiet: usize,
        /// The connection's failure, which the decoder reports as its own.
        failure: Option<HttpError>,
    }

    impl EncodedBody<'_> {
        /// The next `count` bytes, or fewer at the end, left to be read.
        fn peek(&mut self, count: usize) -> Result<&[u8], HttpError> {
            while self.chunk.len() - self.taken < count {
                let Some(more) = self.wire.read()? else {
                    break;
                };
                self.quiet += more.len();
                if self.quiet > EMPTY {
                    return Err(HttpError::Protocol {
                        detail: "the gzip body decodes to nothing".to_owned(),
                    });
                }
                if self.taken == self.chunk.len() {
                    self.chunk = more;
                } else {
                    self.chunk.drain(..self.taken);
                    self.chunk.extend(more);
                }
                self.taken = 0;
            }
            let ahead = &self.chunk[self.taken..];
            Ok(&ahead[..count.min(ahead.len())])
        }
    }

    impl BufRead for EncodedBody<'_> {
        fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
            if self.taken == self.chunk.len()
                && let Err(failure) = self.peek(1)
            {
                let error = std::io::Error::other(failure.to_string());
                self.failure = Some(failure);
                return Err(error);
            }
            Ok(&self.chunk[self.taken..])
        }

        fn consume(&mut self, amount: usize) {
            self.taken += amount;
        }
    }

    impl Read for EncodedBody<'_> {
        fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
            let mut chunk = self.fill_buf()?;
            let read = chunk.read(into)?;
            self.consume(read);
            Ok(read)
        }
    }
}
