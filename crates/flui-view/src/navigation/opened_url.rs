//! A URL the platform opened for the application, and which of them the
//! application declared it handles (ADR-0330 §5, ADR-0307).

use super::{NavigationRefused, RouteParseError, RoutePath};

/// A URL the platform opened for the application: a link the user followed,
/// a custom-scheme URL another application launched, or one the command
/// line carried. Split as RFC 3986, appendix B splits it, with the path and
/// query turned into the [`RoutePath`] the application's Router opens.
///
/// The path is the URL's path, as Flutter and go_router read `uri.path`: the
/// authority is not part of it, so `myapp:///note/3` and
/// `https://example.com/note/3` open `/note/3`, while `myapp://note/3` opens
/// `/3`, its `note` being the host. An empty path opens `/`, and a path with
/// no leading `/` (`myapp:note/3`) opens as if it had one. The fragment
/// addresses nothing in a route location and is dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedUrl {
    /// The scheme, in lower case.
    scheme: String,
    /// The authority's host, in lower case, without user information, port or
    /// a trailing dot; `None` when the URL has no authority or an empty host.
    host: Option<String>,
    /// The authority's port; `None` when it names none.
    port: Option<u16>,
    path: RoutePath,
}

impl OpenedUrl {
    /// The longest URL, in bytes, that [`parse`](Self::parse) reads: a URL
    /// the platform hands over is untrusted input, and its length is checked
    /// before any of it is copied.
    pub const MAX_LEN: usize = flui_platform::MAX_OPENED_URL_LEN;

    /// Split `url` into its scheme, host and route location.
    ///
    /// # Errors
    ///
    /// [`OpenUrlRefused::TooLong`] for a URL over [`Self::MAX_LEN`] bytes;
    /// [`OpenUrlRefused::Malformed`] for text with no scheme or a scheme RFC
    /// 3986 does not allow; [`OpenUrlRefused::Path`] when the path and query
    /// are not a route location (an empty segment, a bad escape).
    pub fn parse(url: &str) -> Result<Self, OpenUrlRefused> {
        if url.len() > Self::MAX_LEN {
            return Err(OpenUrlRefused::TooLong { len: url.len() });
        }
        let malformed = |reason| OpenUrlRefused::Malformed {
            url: url.to_owned(),
            reason,
        };
        let Some((scheme, rest)) = url
            .find([':', '/', '?', '#'])
            .filter(|&at| at > 0 && url.as_bytes()[at] == b':')
            .map(|at| (&url[..at], &url[at + 1..]))
        else {
            return Err(malformed("it has no scheme"));
        };
        if !is_scheme(scheme) {
            return Err(malformed(
                "its scheme is not a letter followed by letters, digits, `+`, `-` or `.`",
            ));
        }
        let rest = match rest.split_once('#') {
            Some((before, _fragment)) => {
                tracing::debug!(
                    scheme,
                    "an opened URL's fragment addresses no route and is dropped"
                );
                before
            }
            None => rest,
        };
        let (rest, query) = match rest.split_once('?') {
            Some((before, query)) => (before, Some(query)),
            None => (rest, None),
        };
        let (host, port, path) = match rest.strip_prefix("//") {
            Some(after) => {
                let end = after.find('/').unwrap_or(after.len());
                let authority = &after[..end];
                let (host, port) = parse_authority(authority).map_err(malformed)?;
                (host, port, &after[end..])
            }
            None => (None, None, rest),
        };
        let mut location = String::with_capacity(path.len() + query.map_or(0, str::len) + 2);
        if !path.starts_with('/') {
            location.push('/');
        }
        location.push_str(path);
        if let Some(query) = query {
            location.push('?');
            location.push_str(query);
        }
        let path = RoutePath::parse(&location).map_err(OpenUrlRefused::Path)?;
        Ok(Self {
            scheme: scheme.to_ascii_lowercase(),
            host,
            port,
            path,
        })
    }

    /// The port the URL names, or `None` when its authority names none.
    #[must_use]
    pub fn port(&self) -> Option<u16> {
        self.port
    }

