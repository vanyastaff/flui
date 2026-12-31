//! `#[derive(Routable)]` (ADR-0330 §1, ADR-0443 §1) through the crate's public
//! surface: the round trip over generated values, the typed errors,
//! specificity, the back-stack a derived type opens with, and child route
//! types nested below a prefix.

use std::any::TypeId;

use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};
use flui_view::navigation::{RouteParseError, RoutePath};
use flui_widgets::__derive::Nest;
use flui_widgets::{Nested, ResultType, Routable};
use proptest::prelude::*;

#[derive(Routable, Debug, Clone, PartialEq)]
enum TestRoute {
    #[route("/")]
    Home,
    #[route("/note/:id")]
    Note { id: u32 },
    #[route("/user/:uid/post/:pid")]
    UserPost { uid: u64, pid: i32 },
    #[route("/tag/:name")]
    Tag { name: String },
    // Declared before the literal sibling it must lose to.
    #[route("/s/:slug")]
    Slug { slug: String },
    #[route("/s/new")]
    SNew,
    #[route("/search")]
    Search {
        #[query]
        q: Option<String>,
        #[query(rename = "tag")]
        tags: Vec<String>,
        #[query]
        page: u32,
    },
    #[route("/été/:s")]
    Cafe { s: String },
}

fn non_empty() -> impl Strategy<Value = String> {
    any::<String>().prop_filter("a segment prints non-empty", |s| !s.is_empty())
}

fn route() -> impl Strategy<Value = TestRoute> {
    prop_oneof![
        Just(TestRoute::Home),
        any::<u32>().prop_map(|id| TestRoute::Note { id }),
        (any::<u64>(), any::<i32>()).prop_map(|(uid, pid)| TestRoute::UserPost { uid, pid }),
        non_empty().prop_map(|name| TestRoute::Tag { name }),
        non_empty()
            .prop_filter("the literal sibling claims `new`", |s| s != "new")
            .prop_map(|slug| TestRoute::Slug { slug }),
        Just(TestRoute::SNew),
        non_empty().prop_map(|s| TestRoute::Cafe { s }),
        (
            proptest::option::of(any::<String>()),
            proptest::collection::vec(any::<String>(), 0..4),
            any::<u32>(),
        )
            .prop_map(|(q, tags, page)| TestRoute::Search { q, tags, page }),
    ]
}

proptest! {
    #[test]
    fn derived_routable_round_trips(route in route()) {
        let path = route.to_path();
        prop_assert_eq!(TestRoute::from_path(&path), Ok(route.clone()));
        // The printed location parses back to the same path, too.
        prop_assert_eq!(TestRoute::parse(path.as_str()), Ok(route));
    }
}

fn canonical_location(input: &str, expected: &str, name: &str) {
    let path = flui_view::navigation::RoutePath::parse(input).expect("valid encoded location");
    assert_eq!(path.as_str(), expected);
    assert_eq!(
        TestRoute::from_path(&path),
        Ok(TestRoute::Tag {
            name: name.to_owned()
        }),
    );
    assert_eq!(
        TestRoute::Tag {
            name: name.to_owned()
        }
        .to_path(),
        path
    );
    assert_eq!(
        path.prefixes()
            .map(|prefix| prefix.to_string())
            .collect::<Vec<_>>(),
        ["/", "/tag", expected],
    );
}

