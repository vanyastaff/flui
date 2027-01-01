//! Web URL strategy (`<base href>` and `#/hash`), cold-start page address
//! normalization, and bounded JS string extraction (ADR-0330 §5, ADR-0546).
//!
//! Lives in `owner` so both the web loop (`owner::web`) and the window's
//! browser-history bridge (`window::web_history`, `window::web::history`) read
//! one definition without an upward `owner -> window` edge (ADR-0151 §10).

#![forbid(unsafe_code)]

/// How route paths map to browser URLs on the web (ADR-0546).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WebUrlStrategy {
    /// Path-based URLs mounted under `base_path` (normalized: `""` for root or
    /// `"/subpath"` without a trailing slash).
    Path { base_path: String },
    /// Hash-based URLs (`#/note/1`), for static hosts without SPA rewrites.
    Hash,
}

impl Default for WebUrlStrategy {
    fn default() -> Self {
        Self::Path {
            base_path: String::new(),
        }
    }
}

impl WebUrlStrategy {
    /// Path strategy derived from a `<base href="...">` attribute value on a
    /// document hosted at `page_origin` (`window.location.origin`). Cross-origin
    /// `<base href>` values (such as CDN asset bases) are ignored.
    #[must_use]
    pub(crate) fn from_base_href(href: Option<&str>, page_origin: Option<&str>) -> Self {
        Self::Path {
            base_path: href.map_or_default(|raw| parse_base_href(raw, page_origin)),
        }
    }

    /// Format a FLUI route path (starting with `/`) as a browser URL string.
    #[must_use]
    pub(crate) fn format_url(&self, route_path: &str) -> String {
        let encoded = history_url(route_path);
        match self {
            Self::Path { base_path } => {
                if base_path.is_empty() {
                    encoded
                } else if encoded == "/" {
                    format!("{base_path}/")
                } else {
                    format!("{base_path}{encoded}")
                }
            }
            Self::Hash => format!("#{encoded}"),
        }
    }

    /// Parse a browser location (`pathname`, `search`, `hash`) back into a FLUI
    /// route path (starting with `/`).
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "companion codec to `format_url` and `rewrite_initial_href` pinned by unit tests"
        )
    )]
    #[must_use]
    pub(crate) fn parse_location(&self, pathname: &str, search: &str, hash: &str) -> String {
        match self {
            Self::Hash => parse_hash_route(hash),
            Self::Path { base_path } => {
                let stripped = strip_base_path(pathname, base_path);
                let normalized = if stripped.is_empty() { "/" } else { stripped };
                if search.is_empty() {
                    normalized.to_owned()
                } else if search.starts_with('?') {
                    format!("{normalized}{search}")
                } else {
                    format!("{normalized}?{search}")
                }
            }
        }
    }

    /// Normalize a cold-start `location.href` under this strategy while keeping
    /// default root-path deployments (`Path { base_path: "" }`) verbatim
    /// (preserving `#fragment` as ADR-0330 §5 specifies).
    #[must_use]
    pub(crate) fn rewrite_initial_href(&self, href: &str) -> String {
        match self {
            Self::Path { base_path } if base_path.is_empty() => href.to_owned(),
            Self::Path { base_path } => {
                let Some((origin, rest)) = split_origin_and_rest(href) else {
                    return href.to_owned();
                };
                let qf_at = rest.find(['?', '#']).unwrap_or(rest.len());
                let (pathname, qf) = rest.split_at(qf_at);
                let stripped = strip_base_path(pathname, base_path);
                let normalized = if stripped.is_empty() { "/" } else { stripped };
                format!("{origin}{normalized}{qf}")
            }
            Self::Hash => {
                let Some((origin, rest)) = split_origin_and_rest(href) else {
                    return href.to_owned();
                };
                let hash = rest.find('#').map_or("", |at| &rest[at..]);
                let route = parse_hash_route(hash);
                format!("{origin}{route}")
            }
        }
    }
}

fn parse_hash_route(hash: &str) -> String {
    let raw = hash.strip_prefix('#').unwrap_or(hash);
    // Only hashes starting with `/` address a route; plain document anchors
    // (`#section`) or empty hashes open `/`. Strip any secondary `#fragment`
    // so `RoutePath::parse` accepts it.
    let route = raw.split('#').next().unwrap_or(raw);
    if route.starts_with('/') {
        route.to_owned()
    } else {
        "/".to_owned()
    }
}

