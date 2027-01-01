//! The built-in HTTP capability (ADR-0280).
//!
//! Every host sends through a stack of its own: the page's `fetch` on the
//! web, the system's `HttpURLConnection` on Android, WinHTTP on Windows,
//! `NSURLSession` on macOS and iOS, and `ureq` on Linux and the BSDs, which
//! have no system stack. Each exchange holds a slot of the run's IO lane until
//! it ends, so a full or stopping lane refuses it as it refuses any work, and
//! a lane that shuts down under an exchange ends it. The caller's future only
//! waits on a channel: it needs no runtime of its own, and an embedder's
//! executors send as the host's own lanes do. Dropping it, or the response's
//! body, abandons the exchange. The renewal of a kept answer that went first
//! is no caller's: it holds no slot, and ends by the limits of its request
//! (ADR-0612 §3).

use std::cell::OnceCell;
use std::sync::{Arc, Weak};

use flui_foundation::AppId;
use flui_platform::Unsupported;
use flui_platform::capability::{CapabilityProvider, ProviderContext};
use flui_platform::http::{HeaderValue, Http, HttpCapability};
use flui_runtime::execution::ExecutionServices;

use super::capability::ExecutionSlot;

/// The run's kept answers, filled when the run starts and one for all its
/// clients: every window's runtime has a client of its own.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) type KeptAnswersSlot =
    std::rc::Rc<std::cell::RefCell<Option<Arc<flui_native::http::KeptAnswers>>>>;

/// The run's kept answers in `folder`, `limit` bytes at most (ADR-0612).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn kept_answers(
    folder: flui_native::storage::CacheFolder,
    limit: u64,
) -> Arc<flui_native::http::KeptAnswers> {
    Arc::new(flui_native::http::KeptAnswers::new(limit, move || {
        Some(folder.path()?.join(KEPT_ANSWERS))
    }))
}

/// The folder of the kept answers in the application's folder for what may be
/// lost.
#[cfg(not(target_arch = "wasm32"))]
const KEPT_ANSWERS: &str = "http";

/// The built-in HTTP provider over the run's lanes.
pub(crate) struct HostHttp {
    slot: ExecutionSlot,
    #[cfg(not(target_arch = "wasm32"))]
    kept: KeptAnswersSlot,
    /// The host's own stack, one authority for every client this provider
    /// hands out: the page's `fetch`,
    /// Android's `HttpURLConnection`, WinHTTP, `NSURLSession` or `ureq`. Made
    /// for the first who asks, when the run has filled its slots.
    system: OnceCell<Http>,
}

impl HostHttp {
    pub(crate) fn new(
        slot: ExecutionSlot,
        #[cfg(not(target_arch = "wasm32"))] kept: KeptAnswersSlot,
    ) -> Self {
        Self {
            slot,
            #[cfg(not(target_arch = "wasm32"))]
            kept,
            system: OnceCell::new(),
        }
    }

    #[cfg(target_arch = "wasm32")]
    #[expect(clippy::unused_self, reason = "a browser keeps the answers itself")]
    fn system(&self) -> Http {
        Http::new(Arc::new(flui_native::http::FetchClient::new()))
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn system(&self) -> Http {
        let client = {
            #[cfg(not(any(
                target_os = "android",
                target_os = "windows",
                target_os = "macos",
                target_os = "ios"
            )))]
            use flui_native::http::UreqClient as Client;
            #[cfg(target_os = "android")]
            use flui_native::http::UrlConnectionClient as Client;
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            use flui_native::http::UrlSessionClient as Client;
            #[cfg(target_os = "windows")]
            use flui_native::http::WinHttpClient as Client;

            let kept = self.kept.borrow().clone();
            kept.map_or_else(Client::new, Client::keeping)
        };
        Http::new(Arc::new(client))
    }

    /// The client this provider hands out over `services`.
    fn http(&self, services: Weak<ExecutionServices>, name: Option<HeaderValue>) -> Http {
        let system = self.system.get_or_init(|| self.system()).clone();
        Http::new(Arc::new(held::LaneHeld::new(services, system, name)))
    }
}