    /// Whether `self` and `other` have one origin, as a browser compares two
    /// (RFC 6454 §5): the same scheme, the same host and the same port, a
    /// web URL naming none being on its scheme's (80 for `http`, 443 for
    /// `https`). A URL with no host has no origin it shares.
    #[must_use]
    pub fn same_origin(&self, other: &Self) -> bool {
        let port = |url: &Self| {
            url.port.or(match url.scheme.as_str() {
                "http" => Some(80),
                "https" => Some(443),
                _ => None,
            })
        };
        self.host.is_some()
            && self.scheme == other.scheme
            && self.host == other.host
            && port(self) == port(other)
    }

    /// The scheme, in lower case: `https`, or an application's own `myapp`.
    #[must_use]
    pub fn scheme(&self) -> &str {
        &self.scheme
    }

    /// The host, in lower case, or `None` when the URL names none.
    #[must_use]
    pub fn host(&self) -> Option<&str> {
        self.host.as_deref()
    }

    /// The route location the URL opens.
    #[must_use]
    pub fn path(&self) -> &RoutePath {
        &self.path
    }
}

/// `ALPHA *( ALPHA / DIGIT / "+" / "-" / "." )`, RFC 3986 §3.1.
fn is_scheme(scheme: &str) -> bool {
    let mut bytes = scheme.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
}

/// `*( unreserved / pct-encoded / sub-delims [ / ":" ] )`, RFC 3986 §3.2.
fn is_rfc3986_authority_token(text: &str, allow_colon: bool) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'%' {
            if i + 2 >= bytes.len()
                || !bytes[i + 1].is_ascii_hexdigit()
                || !bytes[i + 2].is_ascii_hexdigit()
            {
                return false;
            }
            i += 3;
        } else if b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'-' | b'.'
                    | b'_'
                    | b'~'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
            )
            || (allow_colon && b == b':')
        {
            i += 1;
        } else {
            return false;
        }
    }
    true
}

/// `IPvFuture = "v" 1*HEXDIG "." 1*( unreserved / sub-delims / ":" )`, RFC 3986 §3.2.2.
fn is_ipv_future(inner: &str) -> bool {
    let Some(rest) = inner.strip_prefix(['v', 'V']) else {
        return false;
    };
    let Some((version, addr)) = rest.split_once('.') else {
        return false;
    };
    !version.is_empty()
        && version.bytes().all(|b| b.is_ascii_hexdigit())
        && !addr.is_empty()
        && addr.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'-' | b'.'
                        | b'_'
                        | b'~'
                        | b'!'
                        | b'$'
                        | b'&'
                        | b'\''
                        | b'('
                        | b')'
                        | b'*'
                        | b'+'
                        | b','
                        | b';'
                        | b'='
                        | b':'
                )
        })
}

/// Parse `authority` (`[userinfo@]host[:port]`) into its normalized host and
/// optional port using RFC 3986 §3.2 allow-lists.
fn parse_authority(authority: &str) -> Result<(Option<String>, Option<u16>), &'static str> {
    if authority.is_empty() {
        return Ok((None, None));
    }
    let (has_userinfo, host_port) = match authority.rsplit_once('@') {
        Some((userinfo, host_port)) => {
            if !is_rfc3986_authority_token(userinfo, true) {
                return Err("its userinfo contains an invalid character");
            }
            (true, host_port)
        }
        None => (false, authority),
    };
    if host_port.starts_with('[') {
        let Some(end) = host_port.find(']') else {
            return Err("its IP literal is missing a closing `]`");
        };
        let inner = &host_port[1..end];
        let normalized_ip = if let Ok(ipv6) = inner.parse::<std::net::Ipv6Addr>() {
            format!("[{ipv6}]")
        } else if is_ipv_future(inner) {
            host_port[..=end].to_ascii_lowercase()
        } else {
            return Err("its IP literal is invalid");
        };
        let after = &host_port[end + 1..];
        let port = if after.is_empty() {
            None
        } else if let Some(raw_port) = after.strip_prefix(':') {
            parse_port(raw_port)?
        } else {
            return Err("unexpected text after its IP literal");
        };
        return Ok((Some(normalized_ip), port));
    }

    let (raw_host, has_port_delim, port) = match host_port.split_once(':') {
        Some((host, raw_port)) => (host, true, parse_port(raw_port)?),
        None => (host_port, false, None),
    };
    if raw_host.is_empty() {
        return if has_userinfo {
            Err("its authority names userinfo without a host")
        } else if has_port_delim {
            Err("its authority names a port without a host")
        } else {
            Ok((None, None))
        };
    }
    if !is_rfc3986_authority_token(raw_host, false) {
        return Err("its host contains an invalid character");
    }
    let host = raw_host.strip_suffix('.').unwrap_or(raw_host);
    if host.is_empty() || host.split('.').any(str::is_empty) {
        return Err("its host has an empty domain label");
    }
    Ok((Some(host.to_ascii_lowercase()), port))
}

