//! The client over `HttpURLConnection`, reached through JNI.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use flui_platform::http::{
    Headers, HttpAuthority, HttpClient, HttpError, HttpFuture, HttpRequest, HttpResponse,
    RequestBody, StatusCode,
};
use jni::objects::{JByteArray, JObject};
use jni::refs::Global;
use jni::{Env, JavaVM};

use super::wire;
use crate::android_sdk::java::io::{Closeable, InputStream, OutputStream};
use crate::android_sdk::java::net::{HttpURLConnection, URL, URLConnection};
use crate::http::blocking::coding::Decodes;
use crate::http::blocking::{Abort, BlockingClient, Connection, Head, KeptAnswers, Stack, Upload};

/// The size of each body read, and of each piece of a request's body.
const BUFFER: usize = 16 * 1024;

/// The most response headers a head may carry.
const MAX_HEADERS: i32 = 1024;

/// An HTTP client over Android's `HttpURLConnection` (ADR-0280).
///
/// Each request runs on one of the client's threads and answers through shared
/// state, so the future [`send`](HttpClient::send) returns, and the response's
/// body, are polled on any thread with no runtime of the caller's. The body is read
/// a chunk at a time, only as fast as it is read. Dropping the request or its
/// body disconnects it, and the request's deadline disconnects it with
/// [`HttpError::Timeout`].
pub struct UrlConnectionClient(BlockingClient<UrlConnections>);

impl UrlConnectionClient {
    /// A client over the system's `HttpURLConnection`.
    #[must_use]
    pub fn new() -> Self {
        Self(BlockingClient::new(UrlConnections, None))
    }

    /// The same, which keeps the answers a request asks to keep in `kept`
    /// ([`HttpRequest::keep`]).
    #[must_use]
    pub fn keeping(kept: Arc<KeptAnswers>) -> Self {
        Self(BlockingClient::new(UrlConnections, Some(kept)))
    }
}

impl Default for UrlConnectionClient {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for UrlConnectionClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UrlConnectionClient")
            .finish_non_exhaustive()
    }
}

impl HttpClient for UrlConnectionClient {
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

/// The [`HttpError`] a JNI failure in an exchange stands for.
fn failure(error: jni::errors::Error) -> HttpError {
    let jni::errors::Error::CaughtJavaException { name, msg, .. } = error else {
        return refused(error);
    };
    wire::failure(&name, format!("{name}: {msg}"))
}

/// The [`HttpError`] a JNI failure before the request went out stands for.
fn refused(error: jni::errors::Error) -> HttpError {
    HttpError::Host {
        detail: match error {
            jni::errors::Error::CaughtJavaException { name, msg, .. } => format!("{name}: {msg}"),
            error => format!("JNI: {error}"),
        },
    }
}

/// The VM this process runs, once the Android host started.
fn vm() -> Result<JavaVM, HttpError> {
    JavaVM::singleton().map_err(|error| HttpError::Host {
        detail: format!("no Java VM: {error}"),
    })
}

/// The system's `HttpURLConnection`.
struct UrlConnections;

impl Stack for UrlConnections {
    // The system decodes gzip only where the application offers no coding.
    const DECODES: Decodes = Decodes::Client;

