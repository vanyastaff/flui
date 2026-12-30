//! Which answers a host keeps between requests, how long one holds, and what a server is asked once
//! it does not: RFC 9111 for the cache of one application (ADR-0612 §2).
//!
//! Every time is handed in, in seconds since the Unix epoch, so the rules read no clock.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::date::seconds_of;
use super::{HeaderName, HeaderValue, Headers, HttpRequest, Method, StatusCode};

/// Whether a request's answer may come from what the host keeps on its disk, and be kept there.
///
/// Kept is a `GET`'s answer 200 that its server lets one keep (RFC 9111), of 16 MiB and an eighth of
/// all that may be kept at most. One
/// that may be a person's is not: where the request has any header but `accept`, `accept-language`,
/// `accept-encoding` and `user-agent`, only an answer that says `public` is kept, and one that sets a
/// cookie never. The address is no header: a picture whose address holds a token is kept as any
/// other, unless its server says `no-store` or its request [`Never`](Self::Never).
///
/// A server's `no-cache` and `must-revalidate` go before all of this: such an answer waits for its
/// server each time it is out of date, and does not stand in for it.
///
/// In a browser the page's own cache decides, whatever a request says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Keep {
    /// Neither. For answers that are data, which are not to outlive a sign-out.
    #[default]
    Never,
    /// As long as the server says. After it the server is asked whether the answer still holds, and
    /// the kept one stands in for a server that is not reached or fails.
    ByTheServer,
    /// The kept one at once, also when it is old: it is renewed behind the answer, for the next
    /// request. For what is better seen as it was than waited for, a picture or a map.
    ///
    /// One that is out of date for more than [`OLD_FOR_AT_MOST`](Self::OLD_FOR_AT_MOST) is asked for as
    /// [`ByTheServer`](Self::ByTheServer) has it.
    OldFirst,
}

impl Keep {
    /// How long an answer that is out of date still goes first.
    pub const OLD_FOR_AT_MOST: Duration = Duration::from_hours(7 * 24);
}

/// The headers of a request that name nobody: what an answer to them says, it says to all.
const NAME_NOBODY: [&str; 4] = ["accept", "accept-encoding", "accept-language", "user-agent"];

/// The headers by which an application speaks to a cache itself.
const OF_A_CACHE: [&str; 8] = [
    "cache-control",
    "if-match",
    "if-modified-since",
    "if-none-match",
    "if-range",
    "if-unmodified-since",
    "pragma",
    "range",
];

/// What the head of a 304 says of a body, and the kept body is another: it arrived decoded.
const OF_THE_BODY: [&str; 5] = [
    "content-encoding",
    "content-length",
    "content-range",
    "content-type",
    "transfer-encoding",
];

/// The longest an answer holds that does not say how long.
const GUESSED: u64 = 24 * 60 * 60;

impl HttpRequest {
    /// Whether the kept answer may answer this request, and its answer be kept.
    ///
    /// Only a `GET` that asks for it, and that says nothing to a cache itself: a request with a
    /// condition, a range or a `cache-control` of its own goes to the server as it is.
    #[must_use]
    pub fn looks_among_the_kept(&self) -> bool {
        self.keep != Keep::Never
            && self.method == Method::Get
            && !(self.headers.iter()).any(|(name, _)| OF_A_CACHE.contains(&name.as_str()))
    }

    /// Whether an answer of `status` makes the kept one of its address wrong: this request changed
    /// something there (RFC 9111 §4.4), or the address is gone or leads elsewhere for good.
    #[must_use]
    pub fn outdates_the_kept(&self, status: StatusCode) -> bool {
        match self.method {
            Method::Get => matches!(status.as_u16(), 301 | 308 | 404 | 410),
            Method::Head | Method::Options => false,
            Method::Post | Method::Put | Method::Patch | Method::Delete => {
                (200..400).contains(&status.as_u16())
            }
        }
    }

    /// Whether every header the application gave this request, those a redirect took away
    /// included, is one that names nobody.
    fn names_nobody(&self) -> bool {
        !self.left_a_header_behind && self.headers.iter().all(|(name, _)| is_of_nobody(name))
    }
}

pub(super) fn is_of_nobody(name: &HeaderName) -> bool {
    NAME_NOBODY.contains(&name.as_str())
}

/// `time` as the rules here count it; a time before the epoch is the epoch.
#[must_use]
pub fn seconds_since_epoch(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// How a kept answer stands at a moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Standing {
    /// It answers, and the server is not asked.
    Fresh,
    /// It answers, and the server is asked behind it.
    OldFirst,
    /// The server is asked, and it stands in for one that is not reached or fails.
    InReserve,
    /// The server is asked, and nothing stands in for it.
    Refused,
}

