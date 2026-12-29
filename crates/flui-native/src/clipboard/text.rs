//! A selection's text as the Linux desktops exchange it: the forms an owner
//! offers it in, the one a reader asks for, and the bytes of each.
//!
//! Wayland's data offers name MIME types, X11's selections and XDND drags name
//! targets; the toolkits of both offer text under the same few names, the MIME
//! types and the X11 target names alike, so one table serves both hosts. Pure:
//! the hosts move the bytes.

#![forbid(unsafe_code)]

#[cfg(x11_host)]
use std::borrow::Cow;

/// The type a concealed write is offered under besides its text, on Wayland
/// and X11 alike: KDE's password-manager hint, which Klipper, GNOME's
/// clipboard extensions and other clipboard managers read to keep the entry
/// out of their history (ADR-0152 §6).
pub(crate) const CONCEALED_HINT: &str = "x-kde-passwordManagerHint";

/// What [`CONCEALED_HINT`] answers.
pub(crate) const CONCEALED_HINT_VALUE: &[u8] = b"secret";

/// A form of text a selection is offered in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextForm {
    /// `text/plain;charset=utf-8`: UTF-8.
    PlainUtf8,
    /// `UTF8_STRING`, X11's UTF-8 target, which Wayland toolkits offer too.
    Utf8String,
    /// `text/plain`: no charset named, read as UTF-8 as every toolkit writes
    /// it.
    Plain,
    /// `STRING`: ISO 8859-1, X11's oldest text target.
    Latin1,
}

impl TextForm {
    /// What an owner offers its text as, the reader's first choice first.
    /// `TEXT` is left out: it names no encoding, and an owner answers it in
    /// whichever it likes.
    pub(crate) const OFFERED: [Self; 4] =
        [Self::PlainUtf8, Self::Utf8String, Self::Plain, Self::Latin1];