/// Who asks, for the `User-Agent` of a request that names none: a server run by volunteers
/// refuses a client that does not say (ADR-0613 §6). It is the id of the application, which no
/// other has; one that declares none says its name, which is `FLUI App` until it is given, if a
/// header takes a letter of it. It has no version: a server that answers `Vary: User-Agent` would
/// have each release begin with nothing kept.
///
/// The page's own stays on the web: another is a header the server has to permit first.
fn user_agent(name: Option<&str>, id: Option<&str>) -> Option<HeaderValue> {
    if cfg!(target_arch = "wasm32") {
        return None;
    }
    let product = if let Some(id) = id {
        id.to_owned()
    } else {
        let words = name?.split(|c: char| !(c.is_ascii_alphanumeric() || "._".contains(c)));
        let said = words.filter(|word| word.contains(|c: char| c.is_ascii_alphanumeric()));
        said.collect::<Vec<_>>().join("-")
    };
    if !product.contains(|c: char| c.is_ascii_alphabetic()) {
        return None;
    }
    HeaderValue::try_new(product).ok()
}

impl CapabilityProvider<HttpCapability> for HostHttp {
    fn provide(&self, ctx: &ProviderContext<'_>) -> Result<Http, Unsupported> {
        let services = self.slot.borrow().clone().ok_or_else(|| {
            // Before the host installs a UI runtime it has no lanes.
            Unsupported::of::<HttpCapability>(flui_platform::UnsupportedReason::Unavailable)
        })?;
        let (name, id) = (ctx.app_name(), ctx.app_id());
        let user_agent = user_agent(name.as_deref(), id.as_ref().map(AppId::as_str));
        Ok(self.http(services, user_agent))
    }
}

/// A client whose exchanges each hold a slot of the run's IO lane: the host's
/// own stack (the page's `fetch`, Android's `HttpURLConnection`, WinHTTP,
/// `NSURLSession`, `ureq`) runs off the lane, and is admitted by it all the
/// same.
mod held {
    use std::future::poll_fn;
    use std::pin::Pin;
    use std::sync::Weak;
    use std::task::{Context, Poll};

    use flui_platform::executor::SpawnError;
    use flui_platform::http::{
        BodySource, HeaderName, HeaderValue, Http, HttpAuthority, HttpClient, HttpError,
        HttpFuture, HttpRequest, HttpResponse, ResponseBody,
    };
    use flui_runtime::execution::ExecutionServices;
    use tokio::sync::oneshot;

    /// Sends through `client`, each exchange holding an IO slot from the
    /// request until its body ends, fails or is dropped.
    pub(super) struct LaneHeld {
        services: Weak<ExecutionServices>,
        client: Http,
        /// Says who asks, on a request that does not.
        user_agent: Option<HeaderValue>,
    }

    impl LaneHeld {
        pub(super) fn new(
            services: Weak<ExecutionServices>,
            client: Http,
            user_agent: Option<HeaderValue>,
        ) -> Self {
            Self {
                services,
                client,
                user_agent,
            }
        }
    }

    impl HttpClient for LaneHeld {
        fn authority(&self) -> HttpAuthority {
            self.client.authority()
        }

        // No slot: it reads no network, and a run that ends does not undo it.
        fn forget_kept(&self) -> HttpFuture<()> {
            self.client.forget_kept()
        }

        fn send(&self, request: HttpRequest) -> HttpFuture<HttpResponse> {
            let Some(services) = self.services.upgrade() else {
                return refused(SpawnError::ShuttingDown);
            };
            // The slot is the lane's task that waits for the exchange to let
            // go of `release`; the lane's admission refuses it as any work,
            // and a lane that shuts down drops it, which ends the exchange.
            let (release, released) = oneshot::channel::<()>();
            if let Err(reason) = services.spawn_io(Box::pin(async move {
                let _ = released.await;
            })) {
                return refused(reason);
            }
            let request = match &self.user_agent {
                Some(who) if request.headers.get("user-agent").is_none() => {
                    let name = HeaderName::try_new("user-agent").expect("BUG: a header's name");
                    request.header(name, who.clone())
                }
                _ => request,
            };
            let mut head = self.client.send(request);
            Box::pin(async move {
                let mut release = release;
                let response = poll_fn(|ctx| {
                    if release.poll_closed(ctx).is_ready() {
                        // Dropping `head` abandons the request.
                        return Poll::Ready(Err(HttpError::Cancelled));
                    }
                    head.as_mut().poll(ctx)
                })
                .await?;
                let status = response.status();
                let headers = response.headers().clone();
                let body = SlotHoldingBody {
                    body: Some(response.into_body()),
                    release: Some(release),
                };
                // The inner body keeps the request's limit.
                Ok(HttpResponse::new(
                    status,
                    headers,
                    ResponseBody::new(body, u64::MAX),
                ))
            })
        }
    }

