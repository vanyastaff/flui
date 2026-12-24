//! [`UrlSessionClient`]: HTTP through Apple's `NSURLSession`.
//!
//! Each request runs on a thread of the client (the `blocking` module's model)
//! and waits there for what the session's delegate hears on the session's own
//! serial queue: the response, the body's data and the end. The system stack
//! brings the user's proxy settings and the keychain's trust, the certificates
//! a user or a configuration profile installed included. The session is
//! ephemeral, with its cookies and its cache off, and answers a redirect rather
//! than follow it (ADR-0498).
//!
//! `session` is the client, its `NSURLSession` and the delegate; `transfer`
//! is what the delegate and a request's thread share, which is pure and runs
//! on every host. The body waits there in a buffer between the two: a buffer
//! at its limit suspends the task, so the network stops delivering, and the
//! reader draining it resumes it. Every `NSError` becomes an
//! [`HttpError`](flui_platform::http::HttpError) by its code in
//! `NSURLErrorDomain` (a TLS failure is `Tls`, a timeout `Timeout`, a failed
//! lookup or connection `Connect`, a response that does not parse
//! `Protocol`), and a connection lost after a byte of the response arrived is
//! `Protocol`, by how far the delegate heard the response get; a failure that
//! turns on this and comes before the task's metrics awaits them. The delegate's
//! methods are OS entries, each one call of `os_entry` (ADR-0151 §16), and a
//! step of one that panics ends its transfer with `Host`.

#[cfg(apple_host)]
mod session;
mod transfer;

#[cfg(apple_host)]
pub use session::UrlSessionClient;