    /// The name the form is offered under: a MIME type on Wayland, an atom's
    /// name on X11.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::PlainUtf8 => "text/plain;charset=utf-8",
            Self::Utf8String => "UTF8_STRING",
            Self::Plain => "text/plain",
            Self::Latin1 => "STRING",
        }
    }

    /// The form `name` names; `None` for a form that is not text, or not one
    /// a reader asks for.
    #[cfg(linux_host)]
    pub(crate) fn named(name: &str) -> Option<Self> {
        Self::OFFERED.into_iter().find(|form| {
            // MIME type parameters are case-insensitive, and `utf-8` is
            // written `UTF-8` as often.
            form.name().eq_ignore_ascii_case(name)
        })
    }

    /// The form a reader asks for among the `offered` names: the first of
    /// [`Self::OFFERED`] that the owner offers; `None` when it offers no
    /// text.
    #[cfg(linux_host)]
    pub(crate) fn preferred<'a>(offered: impl IntoIterator<Item = &'a str>) -> Option<Self> {
        offered
            .into_iter()
            .filter_map(Self::named)
            .min_by_key(|form| Self::OFFERED.iter().position(|offered| offered == form))
    }

    /// `bytes` received in this form, as text: UTF-8 with any ill-formed
    /// sequence replaced, ISO 8859-1 by its code points. A trailing NUL,
    /// which some owners write, is not text.
    pub(crate) fn decode(self, mut bytes: Vec<u8>) -> String {
        if bytes.last() == Some(&0) {
            bytes.pop();
        }
        match self {
            Self::PlainUtf8 | Self::Utf8String | Self::Plain => match String::from_utf8(bytes) {
                Ok(text) => text,
                Err(error) => String::from_utf8_lossy(error.as_bytes()).into_owned(),
            },
            Self::Latin1 => bytes.into_iter().map(char::from).collect(),
        }
    }

    /// What a read answers with `bytes` received in this form: their text,
    /// refused past [`MAX_TEXT`](crate::host::MAX_TEXT) bytes before it is
    /// made, as ISO 8859-1 and ill-formed UTF-8 grow as they decode.
    pub(crate) fn answer(self, bytes: Vec<u8>) -> flui_platform::ClipboardRead {
        crate::host::admit_text(self.decoded_len(&bytes))?;
        crate::host::host_text(self.decode(bytes))
    }

    /// How many bytes of text [`decode`](Self::decode) makes of `bytes`,
    /// measured without making it: a reader refuses text past its limit
    /// before ISO 8859-1 or ill-formed UTF-8 grows as it decodes.
    pub(crate) fn decoded_len(self, bytes: &[u8]) -> usize {
        let bytes = bytes.trim_suffix(&[0]);
        match self {
            Self::PlainUtf8 | Self::Utf8String | Self::Plain => bytes
                .utf8_chunks()
                .map(|chunk| {
                    // Each ill-formed sequence becomes one U+FFFD.
                    let replaced = if chunk.invalid().is_empty() {
                        0
                    } else {
                        char::REPLACEMENT_CHARACTER.len_utf8()
                    };
                    chunk.valid().len() + replaced
                })
                .sum(),
            Self::Latin1 => bytes.len() + bytes.iter().filter(|byte| **byte >= 0x80).count(),
        }
    }

    /// `text` in this form: UTF-8 as it is, ISO 8859-1 with each character
    /// past it written `?`.
    #[cfg(any(wayland_host, test))]
    pub(crate) fn encode(self, text: &str) -> Vec<u8> {
        match self {
            Self::PlainUtf8 | Self::Utf8String | Self::Plain => text.as_bytes().to_vec(),
            Self::Latin1 => text
                .chars()
                .map(|character| u8::try_from(u32::from(character)).unwrap_or(b'?'))
                .collect(),
        }
    }

    /// How many bytes `text` takes in this form, counted without encoding
    /// it: an owner says how much is coming before it writes any.
    #[cfg(x11_host)]
    pub(crate) fn encoded_len(self, text: &str) -> usize {
        match self {
            Self::PlainUtf8 | Self::Utf8String | Self::Plain => text.len(),
            Self::Latin1 => text.chars().count(),
        }
    }

    /// At most `limit` bytes of `text` in this form, starting at its byte
    /// `from`, and the byte of `text` the next chunk starts at. A UTF-8
    /// chunk borrows the text; an ISO 8859-1 one is the only copy made, so
    /// the text is never held twice whole.
    #[cfg(x11_host)]
    pub(crate) fn encode_chunk(
        self,
        text: &str,
        from: usize,
        limit: usize,
    ) -> (Cow<'_, [u8]>, usize) {
        match self {
            Self::PlainUtf8 | Self::Utf8String | Self::Plain => {
                let end = from.saturating_add(limit).min(text.len());
                (Cow::Borrowed(&text.as_bytes()[from..end]), end)
            }
            Self::Latin1 => {
                let mut next = from;
                let chunk: Vec<u8> = text[from..]
                    .chars()
                    .take(limit)
                    .map(|character| {
                        next += character.len_utf8();
                        u8::try_from(u32::from(character)).unwrap_or(b'?')
                    })
                    .collect();
                (Cow::Owned(chunk), next)
            }
        }
    }
}

/// Markup another client offers as `text/html`: UTF-8, or UTF-16 where a byte
/// order mark says so, as some browsers write it. The mark, and a trailing
/// NUL which some owners write, are not markup.
///
/// # Errors
/// [`ClipboardError::Malformed`](flui_platform::ClipboardError::Malformed)
/// for bytes that are neither.
#[cfg(linux_host)]
pub(crate) fn decode_html(mut bytes: Vec<u8>) -> Result<String, flui_platform::ClipboardError> {
    let malformed = flui_platform::ClipboardError::Malformed;
    let unit: fn([u8; 2]) -> u16 = match bytes.as_slice() {
        [0xff, 0xfe, ..] => u16::from_le_bytes,
        [0xfe, 0xff, ..] => u16::from_be_bytes,
        _ => {
            if bytes.last() == Some(&0) {
                bytes.pop();
            }
            if bytes.starts_with(b"\xef\xbb\xbf") {
                bytes.drain(..3);
            }
            return String::from_utf8(bytes).map_err(|_| malformed);
        }
    };
    let (units, []) = bytes[2..].as_chunks::<2>() else {
        return Err(malformed);
    };
    let units = units.strip_suffix(&[[0, 0]]).unwrap_or(units);
    char::decode_utf16(units.iter().copied().map(unit))
        .collect::<Result<String, _>>()
        .map_err(|_| malformed)
}

