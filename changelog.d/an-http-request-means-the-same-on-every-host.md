### Added

- `flui_platform::http::HttpUrl`: a checked `http` or `https` address, written one way, with
  `join` for a reference and the parts of an address. `HttpRequest::follow` and
  `HttpRequest::has_body` state a redirect and a response's body for a client that has a network
  stack of its own (ADR-0498).
- `HttpRequest::idle_limit`: how long a server may stay silent, 30 seconds unless the request says
  otherwise. The wait for a turn, the request's own body on its way out and a reader that pauses do
  not count.
- HTTP bodies travel in gzip on Windows, Android and Linux and arrive decoded, as they did on Apple
  and in a browser. The request's limit counts decoded bytes.

### Changed

- `HttpRequest::new` and `HttpRequest::get` take an `HttpUrl`, and `HttpRequest::body` is a
  `RequestBody` that requests share without copying. `HttpError::InvalidUrl` names the rule an
  address breaks (`InvalidUrl`) and shows neither its password nor its query. A host name in
  another script is refused: write it in Punycode. An IP address has one spelling, so `127.1`,
  `2130706433` and `[::ffff:127.0.0.1]` are `127.0.0.1` to whoever checks the host.
- A request's body with no `content-type` is sent as `application/octet-stream` on every native host.
  macOS, iOS and Android called it a form.
- A `GET` or a `HEAD` with a body fails with `HttpError::BodyNotAllowed` on every host, and the
  headers that frame a message or belong to its connection (`content-length`, `host`,
  `transfer-encoding`, …) are written by the network stack alone.
- A client on Windows, macOS, iOS, Android and Linux follows redirects by one set of rules: at most
  20, never from `https` to `http`, and only with the headers that say what is asked for once
  another origin is reached.
- The same clients keep no cookies between requests, and no answers unless a request asks for it. WinHTTP kept cookies
  for its session, and `NSURLSession` kept both.
- A client opens at most six connections to a server that speaks HTTP/1.1, sends up to 32 requests
  at once over one that carries many, and runs on at most 64 threads, which it keeps for the next
  requests. A page of 200 images started 200 of each.

### Fixed

- A header such as `X-Api-Key` no longer reaches the server a redirect leads to, nor does
  `Authorization` on Windows.
- A body cut off before its `Content-Length` fails on every host instead of ending as if it were
  whole.
- On Linux a `POST` without a body says so with `Content-Length: 0`, where it was sent in chunks, and
  a server's name is looked up once a minute at most, not before each request.
- On Android a request dropped before its connection is there is no longer sent.
- In a browser an answer of another origin no longer tells the length of its coded body as the
  document's.
- A client's finished requests no longer keep their deadlines until they fall.
