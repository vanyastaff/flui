//! The launch a page is given (`flui_driver::page_launch`): the origin it is for, and the script
//! that installs it there.

use flui_driver::page_launch::{PageOrigin, preload};
use flui_driver::protocol::launch::{ENDPOINT_EXTRA, PAGE_LAUNCH_GLOBAL, TOKEN_EXTRA};

/// An origin is written as a document's `location.origin` is, whatever its URL goes on with, and
/// only a page's has one.
#[test]
fn a_pages_origin_is_what_its_location_says() {
    for (url, origin) in [
        ("http://127.0.0.1:8080/", "http://127.0.0.1:8080"),
        ("http://127.0.0.1:8080", "http://127.0.0.1:8080"),
        ("HTTP://LocalHost:80/app/?a=http://b#c", "http://localhost"),
        ("https://example.com:443?q", "https://example.com"),
        ("https://example.com:4430#at", "https://example.com:4430"),
        ("http://[::1]:80/", "http://[::1]"),
    ] {
        assert_eq!(
            PageOrigin::of(url).as_ref().map(PageOrigin::as_str),
            Some(origin),
            "{url}"
        );
    }
    for url in [
        "about:blank",
        "file:///app/index.html",
        "http:///",
        "http://me@host/",
        "127.0.0.1:8080",
    ] {
        assert_eq!(PageOrigin::of(url), None, "{url}");
    }
}

#[test]
fn a_preload_installs_the_launch_in_the_apps_own_document() {
    let origin = PageOrigin::of("http://127.0.0.1:8080/").expect("an http URL has an origin");
    let preload = preload(
        &origin,
        &[(ENDPOINT_EXTRA, "__flui_agent"), (TOKEN_EXTRA, "a\"b")],
    );
    for (held, why) in [
        (
            format!("globalThis[\"{PAGE_LAUNCH_GLOBAL}\"]").as_str(),
            "it is installed by the app's name for it",
        ),
        (r#""flui.agent.token":"a\"b""#, "values are JSON"),
        (
            "globalThis.parent !== globalThis",
            "a frame is given no launch",
        ),
        (
            r#"location.origin !== "http://127.0.0.1:8080""#,
            "another site is given no launch",
        ),
    ] {
        assert!(preload.contains(held), "{why}: {preload}");
    }
}