fn split_origin_and_rest(url: &str) -> Option<(&str, &str)> {
    let (scheme, after_scheme) = url.split_once("://")?;
    if scheme.is_empty() {
        return None;
    }
    let authority_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    if authority_end == 0 {
        return None;
    }
    let origin_len = scheme.len() + 3 + authority_end;
    Some((&url[..origin_len], &url[origin_len..]))
}

fn parse_origin_parts(origin: &str) -> Option<(&str, &str, Option<u16>)> {
    let trimmed = origin.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("null") {
        return None;
    }
    let (scheme, rest) = trimmed.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    if scheme.is_empty() || authority.is_empty() {
        return None;
    }
    let (host, port) = split_host_and_port(authority)?;
    let effective_port = port.or_else(|| default_scheme_port(scheme));
    Some((scheme, host, effective_port))
}

fn split_host_and_port(authority: &str) -> Option<(&str, Option<u16>)> {
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
    if host_port.starts_with('[') {
        let end = host_port.find(']')?;
        let host = &host_port[..=end];
        let after = &host_port[end + 1..];
        let port = if after.is_empty() {
            None
        } else {
            let raw = after.strip_prefix(':')?;
            if raw.is_empty() {
                None
            } else {
                Some(raw.parse::<u16>().ok()?)
            }
        };
        return Some((host, port));
    }
    match host_port.split_once(':') {
        Some((host, "")) if !host.is_empty() => Some((host, None)),
        Some((host, raw_port)) if !host.is_empty() => Some((host, Some(raw_port.parse().ok()?))),
        None if !host_port.is_empty() => Some((host_port, None)),
        _ => None,
    }
}

fn default_scheme_port(scheme: &str) -> Option<u16> {
    if scheme.eq_ignore_ascii_case("http") {
        Some(80)
    } else if scheme.eq_ignore_ascii_case("https") {
        Some(443)
    } else {
        None
    }
}

fn hosts_equal(a: &str, b: &str) -> bool {
    if let (Some(a_v6), Some(b_v6)) = (
        a.strip_prefix('[').and_then(|s| s.strip_suffix(']')),
        b.strip_prefix('[').and_then(|s| s.strip_suffix(']')),
    ) && let (Ok(addr_a), Ok(addr_b)) = (
        a_v6.parse::<std::net::Ipv6Addr>(),
        b_v6.parse::<std::net::Ipv6Addr>(),
    ) {
        return addr_a == addr_b;
    }
    a.eq_ignore_ascii_case(b)
}

