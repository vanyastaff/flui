//! The address of an HTTP request, checked and written one way before any
//! host's network stack reads it.

use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::ops::Range;
use std::str::FromStr;

use super::HttpError;

/// An `http` or `https` URL a client can request.
///
/// Every host is handed the same text, so no stack's own parser decides what
/// an address means: the scheme and the host are in lowercase, the scheme's
/// default port is not written, the path starts with `/` and has no `.` or
/// `..` segment (`%2e` is a dot there), a character RFC 3986 keeps out of a
/// path or a query is percent-encoded as UTF-8, and so is a `'` in a query, as
/// a browser writes it, a `%` that starts no escape is written `%25`, and there
/// is no fragment, which is never sent. An escape keeps the case of its digits,
/// which a signature may cover.
///
/// The host is a name of ASCII letters, digits, `-`, `_` and `.`, an IPv4
/// address, or an IPv6 one in brackets; a name in another script is written in
/// Punycode. A host whose last label is a number is an IPv4 address in one of
/// the forms a system's lookup takes (`127.1`, `0x7f000001`, `2130706433`) and is
/// written in four decimals, or it is refused. So is an IPv6 address that maps an
/// IPv4 one (`[::ffff:127.0.0.1]`), which leads to the same server; a browser
/// keeps that one apart. So a check of [`host`](Self::host) against a list of
/// addresses sees where the request goes. A name keeps the dot it may end in:
/// `localhost.` and `localhost` are two names. An address that carries a user
/// or a password before its host is refused: it would reach logs and other
/// servers with the address. Credentials go in a header.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct HttpUrl {
    text: Box<str>,
    /// Where the host is in `text`, the brackets of an IPv6 one included.
    host: Range<usize>,
    port: u16,
    /// Where the path starts in `text`: the end of its origin.
    path: usize,
}

/// Why a string is not an [`HttpUrl`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum InvalidUrl {
    /// It is longer than [`HttpUrl::MAX_LEN`] bytes, as given or as written.
    #[error("it is longer than {} bytes", HttpUrl::MAX_LEN)]
    TooLong,
    /// It does not start with `http://` or `https://`: another scheme, or a
    /// reference with none.
    #[error("it does not start with http:// or https://")]
    Scheme,
    /// It names a user, and maybe a password, before its host.
    #[error("it names a user before its host")]
    Credentials,
    /// It has no host, one with a character a host name does not have, or one
    /// that ends in a number and is no IPv4 address.
    #[error("it has no valid host")]
    Host,
    /// Its port is not a number up to 65535.
    #[error("its port is not a number up to 65535")]
    Port,
    /// It has a control character.
    #[error("it has a control character")]
    ControlCharacter,
}

impl HttpUrl {
    /// The longest address, in bytes: past what servers take, and within what
    /// every host's stack does.
    pub const MAX_LEN: usize = 32 * 1024;

    /// The address `url` writes.
    ///
    /// # Errors
    ///
    /// [`HttpError::InvalidUrl`] with the first rule `url` breaks.
    pub fn try_new(url: &str) -> Result<Self, HttpError> {
        Self::parse(url).map_err(|reason| HttpError::InvalidUrl {
            url: abridged(url),
            reason,
        })
    }

    fn parse(url: &str) -> Result<Self, InvalidUrl> {
        // Before anything reads or copies the rest of it.
        if url.len() > Self::MAX_LEN {
            return Err(InvalidUrl::TooLong);
        }
        if url.chars().any(char::is_control) {
            return Err(InvalidUrl::ControlCharacter);
        }
        let (scheme, rest) = url.split_once("://").ok_or(InvalidUrl::Scheme)?;
        let (scheme, default_port) = if scheme.eq_ignore_ascii_case("https") {
            ("https", 443)
        } else if scheme.eq_ignore_ascii_case("http") {
            ("http", 80)
        } else {
            return Err(InvalidUrl::Scheme);
        };
        let (authority, target) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
        if authority.contains('@') {
            return Err(InvalidUrl::Credentials);
        }
        let (host, port) = host_and_port(authority)?;

        let mut text = String::with_capacity(url.len() + 1);
        text.push_str(scheme);
        text.push_str("://");
        let start = text.len();
        text.push_str(&host);
        let host = start..text.len();
        if let Some(port) = port.filter(|port| *port != default_port) {
            text.push(':');
            text.push_str(&port.to_string());
        }
        let path = text.len();
        let target = target.split_once('#').map_or(target, |(target, _)| target);
        let (segments, query) = match target.split_once('?') {
            Some((segments, query)) => (segments, Some(query)),
            None => (target, None),
        };
        push_encoded(&mut text, &without_dot_segments(segments), |_| false);
        if let Some(query) = query {
            text.push('?');
            // RFC 3986 allows it there, and the URL standard does not.
            push_encoded(&mut text, query, |byte| byte == b'\'');
        }
        if text.len() > Self::MAX_LEN {
            return Err(InvalidUrl::TooLong);
        }
        Ok(Self {
            text: text.into_boxed_str(),
            host,
            port: port.unwrap_or(default_port),
            path,
        })
    }

