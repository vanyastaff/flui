//! Route patterns (`#[route("/note/:id")]`): parsing, shape and specificity.
//!
//! Plain functions over strings, so the rules are unit-tested without a rustc
//! run per case.

use std::cmp::Ordering;

use syn::ext::IdentExt;
use syn::parse::Parser;

/// One segment of a route pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Segment {
    /// Text the location's segment must equal, decoded.
    Literal(String),
    /// `:name`: a segment that fills the field `name`.
    Param(String),
    /// `:..name`: trailing catch-all filling a `Vec<T>` field `name` with 0 or
    /// more remaining segments. Only valid as the final segment of a `#[route]`.
    CatchAll(String),
}

/// Parse a route pattern: `/` alone is the root; otherwise `/`-separated
/// segments, each a literal or a `:name` parameter.
///
/// # Errors
///
/// Why the pattern is not one, phrased for a compile error.
pub(crate) fn parse(pattern: &str) -> Result<Vec<Segment>, String> {
    let Some(rest) = pattern.strip_prefix('/') else {
        return Err("a route pattern starts with `/`".to_owned());
    };
    if pattern.contains(['?', '#', '%']) {
        return Err(
            "a route pattern has no `?` query, `#` fragment or `%` escape: a `#[query]` field \
             reads the query, and literal text is written as is, since `RoutePath` encodes it"
                .to_owned(),
        );
    }
    if rest.is_empty() {
        return Ok(Vec::new());
    }
    if rest.ends_with('/') {
        return Err("a route pattern has no trailing `/`".to_owned());
    }
    let segments: Vec<Segment> = rest.split('/').map(segment).collect::<Result<_, _>>()?;
    if let Some(pos) = segments
        .iter()
        .position(|seg| matches!(seg, Segment::CatchAll(_)))
        && pos + 1 < segments.len()
    {
        return Err("a `:..name` catch-all must be the final segment of the pattern".to_owned());
    }
    Ok(segments)
}

/// Parse a `#[nest]` prefix: a route pattern whose last segment is not
/// followed by `/` unless it is `/` alone, since the child's paths start
/// with their own `/`.
///
/// # Errors
///
/// Why the prefix is not one, phrased for a compile error.
pub(crate) fn parse_prefix(prefix: &str) -> Result<Vec<Segment>, String> {
    if prefix.len() > 1 && prefix.ends_with('/') {
        return Err(format!(
            "a nest prefix has no trailing `/`: write `{}`, and the child's paths start with \
             their own `/`",
            prefix.trim_end_matches('/')
        ));
    }
    let segments = parse(prefix)?;
    if segments
        .iter()
        .any(|seg| matches!(seg, Segment::CatchAll(_)))
    {
        return Err("a `#[nest]` prefix cannot contain a `:..name` catch-all".to_owned());
    }
    Ok(segments)
}

fn segment(text: &str) -> Result<Segment, String> {
    if text.is_empty() {
        return Err("a route pattern has no empty segment".to_owned());
    }
    if let Some(name) = text.strip_prefix(":..") {
        return match syn::Ident::parse_any.parse_str(name) {
            Ok(ident) if ident == name => Ok(Segment::CatchAll(name.to_owned())),
            _ => Err(format!(
                "`:..{name}` is not a catch-all parameter: write `:..` and the name of a `Vec<_>` field"
            )),
        };
    }
    let Some(name) = text.strip_prefix(':') else {
        return Ok(Segment::Literal(text.to_owned()));
    };
    // `parse_any` admits keywords, so `:type` can fill a field `r#type`.
    match syn::Ident::parse_any.parse_str(name) {
        Ok(ident) if ident == name => Ok(Segment::Param(name.to_owned())),
        _ => Err(format!(
            "`:{name}` is not a parameter: write `:` and the name of a field"
        )),
    }
}

/// Whether `segments` ends with a `:..name` catch-all segment.
pub(crate) fn is_catch_all(segments: &[Segment]) -> bool {
    matches!(segments.last(), Some(Segment::CatchAll(_)))
}

/// The fixed leading segments before any trailing `:..name` catch-all.
pub(crate) fn fixed_prefix(segments: &[Segment]) -> &[Segment] {
    if is_catch_all(segments) {
        &segments[..segments.len() - 1]
    } else {
        segments
    }
}

/// Whether two patterns match exactly the same locations: the same length,
/// the same literals in the same places, and parameters in the same places.
pub(crate) fn same_shape(a: &[Segment], b: &[Segment]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|pair| match pair {
            (Segment::Literal(x), Segment::Literal(y)) => x == y,
            (Segment::Param(_), Segment::Param(_))
            | (Segment::CatchAll(_), Segment::CatchAll(_)) => true,
            _ => false,
        })
}

/// The order patterns are tried in: shorter first, then segment by segment,
/// a literal before a parameter. Catch-all patterns are ordered after exact
/// patterns with longer fixed prefixes first.
pub(crate) fn specificity(a: &[Segment], b: &[Segment]) -> Ordering {
    match (is_catch_all(a), is_catch_all(b)) {
        (false, true) => return Ordering::Less,
        (true, false) => return Ordering::Greater,
        (true, true) => {
            let (pa, pb) = (fixed_prefix(a), fixed_prefix(b));
            return pb.len().cmp(&pa.len()).then_with(|| specificity(pa, pb));
        }
        (false, false) => {}
    }
    a.len().cmp(&b.len()).then_with(|| {
        a.iter()
            .zip(b)
            .map(|pair| match pair {
                (Segment::Literal(x), Segment::Literal(y)) => x.cmp(y),
                (Segment::Literal(_), Segment::Param(_) | Segment::CatchAll(_)) => Ordering::Less,
                (Segment::Param(_) | Segment::CatchAll(_), Segment::Literal(_)) => {
                    Ordering::Greater
                }
                (
                    Segment::Param(_) | Segment::CatchAll(_),
                    Segment::Param(_) | Segment::CatchAll(_),
                ) => Ordering::Equal,
            })
            .find(|ordering| ordering.is_ne())
            .unwrap_or(Ordering::Equal)
    })
}