    fn open(&self, request: &HttpRequest) -> Result<Box<dyn Connection>, HttpError> {
        let headers = wire::request_headers(&request.headers)?;
        let vm = vm()?;
        let connection = vm
            .attach_current_thread(|env| open(env, request, &headers))
            .map_err(refused)?;
        Ok(Box::new(UrlConnection {
            disconnect: Arc::new(Disconnect {
                vm: vm.clone(),
                connection,
                asked: AtomicBool::new(false),
            }),
            vm,
            body: request.body.clone(),
            stream: None,
            buffer: None,
            drained: false,
        }))
    }
}

/// `new URL(url).openConnection()`, set up for `request` and its `headers` but
/// not connected.
fn open(
    env: &mut Env<'_>,
    request: &HttpRequest,
    headers: &[(&str, &str)],
) -> jni::errors::Result<Global<JObject<'static>>> {
    let url = env.new_string(request.url.as_str())?;
    let url = URL::new(env, &url)?;
    let connection = url.open_connection(env)?;
    let method = env.new_string(request.method.as_str())?;
    let http = env.as_cast::<HttpURLConnection<'_>>(&connection)?;
    http.set_request_method(env, &method)?;
    // `HttpRequest::follow` decides, alike on every host.
    http.set_instance_follow_redirects(env, false)?;
    connection.set_use_caches(env, false)?;
    // The client counts the server's silence and disconnects. These two end
    // what a disconnect does not reach, one the system forgot among them: it
    // would keep the thread of a request that is gone. 0 is no limit.
    let limit = i32::try_from(request.idle_limit.as_millis()).map_or(0, |limit| limit.max(1));
    connection.set_connect_timeout(env, limit)?;
    connection.set_read_timeout(env, limit)?;
    for (name, value) in headers {
        let name = env.new_string(name)?;
        let value = env.new_string(value)?;
        connection.add_request_property(env, &name, &value)?;
    }
    env.new_global_ref(AsRef::<JObject<'_>>::as_ref(&connection))
}

/// One request's `HttpURLConnection`, used from the request's thread.
struct UrlConnection {
    vm: JavaVM,
    /// Holds the connection itself.
    disconnect: Arc<Disconnect>,
    body: RequestBody,
    /// The body's stream once the head arrived, unless the response has none.
    stream: Option<Global<JObject<'static>>>,
    /// The array each read lands in.
    buffer: Option<Global<JByteArray<'static>>>,
    /// The body was read to its end: the connection may go back to the
    /// system's pool.
    drained: bool,
}

impl Connection for UrlConnection {
    fn aborter(&self) -> Arc<dyn Abort> {
        self.disconnect.clone()
    }

    fn send(&mut self, upload: &dyn Fn(Upload)) -> Result<Head, HttpError> {
        let disconnect = &*self.disconnect;
        let body = self.body.as_bytes();
        let send_reply = self
            .vm
            .attach_current_thread(|env| send(env, disconnect, body, upload))
            .map_err(failure)?;
        let Some(SendReply { head, stream }) = send_reply else {
            return Err(HttpError::Cancelled);
        };
        self.stream = stream;
        head
    }

    fn read(&mut self) -> Result<Option<Vec<u8>>, HttpError> {
        let Some(stream) = &self.stream else {
            self.drained = true;
            return Ok(None);
        };
        let buffer = &mut self.buffer;
        let read = self
            .vm
            .attach_current_thread(|env| -> jni::errors::Result<Option<Vec<u8>>> {
                if buffer.is_none() {
                    let array = env.new_byte_array(BUFFER)?;
                    *buffer = Some(env.new_global_ref(&array)?);
                }
                let array = buffer.as_ref().expect("BUG: the read buffer was just made");
                let read = env
                    .as_cast::<InputStream<'_>>(stream.as_ref())?
                    .read(env, array)?;
                // `-1` at the end; never more than the array holds.
                let Ok(read) = usize::try_from(read) else {
                    return Ok(None);
                };
                let mut chunk = vec![0_i8; read.min(BUFFER)];
                array.get_region(env, 0, &mut chunk)?;
                Ok(Some(chunk.into_iter().map(i8::cast_unsigned).collect()))
            })
            .map_err(failure);
        self.drained = matches!(read, Ok(None));
        read
    }

