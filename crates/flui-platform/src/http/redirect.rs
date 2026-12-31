//! What a redirect makes of a request: the rules a browser follows, and one
//! more it leaves to the server it reaches.

use super::{
    HeaderName, HeaderValue, Headers, HttpError, HttpRequest, Keep, Method, RequestBody,
    StatusCode, kept,
};

/// Whether the header `name` still goes with a request whose redirect left its
/// origin.
///
/// The application wrote its headers for the server it named: a key or a token
/// in any other one, under whatever name, is not the next server's to read. So
/// only those go that HTTP gives a meaning which holds no secret, each by its
/// name: what is asked for, under which conditions, and what the body is. A
/// browser drops `Authorization` alone and asks the next server whether it
/// takes the rest; outside a browser nobody asks.
fn goes_to_another_origin(name: &HeaderName) -> bool {
    const GOES: [&str; 19] = [
        "accept",
        "accept-language",
        "cache-control",
        "content-digest",
        "content-disposition",
        "content-encoding",
        "content-language",
        "content-location",
        "content-md5",
        "content-range",
        "content-type",
        "if-match",
        "if-modified-since",
        "if-none-match",
        "if-range",
        "if-unmodified-since",
        "pragma",
        "range",
        "user-agent",
    ];
    GOES.contains(&name.as_str())
}

/// Whether the header `name` describes a body, and goes when the body does.
fn describes_the_body(name: &HeaderName) -> bool {
    name.as_str().starts_with("content-")
}

impl HttpRequest {
    /// The most redirects a request follows, as the Fetch standard has it.
    pub const MAX_REDIRECTS: u8 = 20;

    /// Follow the redirect that `status` and `headers` answered, if they are
    /// one: this request becomes the next to send, and `true` says to send it.
    /// `false` is an answer for the caller.
    ///
    /// A client whose network stack leaves redirects to it asks as each head
    /// arrives, so every host follows them alike:
    ///
    /// - 301, 302, 303, 307 and 308 with a `Location` are followed, at most
    ///   [`MAX_REDIRECTS`](Self::MAX_REDIRECTS) of them, and never from
    ///   `https` to `http`;
    /// - a 303, and a 301 or 302 that answers a `POST`, is followed with a
    ///   `GET` and no body; the others repeat the method and the body;
    /// - a redirect to another origin takes only the headers that say what is
    ///   asked for, on which conditions, and what the body is, so a key or a
    ///   token stays with the server the application wrote it for.
    ///
    /// # Errors
    ///
    /// [`HttpError::Protocol`] for a redirect that is not followed: one too
    /// many, one to plain `http`, or one to no address.
    pub fn follow(&mut self, status: StatusCode, headers: &Headers) -> Result<bool, HttpError> {
        let code = status.as_u16();
        if !matches!(code, 301 | 302 | 303 | 307 | 308) {
            return Ok(false);
        }
        let Some(location) = headers.get("location") else {
            return Ok(false);
        };
        let refused = |detail: String| Err(HttpError::Protocol { detail });
        if self.redirects == Self::MAX_REDIRECTS {
            return refused(format!("more than {} redirects", Self::MAX_REDIRECTS));
        }
        let Some(next) = HeaderValue::to_str(location).map(|to| self.url.join(to)) else {
            return refused("a redirect to an address that is not text".to_owned());
        };
        let next = match next {
            Ok(next) => next,
            Err(error) => return refused(format!("a redirect to no address: {error}")),
        };
        if self.url.is_secure() && !next.is_secure() {
            return refused("a redirect from https to http".to_owned());
        }

        let fetched_anew = match code {
            303 => !matches!(self.method, Method::Get | Method::Head),
            301 | 302 => self.method == Method::Post,
            _ => false,
        };
        if fetched_anew {
            self.method = Method::Get;
            self.body = RequestBody::default();
            self.headers.retain(|name| !describes_the_body(name));
            // What it finds there answers to what it changed.
            self.keep = Keep::Never;
        }
        if next.origin() != self.url.origin() {
            self.left_a_header_behind |= (self.headers.iter())
                .any(|(name, _)| !goes_to_another_origin(name) && !kept::is_of_nobody(name));
            self.headers.retain(goes_to_another_origin);
        }
        self.url = next;
        self.redirects += 1;
        Ok(true)
    }
}
