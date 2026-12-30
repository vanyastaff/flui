//! The coding a response's head names, on every host.

use flui_platform::http::Headers;

const CONTENT_ENCODING: &str = "content-encoding";
const CONTENT_LENGTH: &str = "content-length";

/// The coding a body was sent in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Coding {
    /// None: the bytes are the document's.
    Identity,
    /// Gzip alone.
    Gzip,
    /// One of those a browser and a system take back, or several of them, one
    /// over the other.
    Known,
    /// One that nobody takes back, alone or among others.
    Unknown,
}

/// The coding `headers` name: all of theirs, since a server may write several
/// on one line or a line for each (RFC 9110 §8.4).
pub(crate) fn coding_of(headers: &Headers) -> Coding {
    let named = |token: &[u8], names: &[&str]| {
        names
            .iter()
            .any(|name| token.eq_ignore_ascii_case(name.as_bytes()))
    };
    headers
        .iter()
        .filter(|(name, _)| name.as_str() == CONTENT_ENCODING)
        .flat_map(|(_, value)| value.as_bytes().split(|&byte| byte == b','))
        .map(<[u8]>::trim_ascii)
        .filter(|token| !token.is_empty() && !named(token, &["identity"]))
        .fold(Coding::Identity, |coding, token| {
            match (coding, named(token, &["gzip", "x-gzip"])) {
                (Coding::Unknown, _) => Coding::Unknown,
                (Coding::Identity, true) => Coding::Gzip,
                (_, true) => Coding::Known,
                (_, false) if named(token, &["br", "deflate", "zstd"]) => Coding::Known,
                (_, false) => Coding::Unknown,
            }
        })
}

/// Has `headers` head a body the client decoded: the reader sees neither its
/// coding nor the length of the coded one.
pub(crate) fn describe_decoded(headers: &mut Headers) {
    if coding_of(headers) != Coding::Identity {
        headers.remove(CONTENT_LENGTH);
    }
    headers.remove(CONTENT_ENCODING);
}

/// Has `headers` head a body as the system hands it over, and answers whether
/// that is decoded.
///
/// The system decodes what it offered, and a server that answers in a coding
/// nobody offered breaks HTTP (RFC 9110 §12.5.3). One that no system takes back
/// (`aws-chunked`, `compress`) arrives as it was sent, under the head that
/// names it.
pub(crate) fn describe_by_system(headers: &mut Headers) -> bool {
    let decoded = matches!(coding_of(headers), Coding::Gzip | Coding::Known);
    if decoded {
        describe_decoded(headers);
    } else {
        describe_as_sent(headers);
    }
    decoded
}

/// Has `headers` head a body in the bytes that were sent: a coding they name
/// stays named, and an `identity`, which says nothing, does not.
pub(crate) fn describe_as_sent(headers: &mut Headers) {
    if coding_of(headers) == Coding::Identity {
        headers.remove(CONTENT_ENCODING);
    }
}

/// The length `headers` give the body as it is sent, when they give one.
///
/// Several that agree are one; several that do not, and one beside a
/// `transfer-encoding`, give none (RFC 9112 §6.3).
#[cfg(any(windows, apple_host, target_os = "android", ureq_host, test))]
pub(crate) fn sent_length(headers: &Headers) -> Option<u64> {
    if headers.get("transfer-encoding").is_some() {
        return None;
    }
    let mut lengths = headers
        .iter()
        .filter(|(name, _)| name.as_str() == CONTENT_LENGTH)
        .flat_map(|(_, value)| value.as_bytes().split(|&byte| byte == b','))
        .map(|length| {
            let digits =
                Some(length.trim_ascii()).filter(|digits| digits.iter().all(u8::is_ascii_digit))?;
            str::from_utf8(digits).ok()?.parse::<u64>().ok()
        });
    let first = lengths.next()??;
    lengths.all(|length| length == Some(first)).then_some(first)
}

#[cfg(test)]
mod tests {
    use flui_platform::http::{HeaderName, HeaderValue};

    use super::*;

    fn headers(lines: &[(&str, &str)]) -> Headers {
        let mut headers = Headers::new();
        for (name, value) in lines {
            headers.append(
                HeaderName::try_new(name).expect("a token"),
                HeaderValue::try_new(value).expect("a value"),
            );
        }
        headers
    }

    /// Every coding a head names counts, however many lines and tokens name
    /// them.
    ///
    /// Red-check: read the first line alone (`gzip` over `br` is decoded as
    /// gzip, into bytes that are no document).
    /// ```diff
    /// src/http/decoded.rs
    ///          .filter(|(name, _)| name.as_str() == CONTENT_ENCODING)
    /// +        .take(1)
    /// ```
    #[test]
    fn every_coding_a_head_names_counts() {
        for (lines, expected) in [
            (&[][..], Coding::Identity),
            (&["identity"], Coding::Identity),
            (&["", " , identity"], Coding::Identity),
            (&["gzip"], Coding::Gzip),
            (&[" X-GZip , identity"], Coding::Gzip),
            (&["identity", "gzip"], Coding::Gzip),
            (&["br"], Coding::Known),
            (&["zstd", "deflate"], Coding::Known),
            (&["br, gzip"], Coding::Known),
            (&["gzip", "br"], Coding::Known),
            (&["gzip, gzip"], Coding::Known),
            (&["aws-chunked"], Coding::Unknown),
            (&["compress, gzip"], Coding::Unknown),
            (&["gzip", "aws-chunked"], Coding::Unknown),
        ] {
            let lines: Vec<_> = lines
                .iter()
                .map(|line| ("Content-Encoding", *line))
                .collect();
            assert_eq!(coding_of(&headers(&lines)), expected, "{lines:?}");
        }
    }

    /// What a system hands over decoded is headed as a plain body; what no
    /// system decodes keeps the head that names its coding, and its length.
    ///
    /// Red-check: describe every body as decoded (`aws-chunked` bytes arrive
    /// under a head that calls them the document's).
    /// ```diff
    /// src/http/decoded.rs
    /// -    let decoded = matches!(coding_of(headers), Coding::Gzip | Coding::Known);
    /// +    let decoded = true;
    /// ```
    #[test]
    fn a_body_no_system_decodes_keeps_its_head() {
        for (coding, decoded, left) in [
            ("gzip", true, [false, false]),
            ("br, gzip", true, [false, false]),
            ("identity", false, [false, true]),
            ("aws-chunked", false, [true, true]),
            ("aws-chunked, gzip", false, [true, true]),
        ] {
            let mut headers = headers(&[("content-encoding", coding), ("content-length", "10")]);
            assert_eq!(describe_by_system(&mut headers), decoded, "{coding}");
            assert_eq!(
                [CONTENT_ENCODING, CONTENT_LENGTH].map(|name| headers.get(name).is_some()),
                left,
                "{coding}"
            );
        }
    }

    /// A body's length is the one its head states, unless the head says that
    /// something else ends the body, or states two.
    #[test]
    fn a_length_counts_when_it_alone_ends_the_body() {
        for (lines, expected) in [
            (&[][..], None),
            (&[("content-length", " 10 ")], Some(10)),
            (
                &[("content-length", "10, 10"), ("content-length", "10")],
                Some(10),
            ),
            (&[("content-length", "10, 11")], None),
            (
                &[("content-length", "10"), ("content-length", "many")],
                None,
            ),
            (&[("content-length", "-1")], None),
            (&[("content-length", "+10")], None),
            (
                &[("content-length", "10"), ("transfer-encoding", "chunked")],
                None,
            ),
        ] {
            assert_eq!(sent_length(&headers(lines)), expected, "{lines:?}");
        }
    }
}