fn lowercase_escapes_preserve_segment_boundaries() {
    canonical_location("/tag/a%2fb/", "/tag/a%2Fb", "a/b");
}
fn percent_is_decoded_once() {
    canonical_location("/tag/%252f", "/tag/%252f", "%2f");
}
fn plus_is_literal_path_data() {
    canonical_location("/tag/a+b", "/tag/a+b", "a+b");
}
fn reserved_delimiters_are_segment_data() {
    canonical_location("/tag/%3f%23%25", "/tag/%3F%23%25", "?#%");
}
fn unicode_is_encoded_as_utf8_bytes() {
    canonical_location("/tag/雪💖", "/tag/%E9%9B%AA%F0%9F%92%96", "雪💖");
}
fn controls_and_backslashes_are_encoded() {
    canonical_location("/tag/\0\t\u{7f}\\", "/tag/%00%09%7F%5C", "\0\t\u{7f}\\");
}
fn readable_path_punctuation_is_preserved() {
    canonical_location(
        "/tag/-._~!$&'()*+,;=:@[]^|",
        "/tag/-._~!$&'()*+,;=:@[]^|",
        "-._~!$&'()*+,;=:@[]^|",
    );
}
fn dot_segments_are_literal_route_values() {
    canonical_location("/tag/%2e%2e", "/tag/..", "..");
}
fn malformed_location(input: &str) {
    assert!(
        matches!(
            flui_view::navigation::RoutePath::parse(input),
            Err(flui_view::navigation::RouteParseError::Malformed { location, .. }) if location == input
        ),
        "invalid location must be rejected without replacing data: {input:?}"
    );
}
fn missing_escape_digits_are_rejected() {
    malformed_location("/tag/%");
}
fn short_escape_is_rejected() {
    malformed_location("/tag/%0");
}
fn non_hex_escape_is_rejected() {
    malformed_location("/tag/%g0");
}
fn raw_fragment_is_rejected() {
    malformed_location("/tag/x#y");
}
fn invalid_utf8_byte_is_rejected() {
    malformed_location("/tag/%FF");
}
fn overlong_utf8_is_rejected() {
    malformed_location("/tag/%C0%AF");
}
fn utf8_surrogate_is_rejected() {
    malformed_location("/tag/%ED%A0%80");
}
fn truncated_utf8_is_rejected() {
    malformed_location("/tag/%E2%82");
}
fn out_of_range_unicode_is_rejected() {
    malformed_location("/tag/%F4%90%80%80");
}
fn query_location(input: &str, expected: &str, pairs: &[(&str, &str)]) {
    let path = flui_view::navigation::RoutePath::parse(input).expect("valid encoded location");
    assert_eq!(path.as_str(), expected, "{input:?}");
    let read: Vec<(String, String)> = path
        .query()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    let pairs: Vec<(String, String)> = pairs
        .iter()
        .map(|&(key, value)| (key.to_owned(), value.to_owned()))
        .collect();
    assert_eq!(read, pairs, "{input:?}");
    assert_eq!(
        flui_view::navigation::RoutePath::parse(expected).as_ref(),
        Ok(&path),
        "the printed location parses back"
    );
}
fn query_plus_is_a_space() {
    query_location("/search?q=a+b", "/search?q=a%20b", &[("q", "a b")]);
}
fn query_encoded_plus_is_a_plus() {
    query_location("/search?q=a%2bb", "/search?q=a%2Bb", &[("q", "a+b")]);
}
fn query_keeps_order_and_repeats() {
    query_location(
        "/s?tag=b&page=2&tag=a",
        "/s?tag=b&page=2&tag=a",
        &[("tag", "b"), ("page", "2"), ("tag", "a")],
    );
}
fn query_empty_value_prints_the_bare_key() {
    query_location("/s?flag=&x", "/s?flag&x", &[("flag", ""), ("x", "")]);
}
fn query_empty_pairs_are_dropped() {
    query_location("/s/?&&q=1&", "/s?q=1", &[("q", "1")]);
    query_location("/?", "/", &[]);
    query_location("/s?=&q=1&=", "/s?q=1", &[("q", "1")]);
    assert_eq!(
        flui_view::navigation::RoutePath::root()
            .with_query("", "")
            .as_str(),
        "/",
        "a pair with no key and no value appends nothing"
    );
}
fn query_delimiters_are_value_data() {
    query_location(
        "/s?k=%26%3D%23&a=b?c/d",
        "/s?k=%26%3D%23&a=b?c/d",
        &[("k", "&=#"), ("a", "b?c/d")],
    );
}
fn query_bad_escape_is_rejected() {
    malformed_location("/s?q=%");
    malformed_location("/s?q=%FF");
}
fn query_is_kept_by_the_last_prefix_only() {
    let path = flui_view::navigation::RoutePath::parse("/a/b?q=1").expect("valid location");
    assert_eq!(
        path.prefixes()
            .map(|prefix| prefix.to_string())
            .collect::<Vec<_>>(),
        ["/", "/a", "/a/b?q=1"],
    );
    let root = flui_view::navigation::RoutePath::parse("/?q=1").expect("valid location");
    assert_eq!(
        root.prefixes()
            .map(|prefix| prefix.to_string())
            .collect::<Vec<_>>(),
        ["/?q=1"],
    );
    assert_eq!(
        flui_view::navigation::RoutePath::root()
            .with_query("q", 1)
            .join("a")
            .as_str(),
        "/a?q=1",
        "a segment joins before the query"
    );
}
fn query_fields_parse_and_default() {
    let parse = |location: &str| {
        TestRoute::from_path(
            &flui_view::navigation::RoutePath::parse(location).expect("valid location"),
        )
    };
    assert_eq!(
        parse("/search?tag=a&utm=x&q=rust&tag=b&page=2"),
        Ok(TestRoute::Search {
            q: Some("rust".to_owned()),
            tags: vec!["a".to_owned(), "b".to_owned()],
            page: 2,
        }),
        "unknown keys are ignored"
    );
    assert_eq!(
        parse("/search"),
        Ok(TestRoute::Search {
            q: None,
            tags: Vec::new(),
            page: 0,
        })
    );
    assert_eq!(
        parse("/search?page=two"),
        Err(flui_view::navigation::RouteParseError::Param {
            path: flui_view::navigation::RoutePath::parse("/search?page=two")
                .expect("valid location"),
            field: "page",
            segment: "two".to_owned(),
        })
    );
    assert_eq!(
        TestRoute::back_stack(
            &flui_view::navigation::RoutePath::parse("/search?q=a").expect("valid")
        ),
        Ok(vec![
            TestRoute::Home,
            TestRoute::Search {
                q: Some("a".to_owned()),
                tags: Vec::new(),
                page: 0,
            }
        ]),
        "the page below opens without the query"
    );
}
#[test]
fn route_locations_preserve_encoded_segment_identity() {
    crate::common::cases::run_cases(
        "route location encoding",
        &[
            (
                "lowercase escapes and separators",
                lowercase_escapes_preserve_segment_boundaries,
            ),
            ("decode percent once", percent_is_decoded_once),
            ("literal plus", plus_is_literal_path_data),
            ("encoded delimiters", reserved_delimiters_are_segment_data),
            ("UTF-8 bytes", unicode_is_encoded_as_utf8_bytes),
            (
                "controls and backslash",
                controls_and_backslashes_are_encoded,
            ),
            (
                "readable punctuation",
                readable_path_punctuation_is_preserved,
            ),
            (
                "literal dot segments",
                dot_segments_are_literal_route_values,
            ),
            ("missing digits", missing_escape_digits_are_rejected),
            ("short escape", short_escape_is_rejected),
            ("non-hex escape", non_hex_escape_is_rejected),
            ("query plus is a space", query_plus_is_a_space),
            ("query encoded plus", query_encoded_plus_is_a_plus),
            ("query order and repeats", query_keeps_order_and_repeats),
            ("query empty value", query_empty_value_prints_the_bare_key),
            ("query empty pairs", query_empty_pairs_are_dropped),
            ("query delimiters", query_delimiters_are_value_data),
            ("query bad escape", query_bad_escape_is_rejected),
            (
                "query on the last prefix",
                query_is_kept_by_the_last_prefix_only,
            ),
            ("query fields", query_fields_parse_and_default),
            ("raw fragment", raw_fragment_is_rejected),
            ("invalid UTF-8 byte", invalid_utf8_byte_is_rejected),
            ("overlong UTF-8", overlong_utf8_is_rejected),
            ("UTF-8 surrogate", utf8_surrogate_is_rejected),
            ("truncated UTF-8", truncated_utf8_is_rejected),
            ("out-of-range Unicode", out_of_range_unicode_is_rejected),
        ],
    );
}