    /// The address `reference` names when this one is its base (RFC 3986 §5):
    /// where a `Location` header, or a link in a fetched document, leads.
    ///
    /// # Errors
    ///
    /// [`HttpError::InvalidUrl`] when that is not an address this type holds.
    pub fn join(&self, reference: &str) -> Result<Self, HttpError> {
        if has_scheme(reference) {
            return Self::try_new(reference);
        }
        let reference = reference
            .split_once('#')
            .map_or(reference, |(reference, _)| reference);
        let path = self.path_and_query();
        let path = path.split_once('?').map_or(path, |(path, _)| path);
        let joined = if reference.is_empty() {
            return Ok(self.clone());
        } else if reference.starts_with("//") {
            format!("{}:{reference}", self.scheme())
        } else if reference.starts_with('/') {
            format!("{}{reference}", self.origin())
        } else if reference.starts_with('?') {
            format!("{}{path}{reference}", self.origin())
        } else {
            let directory = &path[..=path.rfind('/').unwrap_or(0)];
            format!("{}{directory}{reference}", self.origin())
        };
        Self::try_new(&joined)
    }

    /// The address as it is written.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// `http` or `https`.
    #[must_use]
    pub fn scheme(&self) -> &str {
        if self.is_secure() { "https" } else { "http" }
    }

    /// Whether the scheme is `https`.
    #[must_use]
    pub fn is_secure(&self) -> bool {
        self.text.starts_with("https:")
    }

    /// The host, an IPv6 one in its brackets.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.text[self.host.clone()]
    }

    /// The port: the scheme's default when the address names none.
    #[must_use]
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The scheme, the host and the port when it is not the scheme's default:
    /// two addresses with one origin reach one server.
    #[must_use]
    pub fn origin(&self) -> &str {
        &self.text[..self.path]
    }

    /// The path and the query, as the request line names them.
    #[must_use]
    pub fn path_and_query(&self) -> &str {
        &self.text[self.path..]
    }
}

impl FromStr for HttpUrl {
    type Err = HttpError;

    fn from_str(url: &str) -> Result<Self, HttpError> {
        Self::try_new(url)
    }
}

impl TryFrom<&str> for HttpUrl {
    type Error = HttpError;

    fn try_from(url: &str) -> Result<Self, HttpError> {
        Self::try_new(url)
    }
}

impl AsRef<str> for HttpUrl {
    fn as_ref(&self) -> &str {
        &self.text
    }
}

impl fmt::Display for HttpUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl fmt::Debug for HttpUrl {
    /// Without the query: that is where a signed address keeps its secret.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (shown, hidden) = match self.text.split_once('?') {
            Some((shown, _)) => (shown, "?.."),
            None => (&*self.text, ""),
        };
        write!(f, "HttpUrl({shown}{hidden})")
    }
}

/// What an error keeps of a string that is not an address: enough to find it,
/// with `..` in place of a user, a password, a query and a fragment.
fn abridged(url: &str) -> String {
    const KEPT: usize = 256;

    let scheme = url
        .find("://")
        .filter(|&end| url[..end].bytes().all(|c| c.is_ascii_alphanumeric()));
    let (scheme, rest) = url.split_at(scheme.map_or(0, |end| end + 3));
    let (named, secret) = rest.split_at(rest.find(['?', '#']).unwrap_or(rest.len()));
    // No rule says where a broken address ends its password: any `@` may, one
    // after a `?` too, and then nothing before it is safe to show.
    let (hidden, shown) = if secret.contains('@') {
        ("..", "")
    } else {
        match named.rsplit_once('@') {
            Some((_, host)) => ("..@", host),
            None => ("", named),
        }
    };
    let mut text: String = scheme.chars().take(KEPT).collect();
    text.push_str(hidden);
    text.extend(shown.chars().take(KEPT));
    if !secret.is_empty() && !shown.is_empty() {
        text.push_str(&secret[..1]);
        text.push_str("..");
    }
    text
}

/// The host `authority` names, written one way, and its port.
fn host_and_port(authority: &str) -> Result<(String, Option<u16>), InvalidUrl> {
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        let (address, port) = rest.split_once(']').ok_or(InvalidUrl::Host)?;
        let address = address.parse().map_err(|_| InvalidUrl::Host)?;
        (written_ipv6(address), port)
    } else {
        let (name, port) = authority.split_at(authority.find(':').unwrap_or(authority.len()));
        (written_name(name)?, port)
    };
    let port = match port.strip_prefix(':') {
        // `host:` is `host` (RFC 3986 §3.2.3).
        Some("") => None,
        Some(digits) if digits.bytes().all(|digit| digit.is_ascii_digit()) => {
            Some(digits.parse::<u16>().map_err(|_| InvalidUrl::Port)?)
        }
        Some(_) => return Err(InvalidUrl::Port),
        None if port.is_empty() => None,
        None => return Err(InvalidUrl::Host),
    };
    Ok((host, port))
}

/// `address` in its brackets as the URL standard writes it, or the IPv4 address
/// it maps: a system connects to that one.
fn written_ipv6(address: Ipv6Addr) -> String {
    match address.to_ipv4_mapped() {
        Some(mapped) => mapped.to_string(),
        None => format!("[{address}]"),
    }
}