/// Parse an optional RFC 3986 §3.2.3 port (empty is `None`).
fn parse_port(port: &str) -> Result<Option<u16>, &'static str> {
    if port.is_empty() {
        return Ok(None);
    }
    if !port.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("its port is not a number from 0 to 65535");
    }
    port.parse::<u16>()
        .map(Some)
        .map_err(|_| "its port is not a number from 0 to 65535")
}

/// What an application declares it opens: its own URL schemes, the web
/// domains it is associated with and the file types it opens, as
/// `[package.metadata.flui.declares]` lists them under `url-schemes`,
/// `associated-domains` and `file-types` (ADR-0307).
///
/// The platform hands an application only the URLs it registered for, but a
/// command line or a second instance can carry any text, so the UI runtime
/// admits an opened URL only through this list. A host that registers the
/// application with the system as it runs (an unpackaged Windows build)
/// registers what it lists, and an application that declares a scheme or a
/// file type runs as one instance. Empty by default: an application that
/// declares nothing opens no URL.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OpenDeclarations {
    url_schemes: &'static [&'static str],
    associated_domains: &'static [&'static str],
    file_types: &'static [FileTypeDeclaration],
}

/// One file type an application opens: the `file-types` entry of
/// `[package.metadata.flui.declares]` (ADR-0307 §2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileTypeDeclaration {
    extension: &'static str,
    mime: &'static str,
    name: &'static str,
}

impl FileTypeDeclaration {
    /// The type of files named `*.extension` (without its `.`, such as
    /// `note`), whose MIME type is `mime` (`application/x-notes-note`) and
    /// which the system names `name` (`Note`). `flui build` checks the
    /// manifest's values before a platform carries them; a host that writes
    /// one itself checks it again.
    #[must_use]
    pub const fn new(extension: &'static str, mime: &'static str, name: &'static str) -> Self {
        Self {
            extension,
            mime,
            name,
        }
    }

    /// The extension, without its `.`.
    #[must_use]
    pub const fn extension(&self) -> &'static str {
        self.extension
    }

    /// The MIME type.
    #[must_use]
    pub const fn mime(&self) -> &'static str {
        self.mime
    }

    /// The name the system shows for the type.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        self.name
    }
}