// `#[nest]` (ADR-0443 §1): a child route type composed below a prefix.

#[derive(Routable, Debug, Clone, PartialEq)]
enum AppRoute {
    #[route("/")]
    Home,
    #[route("/login")]
    Login {
        #[query]
        next: Option<String>,
    },
    #[nest("/settings")]
    Settings(Nested<SettingsRoute>),
    #[nest("/org/:org")]
    Org { org: u32, route: Nested<OrgRoute> },
    // A named nest variant with no prefix parameter.
    #[nest("/account")]
    Account { route: Nested<TeamRoute> },
    // A non-ASCII prefix over a child whose `/` reads a query.
    #[nest("/réglages")]
    Preferences(Nested<PreferencesRoute>),
    // The root as a prefix, tried after every other.
    #[nest("/")]
    Pages(Nested<PageRoute>),
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum PreferencesRoute {
    #[route("/")]
    Index {
        #[query]
        tab: Option<String>,
    },
    #[route("/confidentialité/:level")]
    Privacy { level: u8 },
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum PageRoute {
    #[route("/about")]
    About {
        #[query]
        lang: Option<String>,
    },
    #[route("/help/:topic")]
    Help { topic: String },
    /// Printed at `/login`, which `AppRoute::Login` matches first, so a
    /// parse never reaches it and the round-trip generator leaves it out.
    #[route("/login")]
    Shadowed,
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum SettingsRoute {
    #[route("/")]
    Index,
    #[route("/privacy")]
    Privacy,
    #[route("/colour/:name")]
    Colour { name: String },
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum OrgRoute {
    #[route("/")]
    Overview,
    #[route("/members")]
    Members {
        #[query]
        page: u32,
    },
    #[nest("/team/:team")]
    Team {
        team: String,
        route: Nested<TeamRoute>,
    },
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum TeamRoute {
    #[route("/")]
    Index,
    #[route("/doc/:id")]
    Doc {
        id: u64,
        #[query(rename = "q")]
        search: Option<String>,
        #[query(rename = "tag")]
        tags: Vec<String>,
    },
}

fn settings_route() -> impl Strategy<Value = SettingsRoute> {
    prop_oneof![
        Just(SettingsRoute::Index),
        Just(SettingsRoute::Privacy),
        non_empty().prop_map(|name| SettingsRoute::Colour { name }),
    ]
}

fn team_route() -> impl Strategy<Value = TeamRoute> {
    prop_oneof![
        Just(TeamRoute::Index),
        (
            any::<u64>(),
            proptest::option::of(any::<String>()),
            proptest::collection::vec(any::<String>(), 0..3),
        )
            .prop_map(|(id, search, tags)| TeamRoute::Doc { id, search, tags }),
    ]
}

fn org_route() -> impl Strategy<Value = OrgRoute> {
    prop_oneof![
        Just(OrgRoute::Overview),
        any::<u32>().prop_map(|page| OrgRoute::Members { page }),
        (non_empty(), team_route()).prop_map(|(team, route)| OrgRoute::Team {
            team,
            route: Nested::new(route),
        }),
    ]
}

fn preferences_route() -> impl Strategy<Value = PreferencesRoute> {
    prop_oneof![
        proptest::option::of(any::<String>()).prop_map(|tab| PreferencesRoute::Index { tab }),
        any::<u8>().prop_map(|level| PreferencesRoute::Privacy { level }),
    ]
}

fn page_route() -> impl Strategy<Value = PageRoute> {
    prop_oneof![
        proptest::option::of(any::<String>()).prop_map(|lang| PageRoute::About { lang }),
        non_empty().prop_map(|topic| PageRoute::Help { topic }),
    ]
}

fn app_route() -> impl Strategy<Value = AppRoute> {
    prop_oneof![
        Just(AppRoute::Home),
        proptest::option::of(any::<String>()).prop_map(|next| AppRoute::Login { next }),
        settings_route().prop_map(AppRoute::from),
        (any::<u32>(), org_route()).prop_map(|(org, route)| AppRoute::Org {
            org,
            route: Nested::new(route),
        }),
        team_route().prop_map(AppRoute::from),
        preferences_route().prop_map(AppRoute::from),
        page_route().prop_map(AppRoute::from),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(10_000))]

    #[test]
    fn nested_routable_round_trips(route in app_route()) {
        let path = route.to_path();
        prop_assert_eq!(AppRoute::from_path(&path), Ok(route.clone()));
        prop_assert_eq!(AppRoute::parse(path.as_str()), Ok(route));
    }
}

fn location(text: &str) -> RoutePath {
    RoutePath::parse(text).expect("a valid location")
}

/// The child of `route` through the `Nest` impl of its one `#[nest]`
/// variant, whose marker the call infers.
fn nest_child<R: Nest<M>, M>(route: &R) -> Option<&R::Child> {
    route.child()
}

fn nest_with_child<R: Nest<M>, M>(route: &R, child: R::Child) -> Option<R> {
    route.with_child(child)
}

fn nest_same_prefix<R: Nest<M>, M>(route: &R, other: &R) -> bool {
    route.same_prefix(other)
}

#[test]
fn a_nested_location_parses_through_each_level() {
    let doc = AppRoute::Org {
        org: 7,
        route: Nested::new(OrgRoute::Team {
            team: "core".to_owned(),
            route: Nested::new(TeamRoute::Doc {
                id: 3,
                search: Some("a b".to_owned()),
                tags: vec!["x".to_owned()],
            }),
        }),
    };
    let printed = location("/org/7/team/core/doc/3?q=a%20b&tag=x");
    assert_eq!(doc.to_path(), printed);
    assert_eq!(AppRoute::from_path(&printed), Ok(doc));

    // A child at `/` prints the prefix alone, and the prefix alone parses as it.
    let overview = AppRoute::Org {
        org: 7,
        route: Nested::new(OrgRoute::Overview),
    };
    assert_eq!(overview.to_path().as_str(), "/org/7");
    assert_eq!(AppRoute::parse("/org/7"), Ok(overview));
    let privacy = AppRoute::from(SettingsRoute::Privacy);
    assert_eq!(
        privacy,
        AppRoute::Settings(Nested::new(SettingsRoute::Privacy))
    );
    assert_eq!(
        AppRoute::back_stack(&location("/settings/privacy")),
        Ok(vec![
            AppRoute::Home,
            AppRoute::from(SettingsRoute::Index),
            privacy,
        ])
    );

    // A segment that does not parse as its field, at any level, names the
    // whole location.
    for (text, field, segment) in [
        ("/org/x/team/core", "org", "x"),
        ("/org/7/team/core/doc/three", "id", "three"),
        ("/org/7/members?page=two", "page", "two"),
    ] {
        assert_eq!(
            AppRoute::parse(text),
            Err(RouteParseError::Param {
                path: location(text),
                field,
                segment: segment.to_owned(),
            }),
            "{text}"
        );
    }
    assert_eq!(
        AppRoute::parse("/org/7/team"),
        Err(RouteParseError::NoMatch {
            path: location("/org/7/team")
        })
    );

    // The generated `Nest` impl and nest site of a variant with a prefix
    // parameter: the child, a replacement under the same prefix, the prefixes compared.
    let team = OrgRoute::Team {
        team: "core".to_owned(),
        route: Nested::new(TeamRoute::Index),
    };
    assert_eq!(nest_child(&team), Some(&TeamRoute::Index));
    assert_eq!(nest_child(&OrgRoute::Overview), None);
    let other = TeamRoute::Doc {
        id: 1,
        search: None,
        tags: Vec::new(),
    };
    assert_eq!(
        nest_with_child(&team, other.clone()),
        Some(OrgRoute::Team {
            team: "core".to_owned(),
            route: Nested::new(other.clone()),
        })
    );
    assert_eq!(nest_with_child(&OrgRoute::Overview, other), None);
    let renamed = OrgRoute::Team {
        team: "tools".to_owned(),
        route: Nested::new(TeamRoute::Index),
    };
    let moved = nest_with_child(&team, TeamRoute::Index).expect("`Team` is a `#[nest]` variant");
    assert!(nest_same_prefix(&team, &moved), "the child is not compared");
    assert!(!nest_same_prefix(&team, &renamed));
    assert!(!nest_same_prefix(&team, &OrgRoute::Overview));
    assert!(!nest_same_prefix(&OrgRoute::Overview, &team));
    let site = team.__nest_site().expect("`Team` is a `#[nest]` variant");
    assert_eq!(site.variant(), std::mem::discriminant(&team));
    assert_eq!(site.variant_name(), "Team");
    assert_eq!(site.child_type(), TypeId::of::<TeamRoute>());
    assert_eq!(site.child_type_name(), std::any::type_name::<TeamRoute>());
    let printed = format!("{site:?}");
    assert!(
        printed.starts_with("NestSite {")
            && printed.contains("variant: \"Team\"")
            && printed.contains(&format!("child: {:?}", std::any::type_name::<TeamRoute>())),
        "a site prints its variant and child type: {printed}"
    );
    assert!(site.same_prefix(&team, &moved) && !site.same_prefix(&team, &renamed));
    assert!(OrgRoute::Overview.__nest_site().is_none());
    assert!(AppRoute::Home.__nest_site().is_none());
}

#[test]
fn nest_variants_of_every_shape_print_and_parse() {
    // A named variant with no prefix parameter, built through `From`.
    let account = AppRoute::from(TeamRoute::Index);
    assert_eq!(
        account,
        AppRoute::Account {
            route: Nested::new(TeamRoute::Index)
        }
    );
    assert_eq!(account.to_path().as_str(), "/account");
    assert_eq!(AppRoute::parse("/account"), Ok(account));

    // A child at `/` with a query, below a non-ASCII prefix: the prefix
    // alone, then the child's query.
    let tab = AppRoute::from(PreferencesRoute::Index {
        tab: Some("a b".to_owned()),
    });
    assert_eq!(tab.to_path().as_str(), "/r%C3%A9glages?tab=a%20b");
    assert_eq!(AppRoute::parse("/réglages?tab=a+b"), Ok(tab.clone()));
    assert_eq!(AppRoute::from_path(&tab.to_path()), Ok(tab));
    let privacy = AppRoute::from(PreferencesRoute::Privacy { level: 2 });
    assert_eq!(
        privacy.to_path().as_str(),
        "/r%C3%A9glages/confidentialit%C3%A9/2"
    );
    assert_eq!(AppRoute::parse("/réglages/confidentialité/2"), Ok(privacy));

    // The root as a prefix, tried after every own route and longer prefix:
    // `PageRoute` has a `/login` page, which `Login` shadows.
    let about = AppRoute::from(PageRoute::About {
        lang: Some("fr".to_owned()),
    });
    assert_eq!(about.to_path().as_str(), "/about?lang=fr");
    assert_eq!(AppRoute::parse("/about?lang=fr"), Ok(about));
    assert_eq!(AppRoute::parse("/"), Ok(AppRoute::Home));
    assert_eq!(
        AppRoute::from(PageRoute::Shadowed).to_path().as_str(),
        "/login"
    );
    assert_eq!(
        AppRoute::parse("/login"),
        Ok(AppRoute::Login { next: None })
    );
    assert_eq!(
        AppRoute::parse("/help/%C3%A9t%C3%A9"),
        Ok(AppRoute::from(PageRoute::Help {
            topic: "été".to_owned()
        }))
    );
}

/// A hand-written route type whose errors are of every kind: a parent hands
/// it the suffix through `Routable::__from_ref`'s default, which keeps a
/// `Param` failure for the parent to name the whole location with, and any
/// other error as the child reported it.
#[derive(Debug, Clone, PartialEq)]
struct Picky;

impl Routable for Picky {
    fn to_path(&self) -> RoutePath {
        RoutePath::root().join("ok")
    }

    fn from_path(path: &RoutePath) -> Result<Self, RouteParseError> {
        let segments: Vec<String> = path.segments().map(String::from).collect();
        match segments.as_slice() {
            [ok] if ok == "ok" => Ok(Self),
            [n, segment] if n == "n" => Err(RouteParseError::Param {
                path: path.clone(),
                field: "n",
                segment: segment.clone(),
            }),
            [bad] if bad == "bad" => Err(RouteParseError::Malformed {
                location: path.to_string(),
                reason: "a hand-written refusal",
            }),
            _ => Err(RouteParseError::NoMatch { path: path.clone() }),
        }
    }
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum PickyParent {
    #[route("/")]
    Home,
    #[nest("/picky")]
    Picky(Nested<Picky>),
}

#[test]
fn a_hand_written_child_failures_reach_the_parent_by_kind() {
    assert_eq!(
        PickyParent::parse("/picky/ok"),
        Ok(PickyParent::from(Picky))
    );
    assert_eq!(
        PickyParent::parse("/picky/n/q"),
        Err(RouteParseError::Param {
            path: location("/picky/n/q"),
            field: "n",
            segment: "q".to_owned(),
        }),
        "a child's `Param` names the parent's whole location"
    );
    assert_eq!(
        PickyParent::parse("/picky/bad"),
        Err(RouteParseError::Malformed {
            location: "/bad".to_owned(),
            reason: "a hand-written refusal",
        }),
        "any other error is kept as the child reported it"
    );
    assert_eq!(
        PickyParent::parse("/picky/other"),
        Err(RouteParseError::NoMatch {
            path: location("/picky/other")
        })
    );
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum RankedRoute {
    // Declared before the own route it must lose to.
    #[nest("/settings")]
    Settings(Nested<AboutRoute>),
    #[route("/settings/about")]
    About,
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum AboutRoute {
    #[route("/")]
    Index,
    #[route("/about")]
    About,
    #[route("/licences")]
    Licences,
}

#[test]
fn own_routes_rank_above_a_nest_prefix() {
    assert_eq!(
        RankedRoute::parse("/settings/about"),
        Ok(RankedRoute::About)
    );
    assert_eq!(
        RankedRoute::parse("/settings/licences"),
        Ok(RankedRoute::from(AboutRoute::Licences))
    );
    assert_eq!(
        RankedRoute::parse("/settings"),
        Ok(RankedRoute::from(AboutRoute::Index))
    );
    // The printed path of the nested `About` is the own route's, which is
    // tried first: the round trip's qualification of ADR-0330 §1.
    assert_eq!(
        RankedRoute::from(AboutRoute::About).to_path(),
        RankedRoute::About.to_path()
    );
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum FallthroughRoute {
    #[nest("/a")]
    Short(Nested<DeepRoute>),
    #[nest("/a/:x")]
    Long { x: String, route: Nested<TopRoute> },
    #[nest("/a/new")]
    New(Nested<TopRoute>),
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum DeepRoute {
    #[route("/b/c")]
    BC,
    #[route("/n/:k")]
    N { k: u8 },
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum TopRoute {
    #[route("/")]
    Index,
}

#[test]
fn a_child_no_match_lets_the_next_prefix_try() {
    // A literal prefix above a parameter of the same length.
    assert_eq!(
        FallthroughRoute::parse("/a/new"),
        Ok(FallthroughRoute::New(Nested::new(TopRoute::Index)))
    );
    // More segments first.
    assert_eq!(
        FallthroughRoute::parse("/a/zz"),
        Ok(FallthroughRoute::Long {
            x: "zz".to_owned(),
            route: Nested::new(TopRoute::Index),
        })
    );
    // `/a/:x` matches with `x = "b"`, its child matches nothing at `/c`, and
    // `/a` hands `/b/c` to its own child.
    assert_eq!(
        FallthroughRoute::parse("/a/b/c"),
        Ok(FallthroughRoute::from(DeepRoute::BC))
    );
    // A child's field that does not parse is the error when nothing else
    // matches, and it names the whole location.
    assert_eq!(
        FallthroughRoute::parse("/a/n/300"),
        Err(RouteParseError::Param {
            path: location("/a/n/300"),
            field: "k",
            segment: "300".to_owned(),
        })
    );
    assert_eq!(
        FallthroughRoute::parse("/a/q/r/s"),
        Err(RouteParseError::NoMatch {
            path: location("/a/q/r/s")
        })
    );
    assert_eq!(
        FallthroughRoute::parse("/b"),
        Err(RouteParseError::NoMatch {
            path: location("/b")
        })
    );
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum LevelZero {
    #[route("/")]
    Home,
    #[nest("/one")]
    One(Nested<LevelOne>),
    #[nest("/hand")]
    Hand(Nested<HandWritten>),
    #[nest("/réglages")]
    Escaped(Nested<EscapedRoute>),
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum EscapedRoute {
    #[route("/confidentialité")]
    Privacy,
    #[route("/a b/<c>")]
    Spaced,
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum LevelOne {
    #[route("/")]
    Index,
    #[nest("/two")]
    Two(Nested<LevelTwo>),
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum LevelTwo {
    #[route("/")]
    Index,
    #[nest("/three")]
    Three(Nested<LevelThree>),
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum LevelThree {
    #[route("/")]
    Index,
    #[route("/leaf")]
    Leaf,
    #[route("/named/:name")]
    Named { name: String },
}

/// A hand-written route type: its parse allocates nothing, so a parent's
/// parse of it allocates only the copy the trait's default makes.
#[derive(Debug, Clone, PartialEq)]
struct HandWritten;

impl Routable for HandWritten {
    fn to_path(&self) -> RoutePath {
        RoutePath::root().join("x")
    }

    fn from_path(path: &RoutePath) -> Result<Self, RouteParseError> {
        if path.as_str() == "/x" {
            Ok(Self)
        } else {
            Err(RouteParseError::NoMatch { path: path.clone() })
        }
    }
}

#[test]
fn a_nested_location_allocates_only_its_values() {
    assert!(CountingAllocator::is_installed());
    let parse = |text: &str| {
        let path = location(text);
        let (counts, parsed) = HeapCounts::during(|| LevelZero::from_path(&path));
        (counts.allocations, parsed)
    };
    let deep = |three: LevelThree| LevelZero::from(LevelOne::from(LevelTwo::from(three)));

    assert_eq!(
        parse("/one/two/three/leaf"),
        (0, Ok(deep(LevelThree::Leaf))),
        "unit variants three levels deep"
    );
    assert_eq!(parse("/one/two/three"), (0, Ok(deep(LevelThree::Index))));
    assert_eq!(
        parse("/one/two/three/named/x"),
        (
            1,
            Ok(deep(LevelThree::Named {
                name: "x".to_owned()
            }))
        ),
        "only the `String` the value holds"
    );
    assert_eq!(
        parse("/hand/x"),
        (1, Ok(LevelZero::from(HandWritten))),
        "a hand-written child parses from one copied suffix"
    );

    // Escaped and non-ASCII literals at two levels are compared as the
    // location spells them: no decoded copy of a segment.
    assert_eq!(
        parse("/r%C3%A9glages/confidentialit%C3%A9"),
        (0, Ok(LevelZero::from(EscapedRoute::Privacy))),
        "a non-ASCII prefix over a non-ASCII literal"
    );
    assert_eq!(
        parse("/r%C3%A9glages/a%20b/%3Cc%3E"),
        (0, Ok(LevelZero::from(EscapedRoute::Spaced))),
        "escaped ASCII literals"
    );
    // A segment that fills a field is decoded once, beside the `String` the
    // value holds.
    assert_eq!(
        parse("/one/two/three/named/%C3%A9t%C3%A9"),
        (
            2,
            Ok(deep(LevelThree::Named {
                name: "été".to_owned()
            }))
        ),
        "an escaped segment's decoded copy and the value's `String`"
    );
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum AccountRoute {
    #[route("/")]
    Home,
    #[nest("/me")]
    Me(Nested<SettingsRoute>),
    #[nest("/admin")]
    Admin(Nested<SettingsRoute>),
}

#[test]
fn two_nests_of_one_child_type_round_trip() {
    let colour = || SettingsRoute::Colour {
        name: "teal".to_owned(),
    };
    let me = AccountRoute::Me(Nested::new(colour()));
    let admin = AccountRoute::Admin(Nested::new(colour()));
    assert_eq!(me.to_path().as_str(), "/me/colour/teal");
    assert_eq!(admin.to_path().as_str(), "/admin/colour/teal");
    assert_eq!(AccountRoute::from_path(&me.to_path()), Ok(me.clone()));
    assert_eq!(AccountRoute::from_path(&admin.to_path()), Ok(admin.clone()));
    assert_eq!(
        AccountRoute::parse("/admin"),
        Ok(AccountRoute::Admin(Nested::new(SettingsRoute::Index)))
    );

    // Two sites with one child type, told apart by their variant and prefix.
    let me_site = me.__nest_site().expect("`Me` is a `#[nest]` variant");
    let admin_site = admin.__nest_site().expect("`Admin` is a `#[nest]` variant");
    assert_eq!(me_site.child_type(), TypeId::of::<SettingsRoute>());
    assert_eq!(admin_site.child_type(), TypeId::of::<SettingsRoute>());
    assert_ne!(me_site.variant(), admin_site.variant());
    assert_eq!(
        (me_site.variant_name(), admin_site.variant_name()),
        ("Me", "Admin")
    );
    let me_index = AccountRoute::Me(Nested::new(SettingsRoute::Index));
    assert!(me_site.same_prefix(&me, &me_index));
    assert!(!me_site.same_prefix(&me, &admin));
    assert!(
        !me_site.same_prefix(&admin, &admin),
        "another site's variant"
    );
    assert!(AccountRoute::Home.__nest_site().is_none());
}

#[test]
fn a_variant_returns_what_it_declares_and_a_nest_what_its_child_does() {
    #[derive(Routable, Debug, Clone, PartialEq)]
    enum Outer {
        #[route("/")]
        Home,
        #[route("/pick/:id", returns = Vec<String>)]
        Pick { id: u32 },
        #[nest("/pane")]
        Pane(Nested<Pane>),
        #[nest("/org/:org")]
        Org { org: u32, pane: Nested<Pane> },
    }
    #[derive(Routable, Debug, Clone, PartialEq)]
    enum Pane {
        #[route("/", returns = u8,)]
        Index,
        #[route("/plain")]
        Plain,
    }
    let unit = ResultType::of::<()>();
    for (route, returns) in [
        (Outer::Home, unit),
        (Outer::Pick { id: 1 }, ResultType::of::<Vec<String>>()),
        (
            Outer::Pane(Nested::new(Pane::Index)),
            ResultType::of::<u8>(),
        ),
        (Outer::Pane(Nested::new(Pane::Plain)), unit),
        (
            Outer::Org {
                org: 1,
                pane: Nested::new(Pane::Index),
            },
            ResultType::of::<u8>(),
        ),
    ] {
        assert_eq!(route.result_type(), returns, "{route:?}");
        assert_eq!(Outer::from_path(&route.to_path()), Ok(route));
    }
    assert_eq!(TestRoute::Home.result_type(), unit, "none declared");
    assert_ne!(ResultType::of::<u8>(), unit);
}

#[test]
fn nest_prefix_respects_segment_boundaries() {
    // A `#[nest("/me")]` prefix must match `/me` and `/me/...`, never a
    // sibling segment sharing the same string prefix (remix-run/react-router#7529).
    for non_matching in ["/me-extra", "/me2", "/admin2", "/admin-panel/colour/red"] {
        assert_eq!(
            AccountRoute::parse(non_matching),
            Err(RouteParseError::NoMatch {
                path: location(non_matching),
            }),
            "{non_matching} must not match a #[nest] prefix without a segment boundary"
        );
    }
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum AuthFlowRoute {
    #[route("/")]
    Home,
    #[route("/note/:id")]
    Note { id: u32 },
    #[route("/login", root)]
    Login,
    #[route("/login/reset")]
    LoginReset,
}

#[test]
fn root_route_opens_without_home_in_its_back_stack() {
    assert_eq!(
        AuthFlowRoute::back_stack(&location("/login")),
        Ok(vec![AuthFlowRoute::Login]),
        "a `root` route must not synthesize `/` beneath it"
    );
    assert_eq!(
        AuthFlowRoute::back_stack(&location("/login/reset")),
        Ok(vec![AuthFlowRoute::Login, AuthFlowRoute::LoginReset]),
        "a descendant of a `root` route truncates ancestors below the root"
    );
    assert_eq!(
        AuthFlowRoute::back_stack(&location("/note/5")),
        Ok(vec![AuthFlowRoute::Home, AuthFlowRoute::Note { id: 5 }]),
        "non-root routes still synthesize their prefix back-stack"
    );
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum RedirectBackStackRoute {
    #[route("/")]
    Home,
    #[route("/settings")]
    Settings,
    #[route("/settings/profile")]
    #[redirect("/profile")]
    Profile,
    #[route("/a/b")]
    #[redirect("/a")]
    Ab,
    #[route("/a/b/c")]
    Abc,
}

#[test]
fn redirect_back_stack_uses_canonical_ancestors_and_avoids_duplicates() {
    assert_eq!(
        RedirectBackStackRoute::back_stack(&location("/profile")),
        Ok(vec![
            RedirectBackStackRoute::Home,
            RedirectBackStackRoute::Settings,
            RedirectBackStackRoute::Profile,
        ]),
        "redirected path synthesizes ancestors from its canonical route"
    );
    assert_eq!(
        RedirectBackStackRoute::back_stack(&location("/a/b")),
        Ok(vec![
            RedirectBackStackRoute::Home,
            RedirectBackStackRoute::Ab,
        ]),
        "redirect prefix resolving to the target route must not duplicate it"
    );
    assert_eq!(
        RedirectBackStackRoute::back_stack(&location("/a/b/c")),
        Ok(vec![
            RedirectBackStackRoute::Home,
            RedirectBackStackRoute::Ab,
            RedirectBackStackRoute::Abc,
        ]),
        "consecutive prefixes resolving to one route via redirect must not duplicate it"
    );
}

macro_rules! define_macro_routes {
    ($opt_ty:ty, $vec_ty:ty, $nest_ty:ty) => {
        #[derive(Routable, Debug, Clone, PartialEq)]
        enum MacroExpandedRoute {
            #[route("/", r#root)]
            Home,
            #[route("/search")]
            Search {
                #[query]
                q: $opt_ty,
            },
            #[route("/files/:..rest")]
            Files { rest: $vec_ty },
            #[nest("/sub")]
            Sub($nest_ty),
        }
    };
}

define_macro_routes!(Option<String>, Vec<String>, Nested<SettingsRoute>);

#[test]
fn macro_rules_type_groups_and_raw_options_derive_cleanly() {
    assert_eq!(
        MacroExpandedRoute::parse("/search?q=rust"),
        Ok(MacroExpandedRoute::Search {
            q: Some("rust".to_owned()),
        })
    );
    assert_eq!(
        MacroExpandedRoute::parse("/files/a/b"),
        Ok(MacroExpandedRoute::Files {
            rest: vec!["a".to_owned(), "b".to_owned()],
        })
    );
    assert_eq!(
        MacroExpandedRoute::parse("/sub/privacy"),
        Ok(MacroExpandedRoute::Sub(Nested::new(SettingsRoute::Privacy)))
    );
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum NestedChildFeatures {
    #[route("/")]
    Index,
    #[route("/login", root)]
    Login,
    #[route("/login/reset")]
    LoginReset,
    #[route("/items")]
    Items,
    #[route("/items/:id")]
    #[redirect("/old/:id")]
    Item { id: u32 },
    #[route("/deep/leaf")]
    DeepLeaf,
    #[route("/search/:bucket")]
    Search {
        bucket: u32,
        #[query]
        q: Option<String>,
    },
    #[route("/:..segments", root)]
    NotFound { segments: Vec<String> },
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum NestedParentFeatures {
    #[route("/")]
    Home,
    #[nest("/app")]
    App(Nested<NestedChildFeatures>),
    #[nest("/org/:org")]
    Org {
        org: u32,
        route: Nested<NestedChildFeatures>,
    },
}

#[test]
fn nested_routes_forward_root_redirect_catch_all_and_same_page_query() {
    // 1. Nested `root` variant truncates outer and inner prefix ancestors (`child_is_root`).
    assert_eq!(
        NestedParentFeatures::back_stack(&location("/app/login")),
        Ok(vec![NestedParentFeatures::App(Nested::new(
            NestedChildFeatures::Login,
        ))]),
        "a nested `root` route must truncate parent Home and child Index"
    );
    assert_eq!(
        NestedParentFeatures::back_stack(&location("/app/login/reset")),
        Ok(vec![
            NestedParentFeatures::App(Nested::new(NestedChildFeatures::Login)),
            NestedParentFeatures::App(Nested::new(NestedChildFeatures::LoginReset)),
        ]),
        "a descendant of a nested `root` route truncates below the nested root"
    );

    // 2. Nested `#[redirect]` synthesizes canonical ancestors (`child_back_stack_canonical`).
    assert_eq!(
        NestedParentFeatures::back_stack(&location("/app/old/7")),
        Ok(vec![
            NestedParentFeatures::Home,
            NestedParentFeatures::App(Nested::new(NestedChildFeatures::Index)),
            NestedParentFeatures::App(Nested::new(NestedChildFeatures::Items)),
            NestedParentFeatures::App(Nested::new(NestedChildFeatures::Item { id: 7 })),
        ]),
        "nested redirected path must walk canonical child ancestors"
    );

    // 3. Nested `:..segments` catch-all (even marked `root`) is skipped at intermediate
    //    prefixes (`child_is_catch_all`), while truncating ancestors when it is the final
    //    target itself (`child_is_root`).
    assert_eq!(
        NestedParentFeatures::back_stack(&location("/app/deep/leaf")),
        Ok(vec![
            NestedParentFeatures::Home,
            NestedParentFeatures::App(Nested::new(NestedChildFeatures::Index)),
            NestedParentFeatures::App(Nested::new(NestedChildFeatures::DeepLeaf)),
        ]),
        "intermediate `/app/deep` matching only nested root catch-all must be skipped without clearing ancestors"
    );
    assert_eq!(
        NestedParentFeatures::back_stack(&location("/app/unmatched/a/b")),
        Ok(vec![NestedParentFeatures::App(Nested::new(
            NestedChildFeatures::NotFound {
                segments: vec!["unmatched".into(), "a".into(), "b".into()],
            },
        ))]),
        "nested root catch-all as the final destination truncates ancestors"
    );

    // 4. Nested `__same_page` compares parent prefix params + child non-query fields (`child_same_page`).
    let org1_a = NestedParentFeatures::Org {
        org: 1,
        route: Nested::new(NestedChildFeatures::Search {
            bucket: 4,
            q: Some("alpha".into()),
        }),
    };
    let org1_b = NestedParentFeatures::Org {
        org: 1,
        route: Nested::new(NestedChildFeatures::Search {
            bucket: 4,
            q: Some("beta".into()),
        }),
    };
    let org1_other_bucket = NestedParentFeatures::Org {
        org: 1,
        route: Nested::new(NestedChildFeatures::Search {
            bucket: 5,
            q: Some("beta".into()),
        }),
    };
    let org2_b = NestedParentFeatures::Org {
        org: 2,
        route: Nested::new(NestedChildFeatures::Search {
            bucket: 4,
            q: Some("beta".into()),
        }),
    };
    assert!(
        org1_a.__same_page(&org1_b),
        "nested query-only change on equal prefix and path params is the same page"
    );
    assert!(
        !org1_a.__same_page(&org1_other_bucket),
        "differing child path param is not the same page"
    );
    assert!(
        !org1_a.__same_page(&org2_b),
        "differing parent prefix param is not the same page"
    );
}

#[test]
fn a_prefix_of_two_parameters_compares_both() {
    #[derive(Routable, Debug, Clone, PartialEq)]
    enum Outer {
        #[nest("/org/:org/team/:team")]
        Team {
            team: u32,
            org: u32,
            route: Nested<SettingsRoute>,
        },
    }
    let of = |location: &str| Outer::parse(location).expect("a location of the type");
    let own = of("/org/1/team/2");
    for (other, same) in [
        ("/org/1/team/2/privacy", true),
        ("/org/1/team/3", false),
        ("/org/3/team/2", false),
        ("/org/2/team/1", false),
    ] {
        assert_eq!(nest_same_prefix(&own, &of(other)), same, "{other}");
    }
}
