//! The Uniform Type Identifiers a pasteboard names its representations by.

#![forbid(unsafe_code)]

#[cfg(any(apple_host, test))]
use std::borrow::Cow;

use flui_platform::{ClipboardFormat, transfer::data::Mime};

/// The media types the system has an identifier of its own for, each with it. Any other media
/// type is its own identifier. The first identifier of a type is the one it is written under.
const NAMED: [(&str, &str); 9] = [
    ("text/plain", "public.utf8-plain-text"),
    ("text/html", "public.html"),
    ("text/uri-list", "public.file-url"),
    // A link: a list of one, as a file is.
    ("text/uri-list", "public.url"),
    ("image/png", "public.png"),
    ("image/jpeg", "public.jpeg"),
    ("image/tiff", "public.tiff"),
    ("image/gif", "com.compuserve.gif"),
    ("application/pdf", "com.adobe.pdf"),
];

/// Map a [`ClipboardFormat`] to its Apple Uniform Type Identifier (UTI).
#[must_use]
pub(crate) fn uti_for_format(format: &ClipboardFormat) -> &str {
    match format {
        ClipboardFormat::Text => "public.utf8-plain-text",
        ClipboardFormat::Html => "public.html",
        ClipboardFormat::Media(mime) => uti_for_mime(mime),
        _ => "",
    }
}

/// Map a [`Mime`] type to its Apple UTI, falling back to the raw MIME string
/// for application-defined custom types.
#[must_use]
pub(crate) fn uti_for_mime(mime: &Mime) -> &str {
    NAMED
        .iter()
        .find(|(media_type, _)| *media_type == mime.as_str())
        .map_or(mime.as_str(), |(_, uti)| uti)
}

/// The one URI of a `text/uri-list` and the identifier the system's applications read it under, a
/// file's or a link's; `None` for any other type and for a list of several.
///
/// The bytes of a list end its line, which no `NSURL` reads; the URI alone pastes into the Finder or a
/// browser.
#[cfg(any(apple_host, test))]
#[must_use]
pub(crate) fn one_uri<'a>(mime: &Mime, bytes: &'a [u8]) -> Option<(&'static str, &'a str)> {
    if mime.essence() != "text/uri-list" {
        return None;
    }
    let mut uris = std::str::from_utf8(bytes)
        .ok()?
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'));
    let uri = uris.next()?;
    let is_file = uri
        .get(..5)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("file:"));
    uris.next().is_none().then_some(if is_file {
        ("public.file-url", uri)
    } else {
        ("public.url", uri)
    })
}

/// The identifier under which a drag offers a media type the table does not know. An item of a drag
/// takes identifiers alone, whose alphabet is letters, digits, dots and hyphens, so every other byte,
/// and a capital, is a hyphen and its two hexadecimal digits.
#[cfg(any(apple_host, test))]
const MEDIA_TYPE_PREFIX: &str = "dev.flui.media-type.";

/// The identifier an item of a drag offers `media_type` under, which [`media_type_of`] reads back.
#[cfg(any(target_os = "macos", test))]
#[must_use]
pub(crate) fn item_type_of(media_type: &str) -> Cow<'static, str> {
    if let Some((_, uti)) = NAMED.iter().find(|(known, _)| *known == media_type) {
        return Cow::Borrowed(uti);
    }
    let mut name = String::from(MEDIA_TYPE_PREFIX);
    for byte in media_type.bytes() {
        if byte.is_ascii_lowercase() || byte.is_ascii_digit() {
            name.push(char::from(byte));
        } else {
            name.push('-');
            for half in [byte >> 4, byte & 0xF] {
                name.extend(char::from_digit(u32::from(half), 16));
            }
        }
    }
    Cow::Owned(name)
}

