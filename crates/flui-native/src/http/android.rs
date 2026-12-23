//! [`UrlConnectionClient`]: HTTP through Android's `HttpURLConnection`.
//!
//! Each request runs on a thread of the client (the `blocking` module's model), attached
//! to the VM for its life; only system classes are called, so no class of
//! this library's dex is needed and nothing calls back into Rust. The system
//! stack brings the device's proxy settings and its trust store, the
//! certificates a user or a device policy installed included.
//!
//! `stack` is the client and its connections; `wire` is what the system's
//! strings and exceptions mean, which is pure and runs on every host. Every JNI
//! failure becomes an [`HttpError`](flui_platform::http::HttpError): a Java
//! exception by its class, and a failure of the bridge itself `Host`. Nothing
//! panics on the request's thread.

#[cfg(target_os = "android")]
mod stack;
mod wire;

#[cfg(target_os = "android")]
pub use stack::UrlConnectionClient;