/// `name` in lowercase, or in four decimals where its last label makes it an
/// IPv4 address (the URL standard's host parser).
fn written_name(name: &str) -> Result<String, InvalidUrl> {
    let named = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.');
    if name.is_empty() || !name.bytes().all(named) {
        return Err(InvalidUrl::Host);
    }
    let labels = name.strip_suffix('.').unwrap_or(name);
    let last = labels.rsplit('.').next().unwrap_or(labels);
    let all_digits = !last.is_empty() && last.bytes().all(|digit| digit.is_ascii_digit());
    if !all_digits && ipv4_number(last).is_none() {
        return Ok(name.to_ascii_lowercase());
    }
    let address = ipv4(labels).ok_or(InvalidUrl::Host)?;
    Ok(address.to_string())
}

/// The IPv4 address `labels` write: up to three bytes, and a last number that
/// fills the bytes they leave.
fn ipv4(labels: &str) -> Option<Ipv4Addr> {
    let mut address = 0;
    let mut bytes_left = 4;
    let mut labels = labels.split('.').peekable();
    while let Some(label) = labels.next() {
        let number = ipv4_number(label)?;
        if labels.peek().is_none() {
            let number = u32::try_from(number).ok()?;
            let fits = u64::from(number) >> (8 * bytes_left) == 0;
            return fits.then(|| Ipv4Addr::from(address | number));
        }
        bytes_left -= 1;
        if bytes_left == 0 {
            // A fifth number follows the fourth.
            return None;
        }
        address |= u32::from(u8::try_from(number).ok()?) << (8 * bytes_left);
    }
    None
}

/// The number `label` writes in an IPv4 address: hexadecimal after `0x`, octal
/// after another `0`, decimal otherwise.
fn ipv4_number(label: &str) -> Option<u64> {
    let (digits, radix) = match label.as_bytes() {
        [b'0', b'x' | b'X'] => return Some(0),
        [b'0', b'x' | b'X', ..] => (&label[2..], 16),
        [b'0', _, ..] => (&label[1..], 8),
        [] => return None,
        _ => (label, 10),
    };
    digits
        .chars()
        .all(|digit| digit.is_digit(radix))
        // Past what the type holds is past what an address does.
        .then(|| u64::from_str_radix(digits, radix).unwrap_or(u64::MAX))
}

/// Whether `reference` starts with a scheme (RFC 3986 §3.1, §4.2).
fn has_scheme(reference: &str) -> bool {
    let end = reference.find([':', '/', '?', '#']);
    end.is_some_and(|end| {
        reference[end..].starts_with(':')
            && reference.starts_with(|first: char| first.is_ascii_alphabetic())
            && reference[..end]
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'.'))
    })
}

/// `path` with its `.` and `..` segments taken (RFC 3986 §5.2.4), starting
/// with `/`.
fn without_dot_segments(path: &str) -> String {
    let mut kept: Vec<&str> = Vec::new();
    let mut segments = path.strip_prefix('/').unwrap_or(path).split('/').peekable();
    while let Some(segment) = segments.next() {
        let last = segments.peek().is_none();
        match dots(segment) {
            1 => {}
            2 => {
                kept.pop();
            }
            _ => {
                kept.push(segment);
                continue;
            }
        }
        if last {
            // A dot segment at the end names the directory it leaves.
            kept.push("");
        }
    }
    let mut path = String::with_capacity(path.len() + 1);
    for segment in kept {
        path.push('/');
        path.push_str(segment);
    }
    if path.is_empty() {
        path.push('/');
    }
    path
}

/// How many dots `segment` is made of, `%2e` for one of them, or 0 when it
/// has anything else: a server that decodes `%2e%2e` leaves the directory as
/// it does for `..`.
fn dots(segment: &str) -> usize {
    let mut rest = segment;
    let mut dots = 0;
    while !rest.is_empty() {
        rest = match (rest.strip_prefix('.'), rest.get(..3)) {
            (Some(rest), _) => rest,
            (None, Some(escape)) if escape.eq_ignore_ascii_case("%2e") => &rest[3..],
            _ => return 0,
        };
        dots += 1;
    }
    dots
}

/// Appends `part`, percent-encoding what RFC 3986 keeps out of a path and a
/// query, and what `besides` names. An escape stays, since `part` is already
/// written as a URL; a `%` that starts none is one the author meant as itself.
fn push_encoded(text: &mut String, part: &str, besides: impl Fn(u8) -> bool) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";

    let bytes = part.as_bytes();
    for (at, &byte) in bytes.iter().enumerate() {
        let as_is = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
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
                    | b'@'
                    | b'/'
                    | b'?'
            )
            || (byte == b'%'
                && bytes
                    .get(at + 1..at + 3)
                    .is_some_and(|digits| digits.iter().all(u8::is_ascii_hexdigit)));
        if as_is && !besides(byte) {
            text.push(char::from(byte));
        } else {
            text.push('%');
            text.push(char::from(HEX[usize::from(byte >> 4)]));
            text.push(char::from(HEX[usize::from(byte & 0xF)]));
        }
    }
}
