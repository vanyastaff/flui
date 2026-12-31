//! What `WebKit` and a server say in words, with no call of theirs.

/// Whether a `Content-Disposition` says that the answer is a file to keep.
pub(super) fn is_an_attachment(disposition: &str) -> bool {
    let kind = disposition.split(';').next().unwrap_or_default();
    kind.trim().eq_ignore_ascii_case("attachment")
}

/// Whether a frame of the page may go to `uri`: to what shows a page, and to no other application.
pub(super) fn is_a_frames(uri: &str) -> bool {
    let scheme = uri.split_once(':').map_or("", |(scheme, _)| scheme);
    ["https", "http", "about", "blob", "data"]
        .iter()
        .any(|page| scheme.eq_ignore_ascii_case(page))
}

/// What `WebKit` calls the address of a text it was handed.
pub(super) const TEXT: &str = "about:blank";

/// The address that `NSURL` says as `uri`. It takes the fragment of an address without a host for
/// a part of its path, and says the place `#two` of a text as `about:blank%23two`.
pub(super) fn address(uri: String) -> String {
    let place = uri.strip_prefix(TEXT).and_then(|at| at.strip_prefix("%23"));
    match place {
        Some(place) => format!("{TEXT}#{place}"),
        None => uri,
    }
}

/// The words of an origin that `WebKit` tells in parts; its port is 0 where it is the scheme's own.
pub(super) fn origin_of(scheme: &str, host: &str, port: isize) -> String {
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    match port {
        0 => format!("{scheme}://{host}"),
        port => format!("{scheme}://{host}:{port}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_origin_is_put_together_from_its_parts() {
        assert_eq!(origin_of("https", "flui.rs", 0), "https://flui.rs");
        assert_eq!(origin_of("http", "::1", 8080), "http://[::1]:8080");
        assert_eq!(origin_of("http", "[::1]", 80), "http://[::1]:80");
    }

    /// Red-check: a frame opens what the system has for the scheme.
    /// ```diff
    /// src/webkit/words.rs
    /// -        .any(|page| scheme.eq_ignore_ascii_case(page))
    /// +        .any(|page| scheme.len() >= page.len())
    /// ```
    #[test]
    fn a_frame_shows_pages_alone() {
        assert!(is_a_frames("HTTPS://flui.rs/"));
        assert!(is_a_frames("about:srcdoc"));
        assert!(!is_a_frames("marketplace-kit://install"));
        assert!(!is_a_frames("tel:112"));
        assert!(!is_a_frames(""));
    }

    /// Red-check: a place in a text is an address of its own.
    /// ```diff
    /// src/webkit/words.rs
    /// -        Some(place) => format!("{TEXT}#{place}"),
    /// +        Some(place) => format!("{TEXT}%23{place}"),
    /// ```
    #[test]
    fn a_place_in_a_text_is_told_by_its_fragment() {
        let said = |uri: &str| address(uri.to_owned());
        assert_eq!(said("about:blank%23two"), "about:blank#two");
        assert_eq!(said("about:blank%23a%23b"), "about:blank#a%23b");
        for as_it_is in [
            "about:blank",
            "about:blank#two%23",
            "about:blanks%23two",
            "https://flui.rs/about:blank%23two",
            "https://flui.rs/a%23b",
            "",
        ] {
            assert_eq!(said(as_it_is), as_it_is);
        }
    }

    #[test]
    fn a_file_to_keep_is_told_from_one_to_show() {
        assert!(is_an_attachment("Attachment; filename=\"a.pdf\""));
        assert!(is_an_attachment("attachment"));
        assert!(!is_an_attachment("inline; filename=\"attachment\""));
        assert!(!is_an_attachment(""));
    }
}
