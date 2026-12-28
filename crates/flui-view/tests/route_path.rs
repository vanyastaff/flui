//! `RoutePath::join_path`, `RoutePathRef::suffix_after` and `RouteSegment`:
//! the joins and cuts a route type with `#[nest]` prints and parses through
//! (ADR-0443 §1).

use std::borrow::Cow;

use flui_view::navigation::{OpenUrlRefused, OpenedUrl, RoutePath, RoutePathRef, RouteSegment};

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
    let segments: Vec<RouteSegment<'_>> = RoutePathRef::from(&path).segments().collect();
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

#[test]
fn the_root_borrows_as_a_path_with_no_segment() {
    for text in ["/", "/?q=1"] {
        let root = location(text);
        let borrowed = RoutePathRef::from(&root);
        assert_eq!(borrowed.segments().count(), 0, "{text} has no segment");
        assert_eq!(borrowed.to_string(), text);
    }
}

/// A sink that accepts `accepted` writes and refuses every one after them.
struct RefusingSink {
    accepted: usize,
}

impl std::fmt::Write for RefusingSink {
    fn write_str(&mut self, _text: &str) -> std::fmt::Result {
        if self.accepted == 0 {
            return Err(std::fmt::Error);
        }
        self.accepted -= 1;
        Ok(())
    }
}

#[test]
fn a_borrowed_path_hands_a_refusing_sink_its_error() {
    use std::fmt::Write as _;

    let path = location("/a?q=1");
    // The path, the `?` and the query are three writes; a refusal at each is
    // returned, not unwrapped.
    for accepted in 0..3 {
        let mut sink = RefusingSink { accepted };
        assert!(
            write!(sink, "{}", RoutePathRef::from(&path)).is_err(),
            "a sink that refuses write {accepted}"
        );
    }
}

#[test]
fn malformed_authorities_are_refused() {
    let invalid = [
        "https://[2001:db8::1]evil.com/note/1",
        "https://[::1/note/1",
        "https://::1]/note/1",
        "https://[]/note/1",
        "https://example.com:80:90/note/1",
        "https://ex ample.com/note/1",
        "https://example.com:99999/note/1",
        "https://[2001:db8::1]:abc/note/1",
        "https://evil.com\\foo@example.com/admin",
        "https://evil.com\\@example.com/admin",
        "https://a@b@example.com/admin",
        "https://user\n@example.com/admin",
        "http://:8080/x",
        "https://%zz/note/1",
        "https://%2/note/1",
        "myapp://a<b>/note/1",
        "https://user\u{0085}@example.com/note/1",
        "https://[example.com]/note/1",
        "http://:/x",
        "http://./x",
        "http://../x",
        "http://.example.com/x",
        "http://example..com/x",
        "http://user@/x",
    ];
    for url in invalid {
        assert!(
            matches!(OpenedUrl::parse(url), Err(OpenUrlRefused::Malformed { .. })),
            "expected Malformed for {url:?}, got {:?}",
            OpenedUrl::parse(url)
        );
    }

    let valid = [
        ("https://[2001:db8::1]/note/1", Some("[2001:db8::1]"), None),
        (
            "https://[2001:0DB8:0000:0000:0000:0000:0000:0001]:8443/note/1",
            Some("[2001:db8::1]"),
            Some(8443),
        ),
        (
            "http://[0:0:0:0:0:0:0:1]:8080/note/1",
            Some("[::1]"),
            Some(8080),
        ),
        (
            "https://[v1.fe80::a+en1]:443/note/1",
            Some("[v1.fe80::a+en1]"),
            Some(443),
        ),
        (
            "https://user%40org:p%3Aw@example%2dhost.com.:443/note/1",
            Some("example%2dhost.com"),
            Some(443),
        ),
        (
            "https://user@example.com.:443/note/1",
            Some("example.com"),
            Some(443),
        ),
        ("https://example.com:/note/1", Some("example.com"), None),
        ("myapp:///note/3", None, None),
    ];
    for (url, expected_host, expected_port) in valid {
        let parsed = OpenedUrl::parse(url).unwrap_or_else(|err| panic!("{url:?}: {err}"));
        assert_eq!(parsed.host(), expected_host, "{url:?}");
        assert_eq!(parsed.port(), expected_port, "{url:?}");
    }

    // Equivalent IPv6 spellings canonicalize to one host string for RFC 6454
    // `same_origin` and `OpenDeclarations::admit`.
    let loopback_short = OpenedUrl::parse("http://[::1]:8080/").expect("short loopback");
    let loopback_long =
        OpenedUrl::parse("http://[0:0:0:0:0:0:0:1]:8080/note/1").expect("expanded loopback");
    assert!(loopback_short.same_origin(&loopback_long));
    let decl =
        flui_view::navigation::OpenDeclarations::new().associated_domains(&["[2001:0db8::1]"]);
    let ipv6_url = OpenedUrl::parse("https://[2001:db8::1]/note/1").expect("ipv6 url");
    assert_eq!(decl.admit(&ipv6_url, None), Ok(()));
}
