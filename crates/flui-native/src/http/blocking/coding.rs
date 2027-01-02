//! The codings a request offers, and who decodes the one the server chose.

use flui_platform::http::{HeaderName, HeaderValue, HttpRequest, Method};

const ACCEPT_ENCODING: &str = "accept-encoding";

/// Who decodes a stack's bodies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(
    dead_code,
    reason = "a host has one stack, which decodes or leaves it to the client"
)]
pub(crate) enum Decodes {
    /// The system, which offers its own codings.
    System,
    /// The client, from gzip.
    Client,
}

/// What a request offered, and so what becomes of the coding its answer names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CodingOffer {
    /// What the system decodes, before the client sees it.
    BySystem,
    /// Gzip, which the client decodes.
    Gzip,
    /// No coding: a body that has one is stored so, and arrives as it is.
    Nothing,
}

/// Has `request` offer what `decodes` can take back, in place of anything the
/// application named: it reads decoded bytes whatever the server sent.
///
/// A range and a `HEAD` are asked for uncoded: they count the bytes that are
/// sent, which for a coded body are not the document's.
pub(super) fn offer(request: &mut HttpRequest, decodes: Decodes) -> CodingOffer {
    request.headers.remove(ACCEPT_ENCODING);
    let uncoded = request.method == Method::Head || request.headers.get("range").is_some();
    let (named, coding_offer) = match decodes {
        // A system decodes what comes, asked for or not.
        Decodes::System if uncoded => ("identity", CodingOffer::BySystem),
        Decodes::System => return CodingOffer::BySystem,
        Decodes::Client if uncoded => ("identity", CodingOffer::Nothing),
        Decodes::Client => ("gzip", CodingOffer::Gzip),
    };
    request.headers.append(
        HeaderName::try_new(ACCEPT_ENCODING).expect("BUG: a header's name is a token"),
        HeaderValue::try_new(named).expect("BUG: a coding's name is a header value"),
    );
    coding_offer
}