/// Indices of `patterns` in the order they are tried.
pub(crate) fn match_order(patterns: &[&[Segment]]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..patterns.len()).collect();
    order.sort_by(|&a, &b| specificity(patterns[a], patterns[b]));
    order
}

/// Indices of `#[nest]` prefixes in the order they are tried: more segments
/// first, since a prefix matches the start of locations of every length,
/// then segment by segment a literal before a parameter, as
/// [`specificity`] ranks them.
pub(crate) fn nest_order(prefixes: &[&[Segment]]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..prefixes.len()).collect();
    order.sort_by(|&a, &b| {
        let (a, b) = (prefixes[a], prefixes[b]);
        b.len().cmp(&a.len()).then_with(|| specificity(a, b))
    });
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(pattern: &str) -> Vec<Segment> {
        parse(pattern).unwrap_or_else(|error| panic!("{pattern:?} parses: {error}"))
    }

    fn a_pattern_is_segments_or_the_reason_it_is_not() {
        let literal = |text: &str| Segment::Literal(text.to_owned());
        let param = |name: &str| Segment::Param(name.to_owned());
        let accepted: [(&str, Vec<Segment>); 5] = [
            ("/", Vec::new()),
            ("/notes", vec![literal("notes")]),
            ("/note/:id", vec![literal("note"), param("id")]),
            ("/:type/x", vec![param("type"), literal("x")]),
            (
                "/\u{e9}t\u{e9}/a b",
                vec![literal("\u{e9}t\u{e9}"), literal("a b")],
            ),
        ];
        for (pattern, expected) in accepted {
            assert_eq!(parse(pattern), Ok(expected), "{pattern:?}");
        }
        let refused: [(&str, &str); 11] = [
            ("", "starts with `/`"),
            ("notes", "starts with `/`"),
            ("/notes/", "no trailing `/`"),
            ("//notes", "no empty segment"),
            ("/a//b", "no empty segment"),
            ("/notes?tag=x", "no `?` query"),
            ("/notes#top", "no `?` query"),
            ("/a%20b", "no `?` query"),
            ("/note/:", "`:` is not a parameter"),
            ("/note/:my-id", "`:my-id` is not a parameter"),
            ("/note/: id", "`: id` is not a parameter"),
        ];
        for (pattern, reason) in refused {
            let error = parse(pattern).expect_err(pattern);
            assert!(error.contains(reason), "{pattern:?}: {error}");
        }
    }

    fn match_order_puts_literals_before_parameters() {
        let patterns = [
            parsed("/s/:slug"),
            parsed("/:any/new"),
            parsed("/s/new"),
            parsed("/"),
            parsed("/tag/:name"),
        ];
        let patterns: Vec<&[Segment]> = patterns.iter().map(Vec::as_slice).collect();
        let order: Vec<usize> = match_order(&patterns);
        // Root first; `/s/new` before `/s/:slug` although declared after it;
        // a leading literal before a leading parameter.
        assert_eq!(order[0], 3);
        let rank = |index: usize| order.iter().position(|&i| i == index).expect("ranked");
        assert!(rank(2) < rank(0), "{order:?}");
        assert!(rank(0) < rank(1), "{order:?}");
        assert!(rank(4) < rank(1), "{order:?}");
    }
    fn two_patterns_share_a_shape_when_they_match_the_same_locations() {
        let cases: [(&str, &str, bool); 6] = [
            ("/", "/", true),
            ("/n/:a", "/n/:b", true),
            ("/n/new", "/n/new", true),
            ("/n/:a", "/n/new", false),
            ("/n", "/n/:a", false),
            ("/:a/n", "/n/:a", false),
        ];
        for (a, b, expected) in cases {
            assert_eq!(same_shape(&parsed(a), &parsed(b)), expected, "{a} {b}");
        }
    }

    fn a_nest_prefix_has_no_trailing_slash_but_the_root() {
        assert_eq!(parse_prefix("/"), Ok(Vec::new()));
        assert_eq!(parse_prefix("/settings"), parse("/settings"));
        for prefix in ["/settings/", "/org/:org/"] {
            let error = parse_prefix(prefix).expect_err(prefix);
            assert!(
                error.contains("a nest prefix has no trailing `/`"),
                "{error}"
            );
            assert!(
                error.contains(&format!("write `{}`", prefix.trim_end_matches('/'))),
                "{error}"
            );
        }
        let error = parse_prefix("settings").expect_err("no leading slash");
        assert!(error.contains("starts with `/`"), "{error}");
    }

    fn nest_order_tries_more_segments_first_then_literals() {
        let prefixes = [
            parsed("/"),
            parsed("/a/:x"),
            parsed("/a"),
            parsed("/a/new"),
            parsed("/:any/b/c"),
        ];
        let prefixes: Vec<&[Segment]> = prefixes.iter().map(Vec::as_slice).collect();
        assert_eq!(nest_order(&prefixes), [4, 3, 1, 2, 0]);
    }

    #[test]
    fn route_pattern_contract() {
        a_pattern_is_segments_or_the_reason_it_is_not();
        match_order_puts_literals_before_parameters();
        two_patterns_share_a_shape_when_they_match_the_same_locations();
        a_nest_prefix_has_no_trailing_slash_but_the_root();
        nest_order_tries_more_segments_first_then_literals();
    }
}
