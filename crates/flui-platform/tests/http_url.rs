//! Which strings are addresses of a request, how each is written, and where a
//! reference leads from one.

use flui_platform::http::{HttpError, HttpUrl, InvalidUrl};

fn written(url: &str) -> String {
    HttpUrl::try_new(url)
        .unwrap_or_else(|error| panic!("{url:?} is an address: {error}"))
        .to_string()
}

/// One address is written one way, whatever it was given as; writing it again
/// changes nothing.
#[test]
fn an_address_is_written_one_way() {
    for (given, expected) in [
        ("https://example.test", "https://example.test/"),
        ("HTTPS://Example.TEST/Path", "https://example.test/Path"),
        ("https://example.test:443/a", "https://example.test/a"),
        ("http://example.test:80/a", "http://example.test/a"),
        ("http://example.test:443/a", "http://example.test:443/a"),
        ("https://example.test:/a", "https://example.test/a"),
        ("http://127.0.0.1:08080/", "http://127.0.0.1:8080/"),
        ("http://[::1]:8080/a", "http://[::1]:8080/a"),
        ("http://[FE80::1]/a", "http://[fe80::1]/a"),
        ("http://[0:0:0:0:0:0:0:1]/", "http://[::1]/"),
        (
            "http://[2001:DB8:0:0:1::0:1]/",
            "http://[2001:db8::1:0:0:1]/",
        ),
        ("http://[::ffff:192.0.2.1]:8080/", "http://192.0.2.1:8080/"),
        ("http://[::ffff:7f00:1]/", "http://127.0.0.1/"),
        ("http://localhost./", "http://localhost./"),
        ("http://192.0.2.1./", "http://192.0.2.1/"),
        ("http://127.1/", "http://127.0.0.1/"),
        ("http://192.168.257/", "http://192.168.1.1/"),
        ("http://2130706433/", "http://127.0.0.1/"),
        ("http://0x7F.1/", "http://127.0.0.1/"),
        ("http://0xffffffff/", "http://255.255.255.255/"),
        ("http://010.0.0.1/", "http://8.0.0.1/"),
        ("http://0x/", "http://0.0.0.0/"),
        (
            "http://1.2.3.4.example.test/",
            "http://1.2.3.4.example.test/",
        ),
        ("http://0xffg/", "http://0xffg/"),
        ("https://xn--e1afmkfd.test/", "https://xn--e1afmkfd.test/"),
        ("https://a_b.example.test/", "https://a_b.example.test/"),
        ("https://example.test?q=1", "https://example.test/?q=1"),
        ("https://example.test/a#top", "https://example.test/a"),
        ("https://example.test/a?q#top?x", "https://example.test/a?q"),
        ("https://example.test#top", "https://example.test/"),
        (
            "https://example.test/a/./b/../c",
            "https://example.test/a/c",
        ),
        ("https://example.test/../a", "https://example.test/a"),
        ("https://example.test/a/..", "https://example.test/"),
        (
            "https://example.test/a?b/../c",
            "https://example.test/a?b/../c",
        ),
        ("https://example.test/a b", "https://example.test/a%20b"),
        ("https://example.test/a%20b", "https://example.test/a%20b"),
        ("https://example.test/a%2Fb", "https://example.test/a%2Fb"),
        ("https://example.test/%c3%A9", "https://example.test/%c3%A9"),
        (
            "https://example.test/100%?a=50%&b=%zz&c=%2",
            "https://example.test/100%25?a=50%25&b=%25zz&c=%252",
        ),
        ("https://example.test/a/%2e/b", "https://example.test/a/b"),
        (
            "https://example.test/a/b/%2E%2e/.%2e/c",
            "https://example.test/c",
        ),
        ("https://example.test/a/%2e.", "https://example.test/"),
        (
            "https://example.test/a/.../%2e%2e%2e/%2ea",
            "https://example.test/a/.../%2e%2e%2e/%2ea",
        ),
        (
            "https://example.test/a?b/%2e%2e/c",
            "https://example.test/a?b/%2e%2e/c",
        ),
        (
            "https://example.test/it's?q='a'&b=%27",
            "https://example.test/it's?q=%27a%27&b=%27",
        ),
        (
            "https://example.test/\u{43a}?\u{43a}=\"<>\"",
            "https://example.test/%D0%BA?%D0%BA=%22%3C%3E%22",
        ),
    ] {
        let once = written(given);
        assert_eq!(once, expected, "{given:?}");
        assert_eq!(written(&once), once, "{given:?} written again");
    }
}

