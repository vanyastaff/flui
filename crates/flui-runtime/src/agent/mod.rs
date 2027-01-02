//! The development agent's service (ADR-0288): the conversation a driver holds with the app,
//! written once for every transport.
//!
//! A [`Service`] owns what every connection shares: the windows the host handed it, the token a
//! driver presents, the [`Limits`], the app's introduction and the driver's seat. A [`Session`]
//! is one conversation, and it does no I/O: a transport hands it the bytes it read and the
//! current instant, writes the lines it [transmits](Session::transmit), and
//! [polls](Session::poll) it again when the waker it passed is woken or the
//! [deadline](Session::next_deadline) passes. A session never reads, writes, sleeps, spawns a
//! thread or reads a clock, so the same conversation runs over a socket's threads, a page's event
//! loop or a test's pump, and every limit below holds on each of them.
//!
//! The service is compiled in every build, with no feature. An app that never starts an agent
//! creates none: no thread, no socket, no allocation; one that installs no hook links none of it
//! (ADR-0402).
//!
//! # The conversation
//!
//! Protocol [`PROTOCOL_VERSION`](flui_protocol::version::PROTOCOL_VERSION) (ADR-0238):
//! newline-delimited JSON lines of at most [`MAX_LINE`](flui_protocol::framing::MAX_LINE) bytes.
//!
//! ```text
//! → {"hello":{"token":"…","protocol":"0.24","client":"flui-driver/0.1.0"}}
//! ← {"hello":{"protocol":"0.24","epoch":"3k7f2m9","app":{…},"capabilities":{…}}}
//! → {"id":7,"method":"element.locate","params":{…}}
//! ← {"id":7,"result":{…}}  |  {"id":7,"error":{"code":…,"message":…,"retry":…}}
//! → {"cancel":7}                            (request 7 is not waited for any more)
//! ← {"event":"window.frame","params":{…}}   (after events.subscribe)
//! ```
//!
//! A wrong token, a first line that is not a hello, or no hello within the handshake timeout
//! closes the conversation without a word; a hello in a protocol the app cannot serve is answered
//! `version` and closed. Requests run in order, one at a time, so an act followed by a read reads
//! the act's effect. A conversation holds at most [`Limits::queue`] requests, those answered and
//! not yet transmitted included, and one beyond that is answered `busy` at once.
//!
//! A request is withdrawn (ADR-0421 §4) when its window has not answered within the reply timeout,
//! and as long again as the window may hold the request (a wait's timeout); when a `cancel` line
//! names it, which is read ahead of the requests that wait; and when the conversation closes. The
//! first two answer `timeout`, once. A request its window had not taken never runs, and is retried
//! `soon`. Of those the window had taken, a call that repeats (`Method::repeats`: it changes nothing
//! of the app and passes or sets its hold) is retried `soon`, and any other answers the
//! `may_have_run` effect, so a start is not made twice and a stop's report is not lost. A withdrawn
//! request keeps its place among the [`Limits::queue`] until its call has left the window's inbox. A
//! `cancel` that names no request the conversation holds is passed over: it crossed the answer.
//!
//! The hello names the run of the app: the [epoch](flui_protocol::session::Epoch) the host drew as
//! it started. A request may carry the epoch of the hello its handles came
//! with (`"epoch":"3k7f2m9"`), and one that carries another run's is answered `stale` before its
//! method or parameters are looked at: a handle of that run would name whatever this one numbered
//! so (ADR-0421 §5).
//!
//! Events of the conversation's subscriptions are written between answers, a bounded number at a
//! time; a stream that is not read keeps its own events, and counts the ones it has no room for.
//! An `app.reloaded` event is the application's, not a window's ([`Service::code_reloaded`]): the
//! service keeps the latest in one bounded log, and a subscription that selects `app.reloaded`
//! with no window reads each one pushed after it was made, with an `events.gap` for those the log
//! let go before it read them.
//!
//! What the service traces carries the method, window and element ids, error codes and timings,
//! never a label, a value or a request line. Every trace is contained: a subscriber is user code.
//!
//! # The driver
//!
//! A hello names its role (ADR-0288 §8). One conversation drives the app at a time: a hello that
//! asks to drive, as one naming no role does, takes the driver's seat, and while another holds
//! it the hello is answered `not_driver`, retry `soon`, and closed. An observer
//! (`"role":"observer"`) reads, subscribes and annotates beside the driver: it may call a method
//! whose effect is `read_only` or `annotates`, and a call of any other effect is answered
//! `not_driver`; its hello lists only the methods it may call. An annotating method
//! (`overlay.show_build_status`, `overlay.set_debug_overlays`) changes only what the development tools draw over a window, and the window
//! serves it from that drawing alone, so an observer that calls one reaches nothing of the app.
//!
//! When the driver's conversation ends (its client closed it, broke it, or it was closed for a
//! fault of the client's), the seat is free for the next driver. A service given an
//! `on_driver_gone` obligation runs it instead, once and contained, unless the service stopped:
//! the app is ending, so a later driver's hello is answered `shutting_down`.

mod description;
mod dispatch;
mod payload;
mod process_events;
mod registry;
mod service;
mod session;

pub use self::service::{AcceptRefusal, Limits, Service, ServiceConfig};
pub use self::session::{Session, Status};

/// The protocol's name for `platform`, whose conventions a window follows; `None` for one the
/// protocol does not name yet. The agent answers `window.placement` with it, and a client holds
/// that answer against the platform it expects.
#[must_use]
pub fn wire_platform(
    platform: flui_platform::TargetPlatform,
) -> Option<flui_protocol::session::Platform> {
    use flui_platform::TargetPlatform;
    use flui_protocol::session::Platform;
    Some(match platform {
        TargetPlatform::Android => Platform::Android,
        TargetPlatform::iOS => Platform::Ios,
        TargetPlatform::Linux => Platform::Linux,
        TargetPlatform::MacOS => Platform::Macos,
        TargetPlatform::Windows => Platform::Windows,
        TargetPlatform::Fuchsia => Platform::Fuchsia,
        TargetPlatform::Unknown => Platform::Neutral,
        _ => return None,
    })
}

/// Emits what `event` traces, contained: a subscriber is user code, and one that panics must not
/// take down the transport the conversation runs on, nor the work it accepted.
fn trace(event: impl FnOnce()) {
    drop(flui_foundation::panic::catch(event));
}
