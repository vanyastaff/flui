//! The client, its `NSURLSession`, and the delegate that hands each task's
//! response, data and end to the task's [`Transfer`].

// This module subclasses `NSObject` and hands the subclass to the session,
// which has no safe wrapper: the workspace lint `unsafe_code = "warn"` is
// opted out here, at the module boundary, rather than for the whole crate (see
// `lib.rs`).
#![expect(
    unsafe_code,
    reason = "subclassing `NSObject` and handing the subclass to the session has no safe wrapper"
)]

use flui_foundation::sync::{CrossThreadMutex, CrossThreadMutexGuard};
use rustc_hash::FxHashMap;
use std::sync::Arc;

use flui_platform::http::{
    Headers, HttpAuthority, HttpClient, HttpError, HttpFuture, HttpRequest, HttpResponse,
    StatusCode,
};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_foundation::{
    NSData, NSError, NSHTTPURLResponse, NSMutableURLRequest, NSObject, NSObjectProtocol, NSString,
    NSURL, NSURLRequest, NSURLResponse, NSURLSession, NSURLSessionConfiguration,
    NSURLSessionDataDelegate, NSURLSessionDataTask, NSURLSessionDelegate,
    NSURLSessionResponseDisposition, NSURLSessionTask, NSURLSessionTaskDelegate,
    NSURLSessionTaskMetrics,
};

use super::transfer::{Disposition, ResponseStage, Transfer, TransferMetrics};
use crate::http::blocking::coding::Decodes;
use crate::http::blocking::{Abort, BlockingClient, Connection, Head, KeptAnswers, Stack, Upload};
use crate::http::header_text;
use crate::owner::panic_boundary::{AfterPanic, ContainedIvars, os_entry};

/// The most seconds a request may wait for its next bytes by the session's own
/// clock, a week: the client counts the server's silence, and it is
/// `NSURLSession`'s own bound on a whole transfer.
const SYSTEM_TIMEOUT_SECS: f64 = 604_800.0;

/// The connections one HTTP/1.1 server is opened, as a browser opens them.
const CONNECTIONS: isize = 6;

/// The most response headers a head may carry.
const MAX_HEADERS: usize = 1024;

/// An HTTP client over Apple's `NSURLSession` (ADR-0280).
///
/// Each request runs on one of the client's threads and answers through shared state,
/// so the future [`send`](HttpClient::send) returns, and the response's body,
/// are polled on any thread with no runtime of the caller's. The body is read
/// only as fast as it is read: the task is suspended while the reader holds
/// what arrived. Dropping the request or its body cancels its task, and the
/// request's deadline cancels it with [`HttpError::Timeout`]. Requests of one
/// client share one session and its connections.
pub struct UrlSessionClient(BlockingClient<Session>);

impl UrlSessionClient {
    /// A client over an ephemeral `NSURLSession` of its own.
    #[must_use]
    pub fn new() -> Self {
        Self(BlockingClient::new(Session::new(), None))
    }

    /// The same, which keeps the answers a request asks to keep in `kept`
    /// ([`HttpRequest::keep`]).
    #[must_use]
    pub fn keeping(kept: Arc<KeptAnswers>) -> Self {
        Self(BlockingClient::new(Session::new(), Some(kept)))
    }
}

impl Default for UrlSessionClient {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for UrlSessionClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UrlSessionClient").finish_non_exhaustive()
    }
}

impl HttpClient for UrlSessionClient {
    fn authority(&self) -> HttpAuthority {
        self.0.authority()
    }

    fn send(&self, request: HttpRequest) -> HttpFuture<HttpResponse> {
        self.0.send(request)
    }

    fn forget_kept(&self) -> HttpFuture<()> {
        self.0.forget_kept()
    }
}

/// The client's session and the delegate that routes each task's events.
struct Session {
    session: Retained<NSURLSession>,
    delegate: Retained<SessionDelegate>,
}

impl Session {
    fn new() -> Self {
        let configuration = NSURLSessionConfiguration::ephemeralSessionConfiguration();
        configuration.setTimeoutIntervalForRequest(SYSTEM_TIMEOUT_SECS);
        configuration.setHTTPMaximumConnectionsPerHost(CONNECTIONS);
        // The client keeps no cookie, and what it keeps of the answers is its own to keep, by one set
        // of rules on every host (ADR-0612).
        configuration.setHTTPCookieStorage(None);
        configuration.setHTTPShouldSetCookies(false);
        configuration.setURLCache(None);
        let delegate = SessionDelegate::new();
        // SAFETY: the delegate's class implements the protocol's methods with
        // their declared signatures; a `None` queue makes the session a
        // serial queue of its own for them.
        let session = unsafe {
            NSURLSession::sessionWithConfiguration_delegate_delegateQueue(
                &configuration,
                Some(ProtocolObject::from_ref(&*delegate)),
                None,
            )
        };
        Self { session, delegate }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // The session holds its delegate until it is invalidated. The last
        // request's thread has left, so no task is left to cancel.
        self.session.invalidateAndCancel();
    }
}