impl OpenDeclarations {
    /// No scheme, no domain and no file type.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            url_schemes: &[],
            associated_domains: &[],
            file_types: &[],
        }
    }

    /// The application's own URL schemes (`myapp`), compared without regard
    /// to case. `http` and `https` here admit nothing: a web URL is admitted
    /// by its domain.
    #[must_use]
    pub const fn url_schemes(self, url_schemes: &'static [&'static str]) -> Self {
        Self {
            url_schemes,
            ..self
        }
    }

    /// The web domains whose `http` and `https` URLs the application opens
    /// (`example.com`), each compared whole and without regard to case: a
    /// subdomain is a domain of its own.
    #[must_use]
    pub const fn associated_domains(self, associated_domains: &'static [&'static str]) -> Self {
        Self {
            associated_domains,
            ..self
        }
    }

    /// The file types the application opens. An opened file reaches the
    /// application whatever its type (`Application::on_open_files` hears
    /// every one); these are the types the system offers to open with it.
    #[must_use]
    pub const fn file_types(self, file_types: &'static [FileTypeDeclaration]) -> Self {
        Self { file_types, ..self }
    }

    /// The file types [`file_types`](Self::file_types) declared.
    #[must_use]
    pub const fn declared_file_types(&self) -> &'static [FileTypeDeclaration] {
        self.file_types
    }

    /// The URL schemes [`url_schemes`](Self::url_schemes) declared.
    #[must_use]
    pub const fn declared_url_schemes(&self) -> &'static [&'static str] {
        self.url_schemes
    }

    /// Whether the application opens `url`: one of `page_origin`, the page a
    /// web application runs in, compared whole ([`OpenedUrl::same_origin`]);
    /// else one it declared, an `http` or `https` URL by its host and any
    /// other by its scheme. The one rule the UI runtime and the application
    /// runner admit an opened URL by.
    ///
    /// # Errors
    ///
    /// [`OpenUrlRefused::UndeclaredDomain`] for a web URL whose host is not an
    /// associated domain, or that has none; [`OpenUrlRefused::UndeclaredScheme`]
    /// for any other scheme the application did not declare.
    pub fn admit(
        &self,
        url: &OpenedUrl,
        page_origin: Option<&OpenedUrl>,
    ) -> Result<(), OpenUrlRefused> {
        if page_origin.is_some_and(|origin| origin.same_origin(url)) {
            return Ok(());
        }
        let declared = |list: &[&str], value: &str| {
            list.iter().any(|entry| {
                let trimmed = entry.trim_end_matches('.');
                if trimmed.eq_ignore_ascii_case(value) {
                    return true;
                }
                if let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']'))
                    && let Ok(ipv6) = inner.parse::<std::net::Ipv6Addr>()
                {
                    return format!("[{ipv6}]") == value;
                }
                false
            })
        };
        if matches!(url.scheme(), "http" | "https") {
            return match url.host() {
                Some(host) if declared(self.associated_domains, host) => Ok(()),
                host => Err(OpenUrlRefused::UndeclaredDomain {
                    host: host.map(str::to_owned),
                }),
            };
        }
        if declared(self.url_schemes, url.scheme()) {
            Ok(())
        } else {
            Err(OpenUrlRefused::UndeclaredScheme {
                scheme: url.scheme().to_owned(),
            })
        }
    }

    /// Whether `url` reaches the application by itself, whoever opens it: one
    /// of `page_origin`, or of a scheme the application declared. A web link
    /// of an associated domain is admitted and yet does not, since a desktop
    /// opens it in the browser.
    #[must_use]
    pub fn owns(&self, url: &OpenedUrl, page_origin: Option<&OpenedUrl>) -> bool {
        let is_the_pages = page_origin.is_some_and(|origin| origin.same_origin(url));
        let is_web = matches!(url.scheme(), "http" | "https");
        is_the_pages || (!is_web && self.admit(url, None).is_ok())
    }
}

/// Why a URL the platform opened was not applied. The stack is unchanged.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OpenUrlRefused {
    /// The URL is longer than [`OpenedUrl::MAX_LEN`] bytes, and none of it
    /// was read.
    #[error(
        "the URL is {len} bytes, over the {} an opened URL may hold",
        OpenedUrl::MAX_LEN
    )]
    TooLong {
        /// Its length in bytes.
        len: usize,
    },
    /// The text is not an absolute URL.
    #[error("{url:?} is not a URL: {reason}")]
    Malformed {
        /// The text that was given.
        url: String,
        /// What is wrong with it.
        reason: &'static str,
    },
    /// The URL's path and query are not a route location.
    #[error("the URL's path is not a route location: {0}")]
    Path(RouteParseError),
    /// The scheme is not one of the application's
    /// [`url_schemes`](OpenDeclarations::url_schemes).
    #[error("the application declares no URL scheme {scheme:?}")]
    UndeclaredScheme {
        /// The scheme, in lower case.
        scheme: String,
    },
    /// A web URL whose host is not one of the application's
    /// [`associated_domains`](OpenDeclarations::associated_domains).
    #[error("the application declares no associated domain {host:?}")]
    UndeclaredDomain {
        /// The host, in lower case, or `None` for a web URL with none.
        host: Option<String>,
    },
    /// The URL was admitted, and its presentation's URL owner refused the
    /// navigation.
    #[error(transparent)]
    Navigation(#[from] NavigationRefused),
}

impl OpenUrlRefused {
    /// What kind of refusal this is, in words that name no part of the URL,
    /// for a log line: an opened link may carry a token, which its
    /// [`Display`](std::fmt::Display) would print.
    #[must_use]
    pub fn reason(&self) -> &'static str {
        match self {
            Self::TooLong { .. } => "too long",
            Self::Malformed { .. } => "not a URL",
            Self::Path(_) => "not a route location",
            Self::UndeclaredScheme { .. } => "undeclared scheme",
            Self::UndeclaredDomain { .. } => "undeclared domain",
            Self::Navigation(_) => "navigation refused",
        }
    }
}
