//! The host's own HTTP stacks behind `flui_platform::http::HttpClient`
//! (ADR-0280), under one set of rules (ADR-0498).
//!
//! The web sends through the page's `fetch` (`FetchClient`, wasm32), Android
//! through `HttpURLConnection` (`UrlConnectionClient`), Windows through
//! WinHTTP (`WinHttpClient`), macOS and iOS through `NSURLSession`
//! (`UrlSessionClient`) and the native hosts without a system stack (Linux
//! and the BSDs) through `ureq` (`UreqClient`). Each native client is there under the `http`
//! feature, the page's always.
//!
//! A native stack sends what it is given and answers what came: the redirects
//! followed, the codings offered and the requests a server is sent at once are
//! decided above it, in the `blocking` module. In a browser they are the
//! browser's.

#[cfg(any(
    all(system_http_host, target_os = "android"),
    all(test, not(target_arch = "wasm32"))
))]
mod android;
#[cfg(any(
    all(system_http_host, apple_host),
    all(test, not(target_arch = "wasm32"))
))]
mod apple;
#[cfg(any(system_http_host, ureq_host, all(test, not(target_arch = "wasm32"))))]
pub(crate) mod blocking;
#[cfg(any(target_arch = "wasm32", system_http_host, ureq_host, test))]
pub(crate) mod decoded;
#[cfg(any(
    target_arch = "wasm32",
    all(system_http_host, not(target_os = "android")),
    test
))]
mod header_text;
#[cfg(all(test, any(ureq_host, target_os = "windows", target_os = "macos")))]
mod host_client_tests;
#[cfg(ureq_host)]
mod ureq_stack;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(any(
    all(system_http_host, target_os = "windows"),
    all(test, not(target_arch = "wasm32"))
))]
mod winhttp;

#[cfg(any(system_http_host, ureq_host, all(test, not(target_arch = "wasm32"))))]
pub use blocking::KeptAnswers;

#[cfg(all(system_http_host, target_os = "android"))]
pub use android::UrlConnectionClient;
#[cfg(all(system_http_host, apple_host))]
pub use apple::UrlSessionClient;
#[cfg(ureq_host)]
pub use ureq_stack::UreqClient;
#[cfg(target_arch = "wasm32")]
pub use web::FetchClient;
#[cfg(all(system_http_host, target_os = "windows"))]
pub use winhttp::WinHttpClient;