impl Stack for Session {
    const DECODES: Decodes = Decodes::System;

    fn open(&self, request: &HttpRequest) -> Result<Box<dyn Connection>, HttpError> {
        let url =
            NSURL::URLWithString(&NSString::from_str(request.url.as_str())).ok_or_else(|| {
                HttpError::Host {
                    detail: format!("NSURL reads no address in {:?}", request.url),
                }
            })?;
        let native = NSMutableURLRequest::requestWithURL(&url);
        native.setHTTPMethod(&NSString::from_str(request.method.as_str()));
        native.setTimeoutInterval(SYSTEM_TIMEOUT_SECS);
        for (name, value) in request.headers.iter() {
            native.addValue_forHTTPHeaderField(
                &NSString::from_str(&header_text::of_value(value)),
                &NSString::from_str(name.as_str()),
            );
        }
        if !request.body.is_empty() {
            native.setHTTPBody(Some(&NSData::with_bytes(request.body.as_bytes())));
        }
        let task = self.session.dataTaskWithRequest(&native);
        let transfer = Arc::new(Transfer::default());
        let id = task.taskIdentifier();
        self.delegate
            .ivars()
            .lock()
            .insert(id, Arc::clone(&transfer));
        Ok(Box::new(SessionConnection {
            task,
            id,
            transfer,
            delegate: self.delegate.clone(),
        }))
    }
}

/// One request's task, used from the request's thread.
struct SessionConnection {
    task: Retained<NSURLSessionDataTask>,
    id: usize,
    transfer: Arc<Transfer>,
    delegate: Retained<SessionDelegate>,
}

impl Connection for SessionConnection {
    fn aborter(&self) -> Arc<dyn Abort> {
        Arc::new(Cancel {
            task: self.task.clone(),
            transfer: Arc::clone(&self.transfer),
        })
    }

    fn send(&mut self, upload: &dyn Fn(Upload)) -> Result<Head, HttpError> {
        self.task.resume();
        self.transfer.await_head(upload)
    }

    fn read(&mut self) -> Result<Option<Vec<u8>>, HttpError> {
        self.transfer.await_chunk(|| self.task.resume())
    }

    fn multiplexes(&self) -> bool {
        self.transfer.is_multiplexed()
    }
}

impl Drop for SessionConnection {
    fn drop(&mut self) {
        // Harmless on a completed task; a running one stops delivering.
        self.task.cancel();
        self.delegate.ivars().lock().remove(&self.id);
    }
}

/// Cancels a task from any thread, and wakes its request's thread at once
/// rather than when the delegate hears of it.
struct Cancel {
    task: Retained<NSURLSessionDataTask>,
    transfer: Arc<Transfer>,
}

impl Abort for Cancel {
    fn abort(&self) {
        self.transfer.end(Err(HttpError::Cancelled));
        self.task.cancel();
    }
}

/// The tasks a session's delegate routes events to, by task identifier.
#[derive(Default)]
struct Tasks(CrossThreadMutex<FxHashMap<usize, Arc<Transfer>>>);

impl Tasks {
    fn lock(&self) -> CrossThreadMutexGuard<'_, FxHashMap<usize, Arc<Transfer>>> {
        self.0.lock()
    }

    fn get(&self, task: &NSURLSessionTask) -> Option<Arc<Transfer>> {
        self.lock().get(&task.taskIdentifier()).cloned()
    }
}