    /// The system sends `HttpURLConnection`'s requests over HTTP/1.1.
    fn multiplexes(&self) -> bool {
        false
    }
}

impl Drop for UrlConnection {
    fn drop(&mut self) {
        // A body read to its end is closed, which hands a keep-alive socket
        // back to the system's pool; anything else lets the socket go.
        if self.drained {
            let Some(stream) = &self.stream else {
                return;
            };
            let closed = self.vm.attach_current_thread(|env| {
                env.as_cast::<Closeable<'_>>(stream.as_ref())?.close(env)
            });
            if closed.is_ok() {
                return;
            }
        }
        self.disconnect.abort();
    }
}

/// What sending a request answered: its head, or the status and headers the
/// contract refuses, and the body's stream unless the response has none.
struct SendReply {
    head: Result<Head, HttpError>,
    stream: Option<Global<JObject<'static>>>,
}

/// Sends the request on `disconnect`'s connection and reads its head: the
/// head, or a status and headers the contract refuses, and the body's stream.
/// `None` when the request was aborted before the connection was there.
fn send(
    env: &mut Env<'_>,
    disconnect: &Disconnect,
    body: &[u8],
    upload: &dyn Fn(Upload),
) -> jni::errors::Result<Option<SendReply>> {
    let http =
        env.as_cast::<HttpURLConnection<'_>>(AsRef::<JObject<'_>>::as_ref(&disconnect.connection))?;
    let url_connection: &URLConnection<'_> = AsRef::<URLConnection<'_>>::as_ref(&*http);
    if !body.is_empty() {
        url_connection.set_do_output(env, true)?;
        let length = i64::try_from(body.len()).unwrap_or(i64::MAX);
        http.set_fixed_length_streaming_mode(env, length)?;
    }
    // The system forgets a disconnect that comes before it starts to connect;
    // one that comes later ends the connect, but for the lookup of the name.
    if disconnect.asked.load(Ordering::SeqCst) {
        return Ok(None);
    }
    url_connection.connect(env)?;
    if disconnect.asked.load(Ordering::SeqCst) {
        http.disconnect(env)?;
        return Ok(None);
    }
    if !body.is_empty() {
        upload(Upload::Started);
        let output = url_connection.get_output_stream(env)?;
        write(env, &output, body)?;
        AsRef::<Closeable<'_>>::as_ref(&output).close(env)?;
        upload(Upload::Finished);
    }
    let code = http.get_response_code(env)?;
    let headers = read_headers(env, url_connection)?;
    // A 4xx or 5xx body is the error stream; either may be null.
    let stream = if code >= 400 {
        http.get_error_stream(env)?
    } else {
        url_connection.get_input_stream(env)?
    };
    let stream = if stream.is_null() {
        None
    } else {
        Some(env.new_global_ref(AsRef::<JObject<'_>>::as_ref(&stream))?)
    };
    let head = u16::try_from(code)
        .map_err(|_| HttpError::Protocol {
            detail: format!("status code {code}"),
        })
        .and_then(StatusCode::try_new)
        .and_then(|status| {
            Ok(Head {
                status,
                headers: headers?,
            })
        });
    Ok(Some(SendReply { head, stream }))
}

/// Writes `body` to `output` a piece at a time, through one array: a second
/// copy of a large body is never whole in the VM's heap.
fn write(env: &mut Env<'_>, output: &OutputStream<'_>, body: &[u8]) -> jni::errors::Result<()> {
    let (pieces, last) = body.as_chunks::<BUFFER>();
    if !pieces.is_empty() {
        let array = env.new_byte_array(BUFFER)?;
        for piece in pieces {
            array.set_region(env, 0, &piece.map(u8::cast_signed))?;
            output.write(env, &array)?;
        }
    }
    if !last.is_empty() {
        let last = env.byte_array_from_slice(last)?;
        output.write(env, &last)?;
    }
    Ok(())
}

/// The response's headers, in order; the status line (a null key) left out.
fn read_headers(
    env: &mut Env<'_>,
    connection: &URLConnection<'_>,
) -> jni::errors::Result<Result<Headers, HttpError>> {
    let mut headers = Headers::new();
    for index in 0..MAX_HEADERS {
        let key = connection.get_header_field_key(env, index)?;
        let value = connection.get_header_field(env, index)?;
        if value.is_null() {
            return Ok(Ok(headers));
        }
        if key.is_null() {
            continue;
        }
        let key = key.try_to_string(env)?;
        let value = value.try_to_string(env)?;
        if let Err(error) = wire::append(&mut headers, &key, &value) {
            return Ok(Err(error));
        }
    }
    Ok(Err(HttpError::Protocol {
        detail: format!("more than {MAX_HEADERS} headers"),
    }))
}

/// `HttpURLConnection.disconnect()` from any thread: a blocked call on the
/// connection fails at once.
struct Disconnect {
    vm: JavaVM,
    connection: Global<JObject<'static>>,
    /// Set before the call, for the request's thread to read once the
    /// connection is there.
    asked: AtomicBool,
}

impl Abort for Disconnect {
    fn abort(&self) {
        self.asked.store(true, Ordering::SeqCst);
        let disconnected = self.vm.attach_current_thread(|env| {
            env.as_cast::<HttpURLConnection<'_>>(AsRef::<JObject<'_>>::as_ref(&self.connection))?
                .disconnect(env)
        });
        if let Err(error) = disconnected {
            tracing::debug!(
                target: "flui_native::android",
                %error,
                "disconnecting an HTTP request failed"
            );
        }
    }
}