/// The media type [`item_type_of`] wrote as `name`; `None` for any other name.
#[cfg(any(apple_host, test))]
fn media_type_in(name: &str) -> Option<String> {
    let mut bytes = name.strip_prefix(MEDIA_TYPE_PREFIX)?.bytes();
    let mut media_type = Vec::new();
    while let Some(byte) = bytes.next() {
        media_type.push(if byte == b'-' {
            let mut half = || char::from(bytes.next()?).to_digit(16);
            u8::try_from(half()? * 16 + half()?).ok()?
        } else {
            byte
        });
    }
    String::from_utf8(media_type).ok()
}

/// The media type the pasteboard type `name` carries: that of an identifier the table knows,
/// one a drag of FLUI wrote ([`item_type_of`]), or
/// `name` itself, which is one where an application wrote its own ([`uti_for_mime`]).
#[cfg(any(apple_host, test))]
#[must_use]
pub(crate) fn media_type_of(name: &str) -> Cow<'_, str> {
    if let Some((media_type, _)) = NAMED.iter().find(|(_, uti)| *uti == name) {
        return Cow::Borrowed(media_type);
    }
    media_type_in(name).map_or(Cow::Borrowed(name), Cow::Owned)
}

/// Every identifier of the table.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn named_utis() -> impl Iterator<Item = &'static str> {
    NAMED.iter().map(|(_, uti)| *uti)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_uti_mapping_covers_standard_and_custom_mime() {
        assert_eq!(
            uti_for_format(&ClipboardFormat::Text),
            "public.utf8-plain-text"
        );
        assert_eq!(uti_for_format(&ClipboardFormat::Html), "public.html");
        let png = Mime::new("image/png");
        assert_eq!(uti_for_format(&ClipboardFormat::Media(png)), "public.png");
        let custom = Mime::new("application/x-flui-node");
        assert_eq!(
            uti_for_format(&ClipboardFormat::Media(custom)),
            "application/x-flui-node"
        );
    }

    #[test]
    fn a_pasteboard_type_names_the_media_type_it_was_written_for() {
        for uti in named_utis() {
            let mime = Mime::new(&media_type_of(uti));
            assert!(
                named_utis().any(|known| known == uti_for_mime(&mime)),
                "{uti}"
            );
        }
        assert_eq!(media_type_of("public.url"), "text/uri-list");
        assert_eq!(
            uti_for_mime(&Mime::new("text/uri-list")),
            "public.file-url",
            "a list is written as files"
        );
        assert_eq!(
            media_type_of("application/x-flui-node"),
            "application/x-flui-node"
        );
    }

    #[test]
    fn a_drag_names_any_media_type_by_an_identifier_it_is_read_back_from() {
        assert_eq!(item_type_of("image/png"), "public.png");
        for media_type in ["application/x-flui-node", "text/x-É; charset=\"UTF-8\""] {
            let name = item_type_of(media_type);
            assert!(
                (name.bytes()).all(|byte| byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || b".-".contains(&byte)),
                "{name}"
            );
            assert_eq!(media_type_of(&name), media_type);
        }
        // Another's name under the prefix is no media type of ours.
        for name in ["dev.flui.media-type.a-2", "dev.flui.media-type.-ff"] {
            assert_eq!(media_type_of(name), name);
        }
    }

    /// One file or link goes under the type the system's applications paste, without the line end a
    /// list has; a list of several has no such type.
    #[test]
    fn a_list_of_one_is_a_file_or_a_link_of_the_systems_own() {
        let list = Mime::new("text/uri-list");
        for (bytes, expected) in [
            (
                "file:///a%20b\r\n",
                Some(("public.file-url", "file:///a%20b")),
            ),
            (
                "# a comment\r\nhttps://flui.dev/\r\n",
                Some(("public.url", "https://flui.dev/")),
            ),
            ("FILE:///a", Some(("public.file-url", "FILE:///a"))),
            ("file:///a\r\nfile:///b\r\n", None),
            ("", None),
        ] {
            assert_eq!(one_uri(&list, bytes.as_bytes()), expected, "{bytes:?}");
        }
        assert_eq!(one_uri(&list, b"\xff"), None);
        assert_eq!(one_uri(&Mime::new("text/plain"), b"file:///a"), None);
    }
}