define_class!(
    // SAFETY: NSObject has no additional subclass invariants; the ivars are
    // Rust-owned and `Sync`, so the class may be used from the session's
    // queue and the request threads alike.
    #[unsafe(super = NSObject)]
    #[ivars = ContainedIvars<Tasks>]
    /// A session's delegate: hands each task's response, data and end to
    /// the request thread waiting for it.
    struct SessionDelegate;

    // SAFETY: NSObjectProtocol has no additional requirements.
    unsafe impl NSObjectProtocol for SessionDelegate {}

    // SAFETY: no method of the protocol is implemented.
    unsafe impl NSURLSessionDelegate for SessionDelegate {}

    // SAFETY: the methods match the protocol's declarations.
    unsafe impl NSURLSessionTaskDelegate for SessionDelegate {
        /// A redirect is answered as it came, not followed:
        /// [`HttpRequest::follow`] decides, alike on every host.
        #[unsafe(method(URLSession:task:willPerformHTTPRedirection:newRequest:completionHandler:))]
        fn will_redirect(
            &self,
            _session: &NSURLSession,
            _task: &NSURLSessionTask,
            _response: &NSHTTPURLResponse,
            _request: &NSURLRequest,
            completion_handler: &block2::DynBlock<dyn Fn(*mut NSURLRequest)>,
        ) {
            os_entry(
                "URLSession:task:willPerformHTTPRedirection:newRequest:completionHandler:",
                (),
                AfterPanic::Answer(|()| ()),
                || completion_handler.call((std::ptr::null_mut(),)),
            );
        }

        #[unsafe(method(URLSession:task:didSendBodyData:totalBytesSent:totalBytesExpectedToSend:))]
        fn did_send_body(
            &self,
            _session: &NSURLSession,
            task: &NSURLSessionTask,
            _sent: i64,
            total_sent: i64,
            expected: i64,
        ) {
            os_entry(
                "URLSession:task:didSendBodyData:totalBytesSent:totalBytesExpectedToSend:",
                (),
                AfterPanic::Answer(|()| ()),
                || {
                    if let Some(transfer) = self.ivars().get(task) {
                        transfer.uploaded(total_sent, expected);
                    }
                },
            );
        }

        /// Came before the task's end in every run seen (macOS 27); Apple
        /// documents no order, and what it tells after the end is too late
        /// for how the end is read ([`ResponseStage`]).
        #[unsafe(method(URLSession:task:didFinishCollectingMetrics:))]
        fn did_collect_metrics(
            &self,
            _session: &NSURLSession,
            task: &NSURLSessionTask,
            metrics: &NSURLSessionTaskMetrics,
        ) {
            os_entry(
                "URLSession:task:didFinishCollectingMetrics:",
                (),
                AfterPanic::Answer(|()| ()),
                || {
                    if let Some(transfer) = self.ivars().get(task) {
                        transfer.measured(|| measured(metrics));
                    }
                },
            );
        }

        #[unsafe(method(URLSession:task:didCompleteWithError:))]
        fn did_complete(
            &self,
            _session: &NSURLSession,
            task: &NSURLSessionTask,
            error: Option<&NSError>,
        ) {
            os_entry(
                "URLSession:task:didCompleteWithError:",
                (),
                AfterPanic::Answer(|()| ()),
                || {
                    let Some(transfer) = self.ivars().get(task) else {
                        return;
                    };
                    transfer.completed(|reached| error.map(|error| failure(error, reached)));
                },
            );
        }
    }

    // SAFETY: the methods match the protocol's declarations.
    unsafe impl NSURLSessionDataDelegate for SessionDelegate {
        #[unsafe(method(URLSession:dataTask:didReceiveResponse:completionHandler:))]
        fn did_receive_response(
            &self,
            _session: &NSURLSession,
            task: &NSURLSessionDataTask,
            response: &NSURLResponse,
            completion_handler: &block2::DynBlock<dyn Fn(NSURLSessionResponseDisposition)>,
        ) {
            // The system's block is called once, with no lock held: with the
            // disposition, or after a panic before it, with a cancel.
            os_entry(
                "URLSession:dataTask:didReceiveResponse:completionHandler:",
                completion_handler,
                AfterPanic::Answer(|handler| {
                    handler.call((NSURLSessionResponseDisposition::Cancel,));
                }),
                || {
                    let disposition = self.ivars().get(task).map_or(
                        NSURLSessionResponseDisposition::Cancel,
                        |transfer| match transfer.responded(|| head(response)) {
                            Disposition::Allow => NSURLSessionResponseDisposition::Allow,
                            Disposition::Cancel => NSURLSessionResponseDisposition::Cancel,
                        },
                    );
                    completion_handler.call((disposition,));
                },
            );
        }

        #[unsafe(method(URLSession:dataTask:didReceiveData:))]
        fn did_receive_data(
            &self,
            _session: &NSURLSession,
            task: &NSURLSessionDataTask,
            data: &NSData,
        ) {
            os_entry(
                "URLSession:dataTask:didReceiveData:",
                (),
                AfterPanic::Answer(|()| ()),
                || {
                    let Some(transfer) = self.ivars().get(task) else {
                        return;
                    };
                    let disposition = transfer.received(|| data.to_vec(), || task.suspend());
                    if disposition == Disposition::Cancel {
                        // The body lost bytes and its transfer has ended.
                        task.cancel();
                    }
                },
            );
        }
    }
);

impl SessionDelegate {
    fn new() -> Retained<Self> {
        let this = Self::alloc().set_ivars(ContainedIvars::new(Tasks::default()));
        // SAFETY: NSObject's `init` on a freshly allocated instance.
        unsafe { msg_send![super(this), init] }
    }
}

