//! A header value as the text a system stack takes and gives.
//!
//! A value is a string of bytes. A stack whose headers are strings writes one
//! character for each byte (ISO-8859-1), both ways.

use flui_platform::http::{HeaderName, HeaderValue, Headers, HttpError};

/// `value` as text of one character per byte.
pub(crate) fn of_value(value: &HeaderValue) -> String {
    value.as_bytes().iter().copied().map(char::from).collect()
}

/// Adds the header a stack answered as `name` and `value` to `headers`.
///
/// Text with a character past `U+00FF` was decoded from UTF-8, and is encoded
/// back.
///
/// # Errors
///
/// [`HttpError::Protocol`] for what is not a header.
pub(crate) fn append(headers: &mut Headers, name: &str, value: &str) -> Result<(), HttpError> {
    let bytes: Result<Vec<u8>, _> = value.chars().map(|c| u8::try_from(u32::from(c))).collect();
    let value = bytes.unwrap_or_else(|_| value.as_bytes().to_vec());
    let broken = |error: &dyn std::fmt::Display| HttpError::Protocol {
        detail: format!("the response's header {name:?} is broken: {error}"),
    };
    let name = HeaderName::try_new(name).map_err(|error| broken(&error))?;
    let value = HeaderValue::try_new(value).map_err(|error| broken(&error))?;
    headers.append(name, value);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A value's bytes come back as they went, one character each; text that
    /// was decoded from UTF-8 comes back as UTF-8; what is not a header is a
    /// broken response.
    ///
    /// Red-check: encode every value as UTF-8 (a byte past `0x7F` doubles).
    /// ```diff
    /// src/http/header_text.rs
    /// -    let value = bytes.unwrap_or_else(|_| value.as_bytes().to_vec());
    /// +    let _ = bytes;
    /// +    let value = value.as_bytes().to_vec();
    /// ```
    #[test]
    fn a_value_keeps_its_bytes_both_ways() {
        let sent = HeaderValue::try_new(b"ol\xe9").expect("a value");
        assert_eq!(of_value(&sent), "ol\u{e9}");
        let mut headers = Headers::new();
        append(&mut headers, "X-Name", &of_value(&sent)).expect("a header");
        append(&mut headers, "X-Decoded", "\u{440}\u{e9}").expect("a header");
        assert_eq!(headers.get("x-name"), Some(&sent));
        assert_eq!(
            headers.get("x-decoded").map(HeaderValue::as_bytes),
            Some("\u{440}\u{e9}".as_bytes())
        );
        for (name, value) in [("no name", "a"), ("x-name", "a\r\nb")] {
            assert!(matches!(
                append(&mut headers, name, value),
                Err(HttpError::Protocol { .. })
            ));
        }
        assert_eq!(headers.len(), 2);
    }
}