/// The parts a network stack is handed are those of the written address.
#[test]
fn an_address_gives_its_parts() {
    for (url, scheme, host, port, origin, target) in [
        (
            "https://Example.test/a/b?q=1",
            "https",
            "example.test",
            443,
            "https://example.test",
            "/a/b?q=1",
        ),
        (
            "http://[::1]:8080",
            "http",
            "[::1]",
            8080,
            "http://[::1]:8080",
            "/",
        ),
        (
            "http://example.test?q",
            "http",
            "example.test",
            80,
            "http://example.test",
            "/?q",
        ),
    ] {
        let parsed = HttpUrl::try_new(url).expect("an address");
        assert_eq!(
            (
                parsed.scheme(),
                parsed.host(),
                parsed.port(),
                parsed.origin(),
                parsed.path_and_query()
            ),
            (scheme, host, port, origin, target),
            "{url:?}"
        );
        assert_eq!(parsed.is_secure(), scheme == "https");
    }
}

/// What is not an address is refused for the rule it breaks, and the error
/// carries neither its query nor its password.
#[test]
fn a_string_that_is_no_address_is_refused_with_its_reason() {
    for (url, reason, shown) in [
        ("", InvalidUrl::Scheme, ""),
        ("/image.png", InvalidUrl::Scheme, "/image.png"),
        ("//example.test/a", InvalidUrl::Scheme, "//example.test/a"),
        ("file:///etc/hosts", InvalidUrl::Scheme, "file:///etc/hosts"),
        (
            "javascript:alert(1)",
            InvalidUrl::Scheme,
            "javascript:alert(1)",
        ),
        (
            "https:/example.test",
            InvalidUrl::Scheme,
            "https:/example.test",
        ),
        ("https://", InvalidUrl::Host, "https://"),
        ("https:///a", InvalidUrl::Host, "https:///a"),
        ("https://:80/", InvalidUrl::Host, "https://:80/"),
        (
            "https://exa mple.test/",
            InvalidUrl::Host,
            "https://exa mple.test/",
        ),
        (
            "https://\u{43f}.test/",
            InvalidUrl::Host,
            "https://\u{43f}.test/",
        ),
        (
            "https://%65xample.test/",
            InvalidUrl::Host,
            "https://%65xample.test/",
        ),
        ("http://[::1/", InvalidUrl::Host, "http://[::1/"),
        ("http://[::g]/", InvalidUrl::Host, "http://[::g]/"),
        ("http://[::1]a/", InvalidUrl::Host, "http://[::1]a/"),
        ("http://256.1.1.1/", InvalidUrl::Host, "http://256.1.1.1/"),
        ("http://1.2.3.4.5/", InvalidUrl::Host, "http://1.2.3.4.5/"),
        ("http://1.2.3.256/", InvalidUrl::Host, "http://1.2.3.256/"),
        ("http://1.2.65536/", InvalidUrl::Host, "http://1.2.65536/"),
        ("http://4294967296/", InvalidUrl::Host, "http://4294967296/"),
        ("http://1..2/", InvalidUrl::Host, "http://1..2/"),
        ("http://08.0.0.1/", InvalidUrl::Host, "http://08.0.0.1/"),
        ("http://example.09/", InvalidUrl::Host, "http://example.09/"),
        (
            "http://example.test:x/",
            InvalidUrl::Port,
            "http://example.test:x/",
        ),
        (
            "http://example.test:+1/",
            InvalidUrl::Port,
            "http://example.test:+1/",
        ),
        (
            "http://example.test:65536/",
            InvalidUrl::Port,
            "http://example.test:65536/",
        ),
        (
            "https://user:secret@example.test/a?token=1",
            InvalidUrl::Credentials,
            "https://..@example.test/a?..",
        ),
        (
            "https://user@example.test",
            InvalidUrl::Credentials,
            "https://..@example.test",
        ),
        (
            "https://user:pass/secret@example.test/a",
            InvalidUrl::Port,
            "https://..@example.test/a",
        ),
        (
            "https://user:pass?secret@example.test/a",
            InvalidUrl::Port,
            "https://..",
        ),
        (
            "https://exa mple.test/#access_token=secret",
            InvalidUrl::Host,
            "https://exa mple.test/#..",
        ),
        (
            "user:secret@example.test?next=https://other.test",
            InvalidUrl::Scheme,
            "..@example.test?..",
        ),
        (
            "https://example.test/a\r\nb",
            InvalidUrl::ControlCharacter,
            "https://example.test/a\r\nb",
        ),
        (
            "https://exam\tple.test/?key=1",
            InvalidUrl::ControlCharacter,
            "https://exam\tple.test/?..",
        ),
    ] {
        assert_eq!(
            HttpUrl::try_new(url),
            Err(HttpError::InvalidUrl {
                url: shown.to_owned(),
                reason,
            }),
            "{url:?}"
        );
    }
}