/// What a fuzz target and the property tests hold of bytes a selection's
/// owner sends: in every form they decode to exactly the length
/// [`TextForm::decoded_len`] measured, the figure a reader refuses an
/// oversized text by before decoding it. Ill-formed UTF-8 and ISO 8859-1 grow
/// as they decode, and the measure has to grow with them.
#[cfg(any(test, feature = "testing"))]
pub(crate) fn owner_bytes_decode_to_their_measured_length(bytes: &[u8]) {
    for form in TextForm::OFFERED {
        assert_eq!(
            form.decoded_len(bytes),
            form.decode(bytes.to_vec()).len(),
            "{form:?} {bytes:?}"
        );
    }
}

#[cfg(test)]
mod tests {
    #[cfg(not(target_arch = "wasm32"))]
    use flui_foundation::testing::goals::Goals;

    use super::*;

    /// A reader asks for UTF-8 first, whichever order the owner offers its
    /// forms in, falls back to ISO 8859-1, and asks for nothing where no
    /// text is offered.
    #[cfg(wayland_host)]
    #[test]
    fn a_reader_asks_for_utf8_first() {
        for (case, offered, expected) in [
            (
                "a GTK owner",
                &["text/plain;charset=utf-8", "UTF8_STRING", "STRING"][..],
                Some(TextForm::PlainUtf8),
            ),
            (
                "UTF-8 offered last",
                &["STRING", "text/plain", "UTF8_STRING"],
                Some(TextForm::Utf8String),
            ),
            (
                "the charset in capitals",
                &["image/png", "text/plain;charset=UTF-8"],
                Some(TextForm::PlainUtf8),
            ),
            ("no charset named", &["text/plain"], Some(TextForm::Plain)),
            (
                "only ISO 8859-1",
                &["STRING", "TEXT"],
                Some(TextForm::Latin1),
            ),
            ("no text", &["image/png", "text/uri-list"], None),
            ("nothing", &[], None),
        ] {
            assert_eq!(
                TextForm::preferred(offered.iter().copied()),
                expected,
                "{case}"
            );
        }
    }

    /// Text survives each form it fits in; ISO 8859-1 writes what it cannot
    /// hold as `?`, ill-formed UTF-8 reads as replacement characters, and a
    /// trailing NUL is dropped.
    #[test]
    fn text_round_trips_through_each_form() {
        for form in TextForm::OFFERED {
            assert_eq!(
                form.decode(form.encode("\u{e9}t\u{e9}")),
                "\u{e9}t\u{e9}",
                "{form:?}"
            );
            assert_eq!(TextForm::named(form.name()), Some(form), "{form:?}");
        }
        assert_eq!(TextForm::Latin1.encode("a\u{2014}b"), b"a?b");
        assert_eq!(TextForm::Latin1.decode(vec![0x63, 0xe9]), "c\u{e9}");
        assert_eq!(
            TextForm::PlainUtf8.decode(vec![b'a', 0xff, b'b']),
            "a\u{fffd}b"
        );
        assert_eq!(TextForm::Utf8String.decode(b"text\0".to_vec()), "text");
    }