    fn refused(reason: SpawnError) -> HttpFuture<HttpResponse> {
        Box::pin(std::future::ready(Err(HttpError::Refused(reason))))
    }

    /// A body that holds its exchange's IO slot until it ends.
    struct SlotHoldingBody {
        /// `None` once the lane shut down under it: dropping it abandoned the
        /// exchange.
        body: Option<ResponseBody>,
        /// Dropped at the body's end or failure, or with the body.
        release: Option<oneshot::Sender<()>>,
    }

    impl BodySource for SlotHoldingBody {
        fn poll_chunk(
            mut self: Pin<&mut Self>,
            ctx: &mut Context<'_>,
        ) -> Poll<Option<Result<Vec<u8>, HttpError>>> {
            if let Some(release) = self.release.as_mut()
                && release.poll_closed(ctx).is_ready()
            {
                self.release = None;
                self.body = None;
                return Poll::Ready(Some(Err(HttpError::Cancelled)));
            }
            let Some(body) = self.body.as_mut() else {
                return Poll::Ready(None);
            };
            let chunk = std::task::ready!(body.poll_chunk(ctx));
            if !matches!(chunk, Some(Ok(_))) {
                self.release = None;
            }
            Poll::Ready(chunk)
        }
    }
}

// The tests run where `ureq` sends: real sockets against a loopback server.
#[cfg(all(
    test,
    not(any(
        target_arch = "wasm32",
        target_os = "android",
        target_os = "windows",
        target_os = "macos",
        target_os = "ios"
    ))
))]
mod tests {
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener};
    use std::sync::Arc;
    use std::sync::mpsc;
    use std::time::Duration;

    use flui_platform::http::{Http, HttpError, HttpRequest, HttpUrl};
    use flui_runtime::execution::{DeterministicExecutors, ExecutionServices};

    use super::*;

    /// Polls `future` on this thread with no async runtime, as a widget's
    /// owner thread does.
    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        pollster::block_on(future)
    }

    /// An `Http` over `services`, as the built-in provider hands it out.
    fn http_over(services: &Arc<ExecutionServices>) -> Http {
        HostHttp::new(ExecutionSlot::default(), KeptAnswersSlot::default())
            .http(Arc::downgrade(services), None)
    }

    /// A loopback server that answers each connection's request with
    /// `respond(path)` and reports each connection it accepts and each it
    /// sees closed by the client.
    fn serve(
        respond: impl Fn(&str) -> Vec<u8> + Send + 'static,
    ) -> (SocketAddr, mpsc::Receiver<&'static str>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port binds");
        let address = listener
            .local_addr()
            .expect("a bound listener has an address");
        let (events, seen) = mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let _ = events.send("accepted");
                let respond = &respond;
                let events = events.clone();
                let mut request = [0_u8; 2048];
                let Ok(read) = stream.read(&mut request) else {
                    continue;
                };
                let request = String::from_utf8_lossy(&request[..read]).into_owned();
                let path = request.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let _ = stream.write_all(&respond(&path));
                let _ = stream.flush();
                // Wait for the client to close its end.
                let mut rest = [0_u8; 64];
                while matches!(stream.read(&mut rest), Ok(n) if n > 0) {}
                let _ = events.send("closed");
            }
        });
        (address, seen)
    }

    fn get(url: impl AsRef<str>) -> HttpRequest {
        HttpRequest::get(HttpUrl::try_new(url.as_ref()).expect("an address"))
    }

    fn ok(body: &[u8]) -> Vec<u8> {
        let mut response = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        response.extend_from_slice(body);
        response
    }

    /// The table of what a request on the run's lanes answers: a body, a
    /// status, a body past its limit, a failed TLS handshake, and an embedder's
    /// executors, which send too; each polled on
    /// a thread with no async runtime.
    #[test]
    fn requests_on_the_runs_lanes_answer_without_a_runtime_of_the_callers() {
        let (address, _seen) = serve(|path| match path {
            "/image" => ok(b"bytes"),
            "/missing" => {
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
            }
            _ => ok(&[7_u8; 64]),
        });
        let services = Arc::new(ExecutionServices::with_defaults());
        let http = http_over(&services);

        let response = block_on(http.send(get(format!("http://{address}/image"))))
            .expect("the server answers");
        assert!(response.status().is_success());
        let body = block_on(response.into_body().into_bytes()).expect("the body arrives");
        assert_eq!(body, b"bytes");

        let missing = block_on(http.send(get(format!("http://{address}/missing"))))
            .expect("a 404 is a response");
        assert_eq!(missing.status().as_u16(), 404);

        let too_large = block_on(http.send(get(format!("http://{address}/large")).body_limit(16)));
        assert!(
            matches!(too_large, Err(HttpError::TooLarge { limit: 16 })),
            "{too_large:?}"
        );

        let handshake = block_on(http.send(get(format!("https://{address}/image"))));
        assert!(
            matches!(handshake, Err(HttpError::Tls { .. })),
            "a server that does not speak TLS fails the handshake: {handshake:?}"
        );

        let embedder = DeterministicExecutors::new();
        let hosted = Arc::new(ExecutionServices::with_host(embedder.host_executors()));
        let pending = http_over(&hosted).send(get(format!("http://{address}/image")));
        assert_eq!(
            embedder.run_until_idle(),
            1,
            "the exchange holds a slot of the embedder's IO lane"
        );
        let response = block_on(pending).expect("an embedder's executors send too");
        assert_eq!(
            block_on(response.into_body().into_bytes()).expect("the body arrives"),
            b"bytes"
        );
    }

    /// Dropping the request's future, and later the body of an answered one,
    /// closes its connection on the lane, and so does a body its reader holds
    /// unread past the request's deadline; a lane shut down under a body
    /// ends it, and a lane gone refuses the request.
    #[test]
    fn dropping_a_request_or_its_body_closes_the_connection() {
        let (address, seen) = serve(|path| match path {
            // Never answers.
            "/silent" => Vec::new(),
            // More body than the lane holds for a reader that stops reading.
            "/large" => ok(&vec![7_u8; 8 * 1024 * 1024]),
            // Headers, then a body that never ends.
            _ => b"HTTP/1.1 200 OK\r\nContent-Length: 1000000\r\n\r\npartial".to_vec(),
        });
        let services = Arc::new(ExecutionServices::with_defaults());
        let http = http_over(&services);
        let wait = Duration::from_secs(10);

        let pending = http.send(get(format!("http://{address}/silent")));
        assert_eq!(seen.recv_timeout(wait), Ok("accepted"));
        drop(pending);
        assert_eq!(
            seen.recv_timeout(wait),
            Ok("closed"),
            "a request dropped before its head closes its connection"
        );

        let response =
            block_on(http.send(get(format!("http://{address}/stream")))).expect("the head arrives");
        assert_eq!(seen.recv_timeout(wait), Ok("accepted"));
        drop(response);
        assert_eq!(
            seen.recv_timeout(wait),
            Ok("closed"),
            "a dropped body closes its connection"
        );

        let held = block_on(
            http.send(get(format!("http://{address}/large")).deadline(Duration::from_millis(300))),
        )
        .expect("the head arrives within the deadline");
        assert_eq!(seen.recv_timeout(wait), Ok("accepted"));
        assert_eq!(
            seen.recv_timeout(wait),
            Ok("closed"),
            "a body held unread past its deadline closes its connection"
        );
        assert_eq!(
            block_on(held.into_body().into_bytes()),
            Err(HttpError::Timeout),
            "the reader learns the deadline passed"
        );

        let shut_down = Arc::new(ExecutionServices::with_defaults());
        let response =
            block_on(http_over(&shut_down).send(get(format!("http://{address}/stream"))))
                .expect("the head arrives");
        assert_eq!(seen.recv_timeout(wait), Ok("accepted"));
        drop(shut_down);
        assert_eq!(
            block_on(response.into_body().into_bytes()),
            Err(HttpError::Cancelled),
            "a body cut off by the host's shutdown is not a short success"
        );

        let services_gone = Arc::new(ExecutionServices::with_defaults());
        let refused = http_over(&services_gone);
        drop(services_gone);
        assert_eq!(
            block_on(refused.send(get(format!("http://{address}/b")))).map(|_| ()),
            Err(HttpError::Refused(
                flui_platform::executor::SpawnError::ShuttingDown
            ))
        );
    }

    /// A request says which application asks, unless it says who asks itself.
    ///
    /// Red-check: every request goes out as it came:
    ///
    /// ```diff
    /// src/app/http_host.rs
    /// -                Some(who) if request.headers.get("user-agent").is_none() => {
    /// +                Some(who) if false && request.headers.get("user-agent").is_none() => {
    /// ```
    #[test]
    fn a_request_says_which_application_asks() {
        use flui_platform::http::HeaderName;
        use flui_platform::testing::{ScriptedHttp, ScriptedResponse};

        for (name, id, says) in [
            (Some("Shops of Paris"), None, Some("Shops-of-Paris")),
            (Some("Bö (beta)"), None, Some("B-beta")),
            // Every application that says its title alone has this name.
            (
                Some("FLUI App"),
                Some("org.example.shops"),
                Some("org.example.shops"),
            ),
            (Some("Карты 2"), None, None),
            (Some("Магазины."), None, None),
            (None, None, None),
        ] {
            let says = says.map(|says| HeaderValue::try_new(says).expect("a value"));
            assert_eq!(user_agent(name, id), says, "{name:?} {id:?}");
        }

        let scripted = ScriptedHttp::new();
        let url = "https://example.test/tile";
        scripted.respond(url, ScriptedResponse::ok(b"abc".to_vec()));
        let services = Arc::new(ExecutionServices::with_defaults());
        let http = Http::new(Arc::new(held::LaneHeld::new(
            Arc::downgrade(&services),
            scripted.handle(),
            user_agent(Some("Shops"), None),
        )));
        let name = HeaderName::try_new("User-Agent").expect("a name");
        let own = HeaderValue::try_new("Own/1").expect("a value");
        let _ = block_on(http.send(get(url)));
        let _ = block_on(http.send(get(url).header(name, own)));
        let said: Vec<_> = (scripted.requests().iter())
            .map(|request| {
                let said = request
                    .headers
                    .get("user-agent")
                    .expect("a request that says");
                said.to_str().expect("in letters").to_owned()
            })
            .collect();
        assert_eq!(said, ["Shops", "Own/1"]);
    }

    /// The web's exchanges each hold a slot of the IO lane from the request
    /// until the body ends, fails or is dropped, so a full lane refuses the
    /// next request as it refuses any work, and a stopped lane refuses all.
    #[test]
    fn a_held_exchange_takes_an_io_slot_until_its_body_lets_go() {
        use flui_platform::testing::{ScriptedHttp, ScriptedResponse};

        let scripted = ScriptedHttp::new();
        scripted.respond(
            "https://example.test/a",
            ScriptedResponse::ok(b"abc".to_vec()),
        );
        scripted.respond(
            "https://example.test/gone",
            ScriptedResponse::Fail(HttpError::Connect {
                detail: "refused".to_owned(),
            }),
        );
        let embedder = DeterministicExecutors::new();
        let services = Arc::new(ExecutionServices::with_limits(
            Some(embedder.host_executors()),
            1,
            1,
        ));
        let http = Http::new(Arc::new(held::LaneHeld::new(
            Arc::downgrade(&services),
            scripted.handle(),
            None,
        )));
        assert_eq!(http.authority(), scripted.handle().authority());
        let saturated = || {
            block_on(http.send(get("https://example.test/a"))).map(|_| ())
                == Err(HttpError::Refused(
                    flui_platform::executor::SpawnError::Saturated,
                ))
        };

        let response =
            block_on(http.send(get("https://example.test/a"))).expect("the scripted response");
        embedder.run_until_idle();
        assert!(saturated(), "an answered body holds the lane's one slot");
        assert_eq!(block_on(http.forget_kept()), Ok(()));
        assert_eq!(scripted.forgettings(), 1, "and forgetting takes none");
        drop(response);
        embedder.run_until_idle();
        assert!(!saturated(), "a dropped body gives its slot back");
        embedder.run_until_idle();

        let read =
            block_on(http.send(get("https://example.test/a"))).expect("the scripted response");
        let mut body = read.into_body();
        let chunk = block_on(body.next_chunk());
        assert_eq!(chunk, Some(Ok(b"abc".to_vec())));
        assert_eq!(block_on(body.next_chunk()), None);
        embedder.run_until_idle();
        assert!(!saturated(), "a body read to its end gives its slot back");
        embedder.run_until_idle();

        assert_eq!(
            block_on(http.send(get("https://example.test/gone"))).map(|_| ()),
            Err(HttpError::Connect {
                detail: "refused".to_owned()
            })
        );
        embedder.run_until_idle();
        assert!(!saturated(), "a failed request gives its slot back");
        embedder.run_until_idle();

        drop(services);
        assert_eq!(
            block_on(http.send(get("https://example.test/a"))).map(|_| ()),
            Err(HttpError::Refused(
                flui_platform::executor::SpawnError::ShuttingDown
            ))
        );
    }
}