/// The head of `response`, or why the contract refuses it.
fn head(response: &NSURLResponse) -> Result<Head, HttpError> {
    let Some(response) = response.downcast_ref::<NSHTTPURLResponse>() else {
        return Err(protocol("the response is not HTTP"));
    };
    let status = u16::try_from(response.statusCode())
        .map_err(|_| protocol(format!("status code {}", response.statusCode())))
        .and_then(StatusCode::try_new)?;
    let fields = response.allHeaderFields();
    let keys = fields.allKeys();
    if keys.len() > MAX_HEADERS {
        return Err(protocol(format!("more than {MAX_HEADERS} headers")));
    }
    let mut headers = Headers::new();
    for key in &keys {
        let (Some(name), Some(value)) = (
            key.downcast_ref::<NSString>(),
            fields
                .objectForKey(&key)
                .and_then(|value| value.downcast::<NSString>().ok()),
        ) else {
            return Err(protocol("a header is not a string"));
        };
        header_text::append(&mut headers, &name.to_string(), &value.to_string())?;
    }
    Ok(Head { status, headers })
}

/// What the last exchange `metrics` tell of says: whether it ran over HTTP/2
/// or HTTP/3, whose connections carry many, and whether any byte of its
/// response arrived.
fn measured(metrics: &NSURLSessionTaskMetrics) -> TransferMetrics {
    let Some(last) = metrics.transactionMetrics().lastObject() else {
        return TransferMetrics::default();
    };
    let multiplexed = last.networkProtocolName().is_some_and(|name| {
        let name = name.to_string();
        name.starts_with("h2") || name.starts_with("h3")
    });
    // `responseStartDate` is when the response's first byte arrived, and
    // comes with the metrics themselves (macOS 10.12, iOS 10).
    // `countOfResponseHeaderBytesReceived` would tell the same only from
    // macOS 10.15, and FLUI runs on x86_64 macOS from 10.13
    // (`version::floor`), where reading it raises an exception no Rust code
    // catches.
    let reached = if last.responseStartDate().is_some() {
        ResponseStage::Response
    } else {
        ResponseStage::Nothing
    };
    TransferMetrics {
        multiplexed,
        reached,
    }
}

/// The [`HttpError`] an `NSError` stands for, for a task that got as far as
/// `reached`: by its code in `NSURLErrorDomain`, else a failed connection.
fn failure(error: &NSError, reached: ResponseStage) -> HttpError {
    let detail = error.localizedDescription().to_string();
    if error.domain().to_string() != "NSURLErrorDomain" {
        return HttpError::Connect { detail };
    }
    match error.code() {
        // NSURLErrorTimedOut
        -1001 => HttpError::Timeout,
        // NSURLErrorCancelled: only this client cancels its tasks.
        -999 => HttpError::Cancelled,
        // The server's response is bad, its body does not decode, or it does
        // not parse.
        -1011 | -1017..=-1015 => HttpError::Protocol { detail },
        // NSURLErrorNetworkConnectionLost once a byte of the response
        // arrived: the connection ended inside the response, which the
        // contract calls a broken response.
        -1005 if reached == ResponseStage::Response => HttpError::Protocol { detail },
        // The secure connection failed, a server certificate is bad,
        // untrusted, expired or not yet valid, or a client certificate was
        // refused or required.
        -1206..=-1200 => HttpError::Tls { detail },
        // Cannot find or connect to the host, the connection was lost before
        // an answer, no network, DNS, roaming or data not allowed, and what
        // names nothing more.
        _ => HttpError::Connect { detail },
    }
}

fn protocol(error: impl std::fmt::Display) -> HttpError {
    HttpError::Protocol {
        detail: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use flui_platform::http::HttpError;
    use objc2_foundation::{NSError, NSString};

    use super::{ResponseStage, failure};

    fn url_error(code: isize) -> objc2::rc::Retained<NSError> {
        NSError::new(code, &NSString::from_str("NSURLErrorDomain"))
    }

    /// `NSURLErrorNetworkConnectionLost` is a broken response once a byte of
    /// the response arrived, and a failed connection before it.
    #[test]
    fn a_connection_lost_inside_the_response_breaks_it() {
        let lost = url_error(-1005);
        assert!(matches!(
            failure(&lost, ResponseStage::Response),
            HttpError::Protocol { .. }
        ));
        assert!(matches!(
            failure(&lost, ResponseStage::Nothing),
            HttpError::Connect { .. }
        ));
        // The network going away mid-response (NSURLErrorNotConnectedToInternet)
        // stays a failed connection: only a connection that ended is read by
        // how far the response got.
        assert!(matches!(
            failure(&url_error(-1009), ResponseStage::Response),
            HttpError::Connect { .. }
        ));
    }
}
