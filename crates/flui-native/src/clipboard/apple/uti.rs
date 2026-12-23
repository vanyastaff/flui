//! The Uniform Type Identifiers a pasteboard names its representations by.

#![forbid(unsafe_code)]

use flui_platform::{ClipboardFormat, transfer::data::Mime};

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
    match mime.as_str() {
        "text/plain" => "public.utf8-plain-text",
        "text/html" => "public.html",
        "image/png" => "public.png",
        "image/jpeg" => "public.jpeg",
        "image/tiff" => "public.tiff",
        "text/uri-list" => "public.file-url",
        other => other,
    }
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
}