/// An address past the bound is refused, as given and as written: encoding
/// makes it longer.
#[test]
fn an_address_past_the_bound_is_refused() {
    let of_length = |filler: &str, length: usize| {
        let start = "https://example.test/";
        let count = (length - start.len()) / filler.len();
        format!("{start}{}", filler.repeat(count))
    };
    let longest = of_length("a", HttpUrl::MAX_LEN);
    assert_eq!(written(&longest).len(), HttpUrl::MAX_LEN);
    for (what, url) in [
        ("a byte too long", format!("{longest}a")),
        (
            "too long once encoded",
            of_length(" ", HttpUrl::MAX_LEN / 2),
        ),
    ] {
        let error = HttpUrl::try_new(&url).expect_err(what);
        assert!(
            matches!(
                &error,
                HttpError::InvalidUrl { url, reason: InvalidUrl::TooLong } if url.len() < 512
            ),
            "{what}: {error:?}"
        );
    }
}

/// `Debug`, which reaches logs, hides the query.
#[test]
fn the_debug_text_hides_the_query() {
    let signed = HttpUrl::try_new("https://example.test/a?signature=secret").expect("an address");
    assert_eq!(format!("{signed:?}"), "HttpUrl(https://example.test/a?..)");
    assert_eq!(
        signed.to_string(),
        "https://example.test/a?signature=secret"
    );
}

/// The reference resolution examples of RFC 3986 §5.4, and what a `Location`
/// carries besides: a fragment goes, and a scheme that is not HTTP is refused.
#[test]
fn a_reference_leads_where_the_standard_says() {
    let base = HttpUrl::try_new("http://a/b/c/d;p?q").expect("an address");
    for (reference, expected) in [
        ("g", "http://a/b/c/g"),
        ("./g", "http://a/b/c/g"),
        ("g/", "http://a/b/c/g/"),
        ("/g", "http://a/g"),
        ("//g", "http://g/"),
        ("?y", "http://a/b/c/d;p?y"),
        ("g?y", "http://a/b/c/g?y"),
        ("#s", "http://a/b/c/d;p?q"),
        ("g#s", "http://a/b/c/g"),
        ("g?y#s", "http://a/b/c/g?y"),
        (";x", "http://a/b/c/;x"),
        ("g;x", "http://a/b/c/g;x"),
        ("", "http://a/b/c/d;p?q"),
        (".", "http://a/b/c/"),
        ("./", "http://a/b/c/"),
        ("..", "http://a/b/"),
        ("../", "http://a/b/"),
        ("../g", "http://a/b/g"),
        ("../..", "http://a/"),
        ("../../g", "http://a/g"),
        ("../../../g", "http://a/g"),
        ("/./g", "http://a/g"),
        ("/../g", "http://a/g"),
        ("g.", "http://a/b/c/g."),
        ("..g", "http://a/b/c/..g"),
        ("./../g", "http://a/b/g"),
        ("g/./h", "http://a/b/c/g/h"),
        ("g/../h", "http://a/b/c/h"),
        ("g;x=1/../y", "http://a/b/c/y"),
        ("g?y/../x", "http://a/b/c/g?y/../x"),
        ("https://b/c", "https://b/c"),
        ("a:b/c", ""),
        ("./a:b/c", "http://a/b/c/a:b/c"),
        ("mailto:a@b", ""),
    ] {
        let joined = base.join(reference).map(|url| url.to_string());
        if expected.is_empty() {
            assert!(
                matches!(joined, Err(HttpError::InvalidUrl { .. })),
                "{reference:?}: {joined:?}"
            );
        } else {
            assert_eq!(joined.as_deref(), Ok(expected), "{reference:?}");
        }
    }
}
