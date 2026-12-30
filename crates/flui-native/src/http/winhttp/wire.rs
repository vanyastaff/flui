//! What WinHTTP's wide strings and error codes mean to
//! `flui_platform::http`, apart from WinHTTP itself so it runs on every
//! host's tests.
//!
//! WinHTTP takes and gives header text as UTF-16 that stands for the bytes
//! on the wire one to one, as `header_text` reads and writes it.

#![forbid(unsafe_code)]

use flui_platform::http::{Headers, HttpError};

use crate::http::header_text;

// WinHTTP's error codes (`winhttp.h`), here so this module builds on every
// host.
const TIMEOUT: u32 = 12002;
const INTERNAL_ERROR: u32 = 12004;
const OPERATION_CANCELLED: u32 = 12017;
/// What breaks a response: an answer that is not HTTP, a header that is not
/// one, too many of them or too long, and a chunk's head past its bound.
const BROKEN_RESPONSE: [u32; 6] = [12152, 12153, 12181, 12182, 12183, 12184];
/// The secure channel and certificate failures, `ERROR_WINHTTP_SECURE_*`
/// and `CLIENT_AUTH_CERT_NEEDED`.
const SECURE: [u32; 14] = [
    12037, 12038, 12044, 12045, 12057, 12157, 12169, 12170, 12175, 12179, 12185, 12186, 12187,
    12188,
];

/// What a `SECURE_FAILURE` notification's flags name, in its words.
const SECURE_FLAGS: [(u32, &str); 8] = [
    (0x1, "the revocation check failed"),
    (0x2, "the certificate is invalid"),
    (0x4, "the certificate was revoked"),
    (0x8, "the certificate's authority is not trusted"),
    (0x10, "the certificate's name does not match the host"),
    (0x20, "the certificate has expired or is not yet valid"),
    (0x40, "the certificate is not for server authentication"),
    (0x8000_0000, "the secure channel failed"),
];

/// The [`HttpError`] of a `code` WinHTTP answers before a request goes out,
/// from its session and its handles.
pub(super) fn refused(code: u32) -> HttpError {
    HttpError::Host {
        detail: format!("WinHTTP error {code}"),
    }
}

/// The [`HttpError`] WinHTTP's `code` stands for inside an exchange, with the
/// flags of a failed secure check (0 for none).
pub(super) fn failure(code: u32, secure_failure: u32) -> HttpError {
    let detail = format!("WinHTTP error {code}");
    match code {
        TIMEOUT => HttpError::Timeout,
        OPERATION_CANCELLED => HttpError::Cancelled,
        INTERNAL_ERROR => HttpError::Host { detail },
        broken if BROKEN_RESPONSE.contains(&broken) => HttpError::Protocol { detail },
        secure if SECURE.contains(&secure) => {
            let named: Vec<&str> = SECURE_FLAGS
                .iter()
                .filter(|&&(flag, _)| secure_failure & flag != 0)
                .map(|&(_, name)| name)
                .collect();
            HttpError::Tls {
                detail: if named.is_empty() {
                    detail
                } else {
                    format!("{detail}: {}", named.join(", "))
                },
            }
        }
        // A name not found, a connect refused, a connection dropped, and what
        // names nothing more.
        _ => HttpError::Connect { detail },
    }
}

/// The request's headers as WinHTTP takes them, `Name: value` lines each
/// ended by CRLF, or `None` for none.
pub(super) fn request_headers(headers: &Headers) -> Option<Vec<u16>> {
    let mut block = String::new();
    for (name, value) in headers.iter() {
        let value = header_text::of_value(value);
        for part in [name.as_str(), ": ", &value, "\r\n"] {
            block.push_str(part);
        }
    }
    (!block.is_empty()).then(|| block.encode_utf16().collect())
}

/// The headers of a response's raw head (`WINHTTP_QUERY_RAW_HEADERS_CRLF`:
/// the status line, then `Name: value` lines, each ended by CRLF).
///
/// # Errors
///
/// [`HttpError::Protocol`] for a line that is not a header.
pub(super) fn response_headers(raw: &[u16]) -> Result<Headers, HttpError> {
    let mut headers = Headers::new();
    // The status line comes first.
    for line in String::from_utf16_lossy(raw).split('\n').skip(1) {
        let line = line.trim_suffix('\r');
        if line.is_empty() {
            continue;
        }
        let (name, value) = line.split_once(':').ok_or_else(|| HttpError::Protocol {
            detail: format!("not a header line: {line:?}"),
        })?;
        header_text::append(&mut headers, name.trim_ascii(), value.trim_ascii())?;
    }
    Ok(headers)
}