/// The head of an answer that is kept, with the times it went by.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct KeptHead {
    /// The headers it arrived with, renewed by every 304 since.
    pub headers: Headers,
    /// What the request had under each header the answer varies by.
    pub varied_by: Headers,
    /// Of the answer, or of the last 304 since.
    pub times: AnswerTimes,
}

/// The two times an answer's age is counted from, in seconds since the epoch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "the two times of one exchange, named where they are given"
)]
pub struct AnswerTimes {
    /// When it was asked for.
    pub asked: u64,
    /// When its head arrived.
    pub answered: u64,
}

impl KeptHead {
    /// The head to keep of the answer `status` and `headers` to `request`; `None` where the answer
    /// is not kept.
    #[must_use]
    pub fn of(
        request: &HttpRequest,
        status: StatusCode,
        headers: &Headers,
        times: AnswerTimes,
    ) -> Option<Self> {
        if status != StatusCode::OK {
            return None;
        }
        Self::admitted(request, headers.clone(), times)
    }

    /// The one rule on what may lie on the disk, for an answer that came whole and for one a 304
    /// gave new headers.
    fn admitted(request: &HttpRequest, headers: Headers, times: AnswerTimes) -> Option<Self> {
        let says = Directives::of(&headers);
        let is_kept = request.looks_among_the_kept()
            && !says.no_store
            && (says.public || request.names_nobody())
            && headers.get("set-cookie").is_none();
        if !is_kept {
            return None;
        }
        let head = Self {
            varied_by: varied_by(&headers, request)?,
            headers,
            times,
        };
        (head.holds_for(&says) > 0 || head.has_a_validator()).then_some(head)
    }

    /// The head a host wrote down by its public fields.
    #[must_use]
    pub fn from_parts(headers: Headers, varied_by: Headers, times: AnswerTimes) -> Self {
        Self {
            headers,
            varied_by,
            times,
        }
    }

    /// Whether it answers `request`, whose headers may differ where the answer varies.
    #[must_use]
    pub fn answers(&self, request: &HttpRequest) -> bool {
        varied_by(&self.headers, request).is_some_and(|by| by == self.varied_by)
    }

    /// How it stands at `now` for a request that asks for `keep`.
    #[must_use]
    pub fn standing(&self, keep: Keep, now: u64) -> Standing {
        let says = Directives::of(&self.headers);
        let holds_for = if says.no_cache {
            0
        } else {
            self.holds_for(&says)
        };
        let age = self.age(now);
        if age.is_some_and(|age| age < holds_for) {
            return Standing::Fresh;
        }
        if says.no_cache || says.must_revalidate {
            return Standing::Refused;
        }
        let out_of_date_for = age.map(|age| age - holds_for);
        match keep {
            // How old it is, nobody knows where the clock went back.
            Keep::OldFirst
                if out_of_date_for.is_none_or(|time| time <= Keep::OLD_FOR_AT_MOST.as_secs()) =>
            {
                Standing::OldFirst
            }
            Keep::Never | Keep::ByTheServer | Keep::OldFirst => Standing::InReserve,
        }
    }

    /// Asks in `request` whether it still holds.
    pub fn ask_whether_it_holds(&self, request: &mut HttpRequest) {
        for (condition, validator) in [
            ("if-none-match", "etag"),
            ("if-modified-since", "last-modified"),
        ] {
            if let Some(validator) = self.headers.get(validator) {
                let name = HeaderName::try_new(condition).expect("BUG: a header's name is a token");
                request.headers.append(name, validator.clone());
                return;
            }
        }
    }

    /// It holds still, as a 304 with `headers` said to `request`. `None` where it is not to be
    /// kept any more.
    #[must_use]
    pub fn renewed(
        self,
        request: &HttpRequest,
        headers: &Headers,
        times: AnswerTimes,
    ) -> Option<Self> {
        let mut news = headers.clone();
        news.retain(|name| !OF_THE_BODY.contains(&name.as_str()));
        let mut kept = self.headers;
        // How old it was then says nothing of how old it is now.
        kept.retain(|name| {
            !matches!(name.as_str(), "age" | "date") && news.get(name.as_str()).is_none()
        });
        for (name, value) in news.iter() {
            kept.append(name.clone(), value.clone());
        }
        Self::admitted(request, kept, times)
    }

    fn has_a_validator(&self) -> bool {
        self.headers.get("etag").is_some() || self.headers.get("last-modified").is_some()
    }

