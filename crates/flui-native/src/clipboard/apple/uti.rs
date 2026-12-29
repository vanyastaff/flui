//! The Uniform Type Identifiers a pasteboard names its representations by.

#![forbid(unsafe_code)]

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

/// The media type the pasteboard type `name` carries: that of an identifier the table knows, or
/// `name` itself, which is one where an application wrote its own ([`uti_for_mime`]).
#[cfg(any(target_os = "macos", test))]
#[must_use]
pub(crate) fn media_type_of(name: &str) -> &str {
    NAMED
        .iter()
        .find(|(_, uti)| *uti == name)
        .map_or(name, |(media_type, _)| media_type)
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
            let mime = Mime::new(media_type_of(uti));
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
}