/// Normalize a `<base href="...">` string (same-origin absolute URL, same-origin
/// protocol-relative URL, or relative path) into a single-leading-slash
/// directory subpath without trailing slash (`""` for root).
///
/// Follows RFC 3986 §5.2.3/§5.2.4:
/// - Ignores cross-origin or non-hierarchical `<base href>` values so CDN asset
///   bases (`<base href="https://cdn.example.com/static/">`) never hijack route
///   formatting or trigger `pushState` `SecurityError`s.
/// - Drops any non-slash-terminated file segment (`<base href="/app/index.html">`
///   -> `"/app"`, `<base href="/index.html">` -> `""`).
#[must_use]
pub(crate) fn parse_base_href(href: &str, page_origin: Option<&str>) -> String {
    let trimmed = href.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    // Strip query and fragment BEFORE locating the authority's trailing `/` so
    // `https://example.com?a=/b` yields `""` rather than `"/b"`.
    let before_qf = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
    let path_only = if let Some((scheme, after_scheme)) = before_qf.split_once("://") {
        let authority_end = after_scheme.find('/').unwrap_or(after_scheme.len());
        let authority = &after_scheme[..authority_end];
        let Some((orig_scheme, orig_host, orig_port)) = page_origin.and_then(parse_origin_parts)
        else {
            return String::new();
        };
        let Some((base_host, raw_base_port)) = split_host_and_port(authority) else {
            return String::new();
        };
        let base_port = raw_base_port.or_else(|| default_scheme_port(scheme));
        if !scheme.eq_ignore_ascii_case(orig_scheme)
            || !hosts_equal(base_host, orig_host)
            || base_port != orig_port
        {
            return String::new();
        }
        if authority_end < after_scheme.len() {
            &after_scheme[authority_end..]
        } else {
            "/"
        }
    } else if let Some(after_slashes) = before_qf.strip_prefix("//") {
        let authority_end = after_slashes.find('/').unwrap_or(after_slashes.len());
        let authority = &after_slashes[..authority_end];
        let Some((orig_scheme, orig_host, orig_port)) = page_origin.and_then(parse_origin_parts)
        else {
            return String::new();
        };
        let Some((base_host, raw_base_port)) = split_host_and_port(authority) else {
            return String::new();
        };
        let base_port = raw_base_port.or_else(|| default_scheme_port(orig_scheme));
        if !hosts_equal(base_host, orig_host) || base_port != orig_port {
            return String::new();
        }
        if authority_end < after_slashes.len() {
            &after_slashes[authority_end..]
        } else {
            "/"
        }
    } else {
        // Reject non-hierarchical schemes without `//` (`data:...`, `mailto:...`).
        let first_slash = before_qf.find('/').unwrap_or(before_qf.len());
        if before_qf[..first_slash].contains(':') {
            return String::new();
        }
        before_qf
    };

    // RFC 3986 §5.2.3: a `<base href>` names a directory up to its last `/`,
    // unless its final segment is `.` or `..` (which already denotes a
    // directory). Non-slash-terminated file names (`index.html`) are dropped.
    let is_dot_dir = path_only == "."
        || path_only == ".."
        || path_only.ends_with("/.")
        || path_only.ends_with("/..");
    let dir_part = if path_only.ends_with('/') || is_dot_dir {
        path_only
    } else {
        match path_only.rfind('/') {
            Some(last_slash) => &path_only[..=last_slash],
            None => "",
        }
    };

    let mut segments: Vec<String> = Vec::new();
    for seg in dir_part.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                let _ = segments.pop();
            }
            other => segments.push(percent_encode_path_segment(other)),
        }
    }
    if segments.is_empty() {
        String::new()
    } else {
        format!("/{}", segments.join("/"))
    }
}

/// Percent-encode raw bytes in the WHATWG URL path percent-encode set while
/// preserving existing valid `%XX` hex triplets so `<base href="/my app/">`,
/// `<base href="/my%20app/">`, and `<base href="/états/">` match browser
/// `location.pathname` and `location.href`.
fn percent_encode_path_segment(segment: &str) -> String {
    let bytes = segment.as_bytes();
    let mut out = String::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'%'
            && i + 2 < bytes.len()
            && bytes[i + 1].is_ascii_hexdigit()
            && bytes[i + 2].is_ascii_hexdigit()
        {
            out.push('%');
            out.push(char::from(bytes[i + 1]));
            out.push(char::from(bytes[i + 2]));
            i += 3;
            continue;
        }
        if b <= 0x1F
            || b >= 0x7F
            || matches!(
                b,
                b' ' | b'"' | b'#' | b'<' | b'>' | b'?' | b'^' | b'`' | b'{' | b'}'
            )
        {
            use std::fmt::Write as _;
            let _ = write!(out, "%{b:02X}");
        } else {
            out.push(char::from(b));
        }
        i += 1;
    }
    out
}

/// Strip `base_path` from `pathname` only on a segment boundary (`Dioxus#1564`),
/// matching `%XX` hex digits case-insensitively so base `"/app"` strips
/// `"/app"` and `"/app/note/1"` (and `"/%c3%a9tats"` strips `"/%C3%A9tats/1"`)
/// while leaving `"/application"` intact.
pub(crate) fn strip_base_path<'a>(pathname: &'a str, base_path: &str) -> &'a str {
    if base_path.is_empty() || pathname.len() < base_path.len() {
        return pathname;
    }
    if !starts_with_pct_case_insensitive(pathname.as_bytes(), base_path.as_bytes()) {
        return pathname;
    }
    let rest = &pathname[base_path.len()..];
    if rest.is_empty() || rest.starts_with('/') {
        rest
    } else {
        pathname
    }
}

