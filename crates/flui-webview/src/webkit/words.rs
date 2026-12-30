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

    #[test]
    fn a_file_to_keep_is_told_from_one_to_show() {
        assert!(is_an_attachment("Attachment; filename=\"a.pdf\""));
        assert!(is_an_attachment("attachment"));
        assert!(!is_an_attachment("inline; filename=\"attachment\""));
        assert!(!is_an_attachment(""));
    }
}
