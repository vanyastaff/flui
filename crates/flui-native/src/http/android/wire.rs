//! What the strings and the exceptions of Android's `HttpURLConnection` mean
//! to `flui_platform::http`, apart from the VM so it runs on every host's
//! tests.
//!
//! The system writes a header's string as UTF-8 and reads a response's lines
//! as UTF-8, so a value's bytes are its text.

#![forbid(unsafe_code)]

use flui_platform::http::{HeaderName, HeaderValue, Headers, HttpError};

/// What the system adds to a response's headers for itself.
const OF_THE_SYSTEM: [&str; 4] = [
    "x-android-received-millis",
    "x-android-response-source",
    "x-android-selected-protocol",
    "x-android-sent-millis",
];

/// The [`HttpError`] a Java exception of `class` inside an exchange stands
/// for.
pub(super) fn failure(class: &str, detail: String) -> HttpError {
    match class {
        "java.net.SocketTimeoutException" => HttpError::Timeout,
        // A response that is not HTTP, and a body cut short of its length.
        "java.net.ProtocolException" => HttpError::Protocol { detail },
        tls if tls.starts_with("javax.net.ssl.") => HttpError::Tls { detail },
        // A name not found, a connect refused, a connection reset, and what
        // names nothing more.
        _ => HttpError::Connect { detail },
    }
}

/// A request's headers as the system takes them.
///
/// # Errors
///
/// [`HttpError::Host`] for a value that is not UTF-8: the system would send
/// other bytes.
pub(super) fn request_headers(headers: &Headers) -> Result<Vec<(&str, &str)>, HttpError> {
    headers
        .iter()
        .map(|(name, value)| match str::from_utf8(value.as_bytes()) {
            Ok(value) => Ok((name.as_str(), value)),
            Err(_) => Err(HttpError::Host {
                detail: format!("Android sends a header as UTF-8, which {name:?} is not"),
            }),
        })
        .collect()
}

/// Adds the header the system answered as `name` and `value` to `headers`,
/// unless the server did not send it.
///
/// # Errors
///
/// [`HttpError::Protocol`] for what is not a header.
pub(super) fn append(headers: &mut Headers, name: &str, value: &str) -> Result<(), HttpError> {
    let broken = |error: &dyn std::fmt::Display| HttpError::Protocol {
        detail: format!("the response's header {name:?} is broken: {error}"),
    };
    let written = HeaderName::try_new(name).map_err(|error| broken(&error))?;
    if OF_THE_SYSTEM.contains(&written.as_str()) {
        return Ok(());
    }
    let value = HeaderValue::try_new(value).map_err(|error| broken(&error))?;
    headers.append(written, value);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each exception maps to the error the caller can act on.
    #[test]
    fn android_exceptions_map_to_what_the_caller_can_act_on() {
        let detail = || "it failed".to_owned();
        for (class, expected) in [
            ("java.net.SocketTimeoutException", HttpError::Timeout),
            (
                "java.net.ProtocolException",
                HttpError::Protocol { detail: detail() },
            ),
            (
                "javax.net.ssl.SSLHandshakeException",
                HttpError::Tls { detail: detail() },
            ),
            (
                "java.net.UnknownHostException",
                HttpError::Connect { detail: detail() },
            ),
            (
                "java.io.IOException",
                HttpError::Connect { detail: detail() },
            ),
        ] {
            assert_eq!(failure(class, detail()), expected, "{class}");
        }
    }

    /// A value's text is its UTF-8 both ways, one that is not UTF-8 is refused
    /// rather than sent as other bytes, and what the system noted for itself
    /// is not the server's answer.
    ///
    /// Red-check: write a character for each byte (`é` arrives as four
    /// bytes).
    /// ```diff
    /// src/http/android/wire.rs
    /// -    let value = HeaderValue::try_new(value).map_err(|error| broken(&error))?;
    /// +    let value = value.bytes().map(char::from).collect::<String>();
    /// +    let value = HeaderValue::try_new(&value).map_err(|error| broken(&error))?;
    /// ```
    #[test]
    fn a_header_is_its_utf_8_both_ways() {
        let name = || HeaderName::try_new("x-name").expect("a token");
        let value = |bytes: &[u8]| HeaderValue::try_new(bytes).expect("a value");
        let mut sent = Headers::new();
        sent.append(name(), value("olé".as_bytes()));
        assert_eq!(request_headers(&sent), Ok(vec![("x-name", "olé")]));
        sent.append(name(), value(b"ol\xe9"));
        assert!(matches!(
            request_headers(&sent),
            Err(HttpError::Host { .. })
        ));

        let mut answered = Headers::new();
        for (name, value) in [
            ("X-Name", "olé"),
            ("X-Android-Sent-Millis", "1"),
            ("X-Android-Received-Millis", "2"),
            ("X-Android-Selected-Protocol", "http/1.1"),
            ("X-Android-Response-Source", "NETWORK 200"),
        ] {
            append(&mut answered, name, value).expect("a header");
        }
        let answered: Vec<_> = answered
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_bytes()))
            .collect();
        assert_eq!(answered, [("x-name", "olé".as_bytes())]);
        for (name, value) in [("no name", "a"), ("x-name", "a\r\nb")] {
            assert!(matches!(
                append(&mut Headers::new(), name, value),
                Err(HttpError::Protocol { .. })
            ));
        }
    }
}