fn starts_with_pct_case_insensitive(haystack: &[u8], prefix: &[u8]) -> bool {
    if haystack.len() < prefix.len() {
        return false;
    }
    let mut i = 0;
    while i < prefix.len() {
        if prefix[i] == b'%'
            && haystack[i] == b'%'
            && i + 2 < prefix.len()
            && prefix[i + 1].is_ascii_hexdigit()
            && prefix[i + 2].is_ascii_hexdigit()
            && haystack[i + 1].is_ascii_hexdigit()
            && haystack[i + 2].is_ascii_hexdigit()
        {
            if !prefix[i + 1].eq_ignore_ascii_case(&haystack[i + 1])
                || !prefix[i + 2].eq_ignore_ascii_case(&haystack[i + 2])
            {
                return false;
            }
            i += 3;
            continue;
        }
        if haystack[i] != prefix[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Extract the pre-`#` portion of a bounded `location.href` read (`Ok(href)`
/// when `<= max_units`, or `Err(prefix)` holding `max_units + 1` units),
/// returning `Some` whenever `#` appears within `max_units` even if the
/// `#hash` route itself pushes total `location.href` past `max_units`.
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn extract_bounded_href_before_hash(
    bounded_href: Result<String, String>,
) -> Option<String> {
    match bounded_href {
        Ok(href) => Some(href.split('#').next().unwrap_or(&href).to_owned()),
        Err(oversized_prefix) => oversized_prefix
            .find('#')
            .map(|at| oversized_prefix[..at].to_owned()),
    }
}

/// Normalize a bounded cold-start location read under `strategy` so `<base href>`
/// prefixes or long `#/route` hashes are stripped before downstream
/// `MAX_OPENED_URL_LEN` checks while genuinely oversized routes still remain
/// oversized and trigger `TooLong` refusal.
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn rewrite_bounded_initial_address(
    strategy: &WebUrlStrategy,
    origin: Option<&str>,
    bounded_hash: Option<Result<String, String>>,
    bounded_href: Option<Result<String, String>>,
) -> Option<String> {
    if matches!(strategy, WebUrlStrategy::Hash)
        && let Some(origin) = origin
    {
        return Some(match bounded_hash {
            Some(Ok(hash)) => {
                let route = parse_hash_route(&hash);
                format!("{origin}{route}")
            }
            Some(Err(oversized_hash)) => {
                let raw = oversized_hash
                    .strip_prefix('#')
                    .unwrap_or(oversized_hash.as_str());
                if raw.starts_with('/') {
                    match raw.find('#') {
                        Some(second_hash) => format!("{origin}{}", &raw[..second_hash]),
                        None => oversized_hash,
                    }
                } else {
                    format!("{origin}/")
                }
            }
            None => format!("{origin}/"),
        });
    }
    match bounded_href? {
        Ok(href) => Some(strategy.rewrite_initial_href(&href)),
        Err(oversized_prefix) => Some(oversized_prefix),
    }
}

/// A route path as a history URL: a `.` or `..` segment in the path, which
/// URL parsing would collapse, is percent-encoded so the page keeps the path
/// it showed; any `?query` suffix stays untouched.
#[must_use]
pub(crate) fn history_url(path: &str) -> String {
    let (path_part, query) = match path.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (path, None),
    };
    let mut out = path_part
        .split('/')
        .map(|segment| match segment {
            "." => "%2E",
            ".." => "%2E%2E",
            other => other,
        })
        .collect::<Vec<&str>>()
        .join("/");
    if let Some(query) = query {
        out.push('?');
        out.push_str(query);
    }
    out
}

#[cfg(target_arch = "wasm32")]
mod dom {
    use flui_platform::MAX_OPENED_URL_LEN;
    use wasm_bindgen::{JsCast, JsValue};

    use super::WebUrlStrategy;

    /// Read a JS string value with its UTF-16 code-unit length bounded BEFORE
    /// copying into Wasm linear memory.
    ///
    /// Returns `Some(Ok(text))` when `text` fits within `max_units`, or
    /// `Some(Err(prefix))` holding `max_units + 1` UTF-16 units when oversized
    /// so downstream length checks (`OpenedItems::bounded` / `OpenedUrl::MAX_LEN`)
    /// record and reject the overflow without allocating multi-megabyte buffers.
    pub(crate) fn read_bounded_js_string(
        val: &JsValue,
        max_units: usize,
    ) -> Option<Result<String, String>> {
        let js_str = val.dyn_ref::<js_sys::JsString>()?;
        let len = usize::try_from(js_str.length()).unwrap_or(usize::MAX);
        if len <= max_units {
            js_str.as_string().map(Ok)
        } else {
            let slice_end = u32::try_from(max_units.saturating_add(1)).unwrap_or(u32::MAX);
            js_str.slice(0, slice_end).as_string().map(Err)
        }
    }

    /// Read `window.location.origin` with bounded length, returning `None` if
    /// missing, `"null"`, empty, or oversized.
    pub(crate) fn bounded_page_origin() -> Option<String> {
        let window = web_sys::window()?;
        let location = js_sys::Reflect::get(&window, &JsValue::from_str("location")).ok()?;
        let origin_val = js_sys::Reflect::get(&location, &JsValue::from_str("origin")).ok()?;
        let origin = read_bounded_js_string(&origin_val, MAX_OPENED_URL_LEN)?.ok()?;
        (!origin.is_empty() && !origin.eq_ignore_ascii_case("null")).then_some(origin)
    }

    /// Detect `<meta name="flui-url-strategy" content="hash">` or same-origin
    /// `<base href="...">` from the host document without touching
    /// `history.scrollRestoration` or copying unbounded DOM strings.
    pub(crate) fn detect_url_strategy() -> WebUrlStrategy {
        let Some(document) = web_sys::window().and_then(|w| w.document()) else {
            return WebUrlStrategy::default();
        };
        if let Ok(Some(meta)) = document.query_selector(r#"meta[name="flui-url-strategy"]"#)
            && bounded_attribute(&meta, "content", 32)
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("hash"))
        {
            return WebUrlStrategy::Hash;
        }
        let base_href = document
            .query_selector("base[href]")
            .ok()
            .flatten()
            .and_then(|el| bounded_attribute(&el, "href", MAX_OPENED_URL_LEN));
        let origin = bounded_page_origin();
        WebUrlStrategy::from_base_href(base_href.as_deref(), origin.as_deref())
    }

    fn bounded_attribute(el: &web_sys::Element, attr: &str, max_units: usize) -> Option<String> {
        let get_attr = js_sys::Reflect::get(el, &JsValue::from_str("getAttribute"))
            .ok()?
            .dyn_into::<js_sys::Function>()
            .ok()?;
        let val = get_attr.call1(el, &JsValue::from_str(attr)).ok()?;
        read_bounded_js_string(&val, max_units)?.ok()
    }

    /// Read the cold-start browser address with bounded DOM copies, stripping
    /// `<base href>` subpaths or extracting `#/route` hashes before downstream
    /// `MAX_OPENED_URL_LEN` checks so valid routes under subpaths or hash
    /// routing are never prematurely truncated.
    pub(crate) fn initial_page_address() -> Option<String> {
        let window = web_sys::window()?;
        let location = js_sys::Reflect::get(&window, &JsValue::from_str("location")).ok()?;
        let strategy = detect_url_strategy();
        match &strategy {
            WebUrlStrategy::Hash => {
                let origin = bounded_page_origin();
                if origin.is_some() {
                    let bounded_hash = js_sys::Reflect::get(&location, &JsValue::from_str("hash"))
                        .ok()
                        .and_then(|v| read_bounded_js_string(&v, MAX_OPENED_URL_LEN));
                    super::rewrite_bounded_initial_address(
                        &strategy,
                        origin.as_deref(),
                        bounded_hash,
                        None,
                    )
                } else {
                    let href_val =
                        js_sys::Reflect::get(&location, &JsValue::from_str("href")).ok()?;
                    let bounded_href =
                        read_bounded_js_string(&href_val, MAX_OPENED_URL_LEN.saturating_mul(2));
                    super::rewrite_bounded_initial_address(&strategy, None, None, bounded_href)
                }
            }
            WebUrlStrategy::Path { base_path } => {
                let href_val = js_sys::Reflect::get(&location, &JsValue::from_str("href")).ok()?;
                let max_units = MAX_OPENED_URL_LEN.saturating_add(base_path.len());
                let bounded_href = read_bounded_js_string(&href_val, max_units);
                super::rewrite_bounded_initial_address(&strategy, None, None, bounded_href)
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) use dom::{
    bounded_page_origin, detect_url_strategy, initial_page_address, read_bounded_js_string,
};