    /// For how many seconds it holds from the time the server made it (RFC 9111 §4.2.1).
    fn holds_for(&self, says: &Directives) -> u64 {
        if let Some(max_age) = says.max_age {
            return max_age;
        }
        let made = self.time("date").unwrap_or(self.times.answered);
        if self.headers.get("expires").is_some() {
            // A time that is none is one in the past: servers write `0`.
            return (self.time("expires")).map_or(0, |until| until.saturating_sub(made));
        }
        self.time("last-modified").map_or(0, |changed| {
            (made.saturating_sub(changed) / 10).min(GUESSED)
        })
    }

    /// How long ago the server made it (RFC 9111 §4.2.3); `None` where the clock went back since.
    fn age(&self, now: u64) -> Option<u64> {
        let since = now.checked_sub(self.times.answered)?;
        let by_the_clock =
            (self.time("date")).map_or(0, |made| self.times.answered.saturating_sub(made));
        let on_the_way = self.times.answered.saturating_sub(self.times.asked);
        let as_told = text(&self.headers, "age").and_then(|age| age.trim().parse::<u64>().ok());
        let at_arrival = as_told.unwrap_or(0).saturating_add(on_the_way);
        Some(by_the_clock.max(at_arrival).saturating_add(since))
    }

    fn time(&self, name: &str) -> Option<u64> {
        seconds_of(text(&self.headers, name)?)
    }
}

fn text<'a>(headers: &'a Headers, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(HeaderValue::to_str)
}

/// What `request` has under each header an answer of `headers` varies by. `None` where that is not
/// to be written down, or anything may change it.
fn varied_by(headers: &Headers, request: &HttpRequest) -> Option<Headers> {
    let mut varied_by = Headers::new();
    for names in all(headers, "vary") {
        for name in names?
            .split(',')
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            let name = HeaderName::try_new(name).ok()?;
            match name.as_str() {
                "*" => return None,
                // The body arrives decoded, whatever was offered.
                "accept-encoding" => {}
                _ => {
                    for (own, value) in request.headers.iter().filter(|(own, _)| **own == name) {
                        if !is_of_nobody(own) {
                            return None;
                        }
                        varied_by.append(own.clone(), value.clone());
                    }
                }
            }
        }
    }
    Some(varied_by)
}

/// Every value under `name`; one that is no text is `None`.
fn all<'a>(headers: &'a Headers, name: &'a str) -> impl Iterator<Item = Option<&'a str>> {
    (headers.iter())
        .filter(move |(own, _)| own.as_str() == name)
        .map(|(_, value)| value.to_str())
}

/// What `cache-control` says to the cache of one application: `private` and `s-maxage` are for the
/// caches many share.
#[derive(Debug, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a word of the header, and they combine freely"
)]
struct Directives {
    no_store: bool,
    no_cache: bool,
    must_revalidate: bool,
    public: bool,
    max_age: Option<u64>,
}

impl Directives {
    fn of(headers: &Headers) -> Self {
        let mut says = Self::default();
        for line in all(headers, "cache-control") {
            // A word nobody can read may be any of them.
            let Some(line) = line else {
                says.no_store = true;
                continue;
            };
            for word in words(line) {
                let (name, value) = word.split_once('=').unwrap_or((word, ""));
                match name.trim().to_ascii_lowercase().as_str() {
                    "no-store" => says.no_store = true,
                    // With names of headers it speaks of those alone; the whole answer is asked for
                    // again then, which asks more than the server wants and never less.
                    "no-cache" => says.no_cache = true,
                    "must-revalidate" => says.must_revalidate = true,
                    "public" => says.public = true,
                    "max-age" => {
                        // Of two the shorter one; one that is no number holds for no time.
                        let told = seconds(value.trim().trim_matches('"'));
                        says.max_age = Some(says.max_age.map_or(told, |before| before.min(told)));
                    }
                    _ => {}
                }
            }
        }
        // Before HTTP/1.1.
        if headers.get("cache-control").is_none() {
            says.no_cache = text(headers, "pragma")
                .is_some_and(|word| word.trim().eq_ignore_ascii_case("no-cache"));
        }
        says
    }
}

/// `value` seconds: a number too large to hold is the largest (RFC 9111 §1.2.2).
fn seconds(value: &str) -> u64 {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return 0;
    }
    value.parse().unwrap_or(u64::MAX)
}

/// The words of a list: a comma inside quotes parts none.
fn words(line: &str) -> impl Iterator<Item = &str> {
    let mut is_quoted = false;
    line.split(move |character| {
        is_quoted ^= character == '"';
        character == ',' && !is_quoted
    })
}