    /// Markup reads as UTF-8 without its mark or its NUL, as UTF-16 of either
    /// byte order where a mark says so, and as nothing else.
    #[cfg(linux_host)]
    #[test]
    fn markup_reads_in_the_encoding_its_mark_names() {
        use flui_platform::ClipboardError;
        let markup = "<b>\u{444}\u{1f600}</b>";
        let utf16 = |unit: fn(u16) -> [u8; 2], ended: bool| -> Vec<u8> {
            std::iter::once(0xfeff)
                .chain(markup.encode_utf16())
                .chain(ended.then_some(0))
                .flat_map(unit)
                .collect()
        };
        let odd = [utf16(u16::to_le_bytes, false), vec![b'x']].concat();
        for (case, bytes, expected) in [
            ("plain", markup.as_bytes().to_vec(), Ok(markup)),
            (
                "marked",
                format!("\u{feff}{markup}").into_bytes(),
                Ok(markup),
            ),
            ("ended", format!("{markup}\0").into_bytes(), Ok(markup)),
            ("little-endian", utf16(u16::to_le_bytes, false), Ok(markup)),
            (
                "big-endian, ended",
                utf16(u16::to_be_bytes, true),
                Ok(markup),
            ),
            ("half a unit", odd, Err(ClipboardError::Malformed)),
            (
                "a lone surrogate",
                vec![0xff, 0xfe, 0x00, 0xd8],
                Err(ClipboardError::Malformed),
            ),
            (
                "ISO 8859-1",
                vec![b'c', 0xe9],
                Err(ClipboardError::Malformed),
            ),
        ] {
            assert_eq!(
                decode_html(bytes).as_deref(),
                expected.as_ref().copied(),
                "{case}"
            );
        }
    }

    /// The decoded length is measured without decoding and matches what
    /// decoding makes, ill-formed UTF-8 and ISO 8859-1's high half included.
    #[test]
    fn the_decoded_length_matches_the_decoded_text() {
        let cases: [&[u8]; 6] = [
            b"",
            b"text\0",
            b"a\xffb",
            b"\xff\xfe\xfd",
            b"\xe2\x82",
            "\u{e9}t\u{e9}".as_bytes(),
        ];
        for bytes in cases {
            for form in TextForm::OFFERED {
                assert_eq!(
                    form.decoded_len(bytes),
                    form.decode(bytes.to_vec()).len(),
                    "{form:?} {bytes:?}"
                );
            }
        }
    }

    /// The chunks of a text, whatever their size, are its encoding cut in
    /// order, and the length counted up front is the length they make.
    #[cfg(x11_host)]
    #[test]
    fn chunks_make_the_whole_encoding() {
        for text in ["", "text", "\u{e9}t\u{e9} \u{2014} \u{1f600}x"] {
            for form in TextForm::OFFERED {
                assert_eq!(
                    form.encoded_len(text),
                    form.encode(text).len(),
                    "{form:?} {text:?}"
                );
                for limit in [1, 2, 3, 64] {
                    let mut joined = Vec::new();
                    let mut from = 0;
                    loop {
                        let (chunk, next) = form.encode_chunk(text, from, limit);
                        assert!(chunk.len() <= limit, "{form:?} {text:?} {limit}");
                        if chunk.is_empty() {
                            break;
                        }
                        joined.extend_from_slice(&chunk);
                        from = next;
                    }
                    assert_eq!(joined, form.encode(text), "{form:?} {text:?} {limit}");
                }
            }
        }
    }

    /// Text as an owner may send it: any bytes, or well-formed UTF-8, as often
    /// as not with the NUL some owners end it with.
    #[cfg(not(target_arch = "wasm32"))]
    fn owner_bytes() -> impl proptest::strategy::Strategy<Value = Vec<u8>> {
        use proptest::prelude::*;
        let text = prop_oneof![
            proptest::collection::vec(any::<u8>(), 0..256),
            ".{0,64}".prop_map(String::into_bytes),
        ];
        (text, any::<bool>()).prop_map(|(mut bytes, ends_with_nul)| {
            bytes.extend(ends_with_nul.then_some(0));
            bytes
        })
    }

    /// What an owner sends decodes in every form to exactly the length
    /// `decoded_len` measured ([`owner_bytes_decode_to_their_measured_length`]).
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_measured_length_is_the_decoded_length() {
        let goals = Goals::new();
        let whole = goals.must("well-formed UTF-8 past ASCII was decoded");
        let replaced = goals.must("ill-formed UTF-8 was decoded");
        let ended = goals.must("a NUL at the end was dropped");
        proptest::proptest!(|(bytes in owner_bytes())| {
            owner_bytes_decode_to_their_measured_length(&bytes);
            let is_whole = std::str::from_utf8(&bytes).is_ok();
            whole.reach_if(is_whole && !bytes.is_ascii());
            replaced.reach_if(!is_whole);
            ended.reach_if(bytes.last() == Some(&0));
        });
    }
}