#[cfg(test)]
mod tests {
    use flui_platform::http::{HeaderName, HeaderValue};

    use super::*;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    /// Each error code maps to the error the caller can act on; a failed
    /// secure check names what it failed.
    ///
    /// Red-check: map every code to a failed connection (a timeout reads as
    /// one, a certificate error as one too).
    /// ```diff
    /// src/http/winhttp/wire.rs
    /// -    match code {
    /// +    match 0 {
    /// ```
    #[test]
    fn winhttp_errors_map_to_what_the_caller_can_act_on() {
        let detail = |code: u32| format!("WinHTTP error {code}");
        for code in [12007, 12029, 12030, 12032, 12999] {
            let detail = detail(code);
            assert_eq!(failure(code, 0), HttpError::Connect { detail });
        }
        for code in [12152, 12153, 12181, 12182, 12183, 12184] {
            let detail = detail(code);
            assert_eq!(failure(code, 0), HttpError::Protocol { detail });
        }
        for code in [12037, 12157, 12175] {
            let detail = detail(code);
            assert_eq!(failure(code, 0), HttpError::Tls { detail });
        }
        assert_eq!(
            failure(12175, 0x8 | 0x20),
            HttpError::Tls {
                detail: "WinHTTP error 12175: the certificate's authority is not trusted, \
                         the certificate has expired or is not yet valid"
                    .to_owned(),
            }
        );
        assert_eq!(failure(TIMEOUT, 0), HttpError::Timeout);
        assert_eq!(failure(OPERATION_CANCELLED, 0), HttpError::Cancelled);
        let host = |code| HttpError::Host {
            detail: detail(code),
        };
        assert_eq!(failure(INTERNAL_ERROR, 0), host(INTERNAL_ERROR));
        assert_eq!(refused(12007), host(12007));
    }

    /// Headers go out as `Name: value` lines whose bytes keep their values,
    /// and come back from the raw head the same way, past the status line,
    /// repeated names kept; a line that is not a header is a broken
    /// response.
    ///
    /// Red-check: send a value's bytes as UTF-8 (a byte past 0x7F doubles);
    /// keep the status line as a header (the parse fails).
    /// ```diff
    /// src/http/winhttp/wire.rs
    /// -    (!block.is_empty()).then(|| block.encode_utf16().collect())
    /// +    (!block.is_empty()).then(|| block.bytes().map(u16::from).collect())
    /// ```
    /// ```diff
    /// src/http/winhttp/wire.rs
    /// -    for line in String::from_utf16_lossy(raw).split('\n').skip(1) {
    /// +    for line in String::from_utf16_lossy(raw).split('\n') {
    /// ```
    #[test]
    fn headers_keep_their_bytes_both_ways() {
        let mut headers = Headers::new();
        for (name, value) in [("Accept", b"*/*".as_slice()), ("X-Name", b"\xe9t\xe9")] {
            headers.append(
                HeaderName::try_new(name).expect("a token"),
                HeaderValue::try_new(value).expect("a value"),
            );
        }
        let block = request_headers(&headers).expect("two headers");
        let mut expected = wide("accept: */*\r\nx-name: ");
        expected.extend([
            0xe9,
            u16::from(b't'),
            0xe9,
            u16::from(b'\r'),
            u16::from(b'\n'),
        ]);
        assert_eq!(block, expected);
        assert_eq!(request_headers(&Headers::new()), None);

        let mut raw = wide("HTTP/1.1 200 OK\r\nContent-Length: 5\r\nSet-Cookie: a=1\r\n");
        raw.extend(wide("Set-Cookie:b=2 \r\nX-Name: "));
        raw.extend([0xe9, u16::from(b't'), 0xe9]);
        raw.extend(wide("\r\n\r\n"));
        let parsed = response_headers(&raw).expect("a whole head");
        let pairs: Vec<(String, Vec<u8>)> = parsed
            .iter()
            .map(|(name, value)| (name.as_str().to_owned(), value.as_bytes().to_vec()))
            .collect();
        assert_eq!(
            pairs,
            [
                ("content-length".to_owned(), b"5".to_vec()),
                ("set-cookie".to_owned(), b"a=1".to_vec()),
                ("set-cookie".to_owned(), b"b=2".to_vec()),
                ("x-name".to_owned(), b"\xe9t\xe9".to_vec()),
            ]
        );
        assert!(matches!(
            response_headers(&wide("HTTP/1.1 200 OK\r\nno colon here\r\n")),
            Err(HttpError::Protocol { .. })
        ));
    }
}
