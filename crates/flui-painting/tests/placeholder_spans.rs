//! A placeholder among the spans of a text: the position it takes, which box it belongs to and
//! the link that covers it (ADR-0452 §1, §2).

use flui_painting::typography::{
    InlineSpan, PlaceholderAlignment, PlaceholderOrdinal, PlaceholderSpan, TextSpan, TextStyle,
};

fn fixed() -> PlaceholderSpan {
    PlaceholderSpan::fixed(8.0, 8.0, PlaceholderAlignment::Middle)
}

fn measured() -> PlaceholderSpan {
    PlaceholderSpan::measured(PlaceholderAlignment::Middle)
}

/// A fixed box, then a measured one inside a styled span, then a measured one after it.
fn a_message(name: &str) -> InlineSpan {
    TextSpan::new("Ask ")
        .with_child(fixed())
        .with_child(
            TextSpan::styled(name, TextStyle::new().with_font_size(24.0)).with_child(measured()),
        )
        .with_child(TextSpan::new(" or "))
        .with_child(measured())
        .into()
}

/// The measured placeholders are numbered in document order, whatever fixed ones stand before
/// them, and a tree built again has the same numbers: the n-th belongs to the n-th child however
/// its text has changed.
#[test]
fn a_span_tree_rebuilt_with_the_same_shape_names_the_same_ordinals() {
    let ordinals = |text: &InlineSpan| -> Vec<Option<PlaceholderOrdinal>> {
        let offsets = text.placeholder_offsets();
        let plain = text.to_plain_text();
        for (offset, _) in &offsets {
            assert!(
                plain[*offset..].starts_with('\u{FFFC}'),
                "byte {offset} of {plain:?} is a placeholder's"
            );
        }
        assert_eq!(offsets.len(), plain.matches('\u{FFFC}').count());
        assert_eq!(
            offsets.iter().filter(|(_, at)| at.is_some()).count(),
            text.measured_placeholders()
        );
        offsets.into_iter().map(|(_, ordinal)| ordinal).collect()
    };
    let first = ordinals(&a_message("Ada"));
    let [None, Some(nested), Some(last)] = first[..] else {
        panic!("a fixed box has no ordinal and each measured one has: {first:?}");
    };
    assert!(
        nested < last,
        "a nested placeholder comes before the next span"
    );
    assert_eq!(ordinals(&a_message("Ada")), first, "the same tree");
    assert_eq!(ordinals(&a_message("Grace Hopper")), first, "another text");
    assert_eq!(
        InlineSpan::from(TextSpan::new("a \u{FFFC} in the text")).measured_placeholders(),
        0,
        "the character in a span's own text is no placeholder"
    );
}

/// A link covers a box as it covers text: a link around a chip alone is a link, one whose boxes
/// and text all stand under another link is none, and an empty one is none.
#[test]
fn a_link_covers_a_placeholder_it_holds() {
    let linked = |span: TextSpan| InlineSpan::from(span.with_link("app://outer"));
    let inner = || TextSpan::with_children(vec![measured()]).with_link("app://inner");
    let cases = [
        (
            "a measured box",
            TextSpan::with_children(vec![measured()]),
            1,
        ),
        ("a fixed box", TextSpan::with_children(vec![fixed()]), 1),
        (
            "a box in a span of its own",
            TextSpan::with_children(vec![TextSpan::with_children(vec![measured()])]),
            1,
        ),
        (
            "a box under another link",
            TextSpan::with_children(vec![inner()]),
            1,
        ),
        (
            "a box under another link and one beside it",
            TextSpan::with_children(vec![inner()]).with_child(fixed()),
            2,
        ),
        ("nothing", TextSpan::default(), 0),
        ("an empty text", TextSpan::new(""), 0),
    ];
    for (name, span, links) in cases {
        let text = linked(span);
        assert_eq!(text.links().len(), links, "{name}: {:?}", text.links());
    }
    let nested = linked(TextSpan::with_children(vec![inner()]));
    assert_eq!(nested.links()[0].as_str(), "app://inner");
}

/// A link covers its own text or what stands under it; a span without a link covers nothing,
/// and neither does a child that holds nothing.
#[test]
fn a_link_covers_content_only_where_there_is_some() {
    let empty_child = || TextSpan::with_children(vec![TextSpan::default()]);
    let cases = [
        (
            "text of its own",
            TextSpan::new("a").with_link("app://l"),
            true,
        ),
        ("text and no link", TextSpan::new("a"), false),
        (
            "a child that holds nothing",
            empty_child().with_link("app://l"),
            false,
        ),
    ];
    for (name, span, covers) in cases {
        assert_eq!(span.link_covers_content(), covers, "{name}");
    }
}

/// A placeholder is spoken as its character, and visiting the text spans passes over it.
#[test]
fn a_placeholder_is_spoken_and_holds_no_span_to_visit() {
    let text = TextSpan::new("a ")
        .with_child(measured())
        .with_child(TextSpan::new(" b"));
    assert_eq!(
        InlineSpan::from(text.clone()).to_semantics_text(),
        "a \u{FFFC} b"
    );
    let mut visited = Vec::new();
    text.visit(&mut |span| {
        visited.push(span.text().map(str::to_owned));
        true
    });
    assert_eq!(visited, [Some("a ".to_owned()), Some(" b".to_owned())]);
}
