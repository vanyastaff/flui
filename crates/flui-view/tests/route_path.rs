//! `RoutePath::join_path`, `RoutePathRef::suffix_after` and `RouteSegment`:
//! the joins and cuts a route type with `#[nest]` prints and parses through
//! (ADR-0443 §1).

use std::borrow::Cow;

use flui_view::navigation::{RoutePath, RoutePathRef};

fn location(text: &str) -> RoutePath {
    RoutePath::parse(text).expect("a valid location")
}

#[test]
fn join_path_appends_segments_and_then_query_pairs() {
    let cases: [(&str, &str, &str); 9] = [
        ("/", "/", "/"),
        ("/settings", "/", "/settings"),
        ("/", "/privacy", "/privacy"),
        ("/settings", "/privacy?q=1", "/settings/privacy?q=1"),
        // A child at `/` with a query prints the prefix and the query.
        ("/org/7", "/?x=1", "/org/7?x=1"),
        // A query on `self` stays after the joined segments, the suffix's
        // pairs after it.
        ("/a?x=1", "/b?y=2", "/a/b?x=1&y=2"),
        ("/a?x=1", "/", "/a?x=1"),
        ("/?x=1", "/b", "/b?x=1"),
        // A suffix whose query held only empty pairs has none.
        ("/a", "/b?&&", "/a/b"),
    ];
    for (prefix, suffix, joined) in cases {
        let result = location(prefix).join_path(&location(suffix));
        assert_eq!(result.as_str(), joined, "{prefix} joined with {suffix}");
        assert_eq!(result, location(joined), "{prefix} joined with {suffix}");
    }
}

#[test]
fn suffix_after_cuts_whole_segments_and_keeps_the_query() {
    let path = location("/a/%C3%A9t%C3%A9/c?q=1");
    let cases: [(usize, &str); 5] = [
        (0, "/a/%C3%A9t%C3%A9/c?q=1"),
        (1, "/%C3%A9t%C3%A9/c?q=1"),
        (2, "/c?q=1"),
        (3, "/?q=1"),
        (7, "/?q=1"),
    ];
    for (segments, suffix) in cases {
        let cut = RoutePathRef::from(&path).suffix_after(segments);
        assert_eq!(cut.to_string(), suffix, "after {segments}");
        assert_eq!(cut.to_route_path(), location(suffix), "after {segments}");
    }
    let root = location("/");
    assert_eq!(RoutePathRef::from(&root).suffix_after(1).to_string(), "/");
}

#[test]
fn a_segment_is_compared_and_decoded_as_its_text_spells_it() {
    let path = location("/%C3%A9t%C3%A9/plain/a%2Fb");
    let segments: Vec<_> = RoutePathRef::from(&path).segments().collect();
    let [cafe, plain, slash] = segments.as_slice() else {
        panic!("three segments: {segments:?}");
    };
    assert!(cafe.decodes_to("été"));
    assert!(!cafe.decodes_to("ét"), "a prefix of the decoded text");
    assert!(!cafe.decodes_to("été!"), "a longer text");
    assert!(!cafe.decodes_to("%C3%A9t%C3%A9"), "the escaped spelling");
    assert!(slash.decodes_to("a/b"));
    assert!(matches!(plain.decoded(), Cow::Borrowed("plain")));
    assert!(matches!(cafe.decoded(), Cow::Owned(ref text) if text == "été"));
    assert_eq!(
        path.segments().collect::<Vec<Cow<'_, str>>>(),
        ["été", "plain", "a/b"]
    );
}
