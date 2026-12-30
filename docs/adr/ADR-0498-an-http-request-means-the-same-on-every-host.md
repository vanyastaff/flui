# ADR-0498: An HTTP request means the same on every host

- **Status:** Accepted (2026-12-22)
- **Date:** 2026-12-22
- **Supersedes:** [ADR-0280](ADR-0280-http-is-a-capability-of-the-host.md) §1 for the type of a
  request's address and body, and §3 for the thread of its own each request had
- **Superseded-by:** [ADR-0610](ADR-0610-an-answer-a-server-allows-to-keep-is-kept-on-disk-for-the-requests-that-ask-for-it.md) for §4's
  rule that nothing is answered from a cache; no cookie is kept still
- **Related:** [ADR-0089](ADR-0089-upstream-types-in-stable-signatures.md) §2 (no upstream URL type
  in the contract), [ADR-0329](ADR-0329-a-public-enum-is-open-unless-its-closure-is-a-decision.md)
- **Sources:** the [Fetch standard](https://fetch.spec.whatwg.org/#http-redirect-fetch),
  [RFC 3986](https://www.rfc-editor.org/rfc/rfc3986), [RFC 9110](https://www.rfc-editor.org/rfc/rfc9110),
  [GHSA-r4q5-vmmm-2653](https://osv.dev/GHSA-r4q5-vmmm-2653),
  [CVE-2025-4673](https://bugzilla.redhat.com/show_bug.cgi?id=2373305)

## Context and problem statement

Five network stacks send FLUI's requests, and each decided for itself what a request means:

| | `ureq` | WinHTTP | `NSURLSession` | `HttpURLConnection` |
|---|---|---|---|---|
| Redirects followed | 10 | 10 | a count of its own | 20, none that changes the scheme |
| `Authorization` to another origin | dropped | sent | dropped | dropped |
| `X-Api-Key` to another origin | sent | sent | sent | sent |
| Cookies | none | kept for the session | kept for the session | none |
| Answers cached | no | no | yes | no |
| Body in gzip | not offered | not offered | decoded | decoded, its length dropped |
| Requests at once | one thread each, no bound | the same | the same | the same |

An address was a `String` that every stack parsed with its own parser. A page of 200 images started
200 threads, and on Windows and Linux 200 connections to one server. The question is where the
rules of a request live, so that an application tested on one host behaves the same on the others.

## Decision drivers

- One behaviour on every host, stated once and tested without a network.
- A credential the application wrote for one server never reaches another one.
- An address is checked before anything reads it, with one answer everywhere.
- The system's proxy, VPN, trust store and device policy stay in force, so a system stack sends.
- Requests to one server cost no more connections and threads than a browser spends.

## Considered options

1. The system's stack sends one request and answers what came; the rules are the contract's and are
   applied above it.
2. Each stack keeps its own rules, set as alike as its options allow.
3. One stack in Rust on every native host (hyper, h2 and rustls, as `reqwest` has them).

## Decision

Chosen option: 1, because the rules are then one function each, and the stack under them stays the
system's.

1. **An address is a type.** `HttpRequest` takes `flui_platform::http::HttpUrl`: `http` or `https`,
   with no user or password, at most 32 KiB, written one way (lowercase scheme and host, no default
   port, no dot segment, `%2e` included, no fragment). What an address may not hold is written as an
   escape, a `'` in a query and a `%` that starts none (`%25`) included, and an escape that is there
   keeps its case. An IP address has one spelling, as the URL standard gives it: `127.1`,
   `0x7f000001` and `2130706433` are `127.0.0.1`, `[0:0:0:0:0:0:0:1]` is `[::1]`, and a host that
   ends in a number and is no address is refused. In one rule it is stricter than the standard: an
   IPv6 address that maps an IPv4 one (`[::ffff:127.0.0.1]`) is written as that one, since a system
   connects to it. So a check of an address an application makes is a check of the server that is
   asked. A name keeps the dot it may end in, which makes it absolute: `localhost.` is another name
   of the server `localhost` names.
   `HttpUrl::try_new` refuses the rest with `HttpError::InvalidUrl { url, reason: InvalidUrl }`,
   whose `url` shows no user, password, query or fragment, and `Debug` hides the query.
   `HttpUrl::join` resolves a reference by RFC 3986 §5. Every stack is handed the same text and the
   parts it needs, so none parses an address.
2. **`HttpRequest::follow` decides a redirect.** It turns the request into the next one to send, or
   leaves the answer to the caller, by the Fetch standard's table: 20 redirects, a `GET` without a
   body, and without the headers that describe one, after a 303 and after a `POST` answered 301 or
   302, the method and the body repeated otherwise. It is stricter than the standard in two rules,
   since no browser asks the next server first (CORS): `https` never leads to `http`, and another
   origin is sent the headers of an allow-list alone, each by its whole name: what is accepted
   (`accept`, `accept-language`, `cache-control`, `pragma`, `range`, `user-agent`), the conditions
   (`if-match` and its four siblings), and what describes the body. A list of names to drop is what
   other clients use, and each name it lacks is a leak: `X-Api-Key` in `follow-redirects`,
   `Proxy-Authorization` in Go. A family of names (`content-…`) is such a leak too, since an
   application may name a header of its own `Content-Api-Key`.
3. **The body frames the request, and arrives decoded.** `Http::send` leaves out the headers that
   belong to a connection (`content-length`, `transfer-encoding`, `host`, `connection`, `expect`, …),
   which each stack writes from the body it sends, and refuses a `GET` or a `HEAD` with a body:
   `fetch` and `HttpURLConnection` cannot send one. The application names no coding. The browser and
   `NSURLSession` decode what they offer; for the others the client offers gzip and decodes every
   member of it a piece at a time, so the request's limit counts decoded bytes and ends a body that
   swells. `Content-Encoding` and `Content-Length` of the coded body leave the head. A `HEAD` and a
   range ask for `identity`: they count the bytes that are sent. What a server codes unasked is
   stored so, and arrives as it was sent under the head that names it; so does a body in a coding
   that no system decodes (`aws-chunked`), also from a stack that decodes the others. A body that ends
   before its `Content-Length` is a failure, not a shorter document, and so is a gzip body that goes
   on for a mebibyte and decodes to nothing. A body whose type the application did not name goes out
   as `application/octet-stream`, which RFC 9110 §8.3 has a server take a body of no type for:
   `NSURLSession` and `HttpURLConnection` would call it a form's fields. In a browser it goes out
   without one, since naming it would have the browser ask the other origin first.
4. **Nothing is kept between requests.** No cookies and no cached answers on a native host. An
   application that wants either has it in its own code, the same on each host. Two hosts have rules
   of their own: in a browser `fetch` gives a page the page's cookies for its own origin,
   its cache and its redirects, and on Android `HttpURLConnection` asks the process's
   `java.net.CookieHandler`, where an embedder installed one.
5. **A client has a few threads and an origin has its places.** `flui-native`'s `http::blocking`
   runs requests on threads it keeps for ten seconds, at most 64. An origin has six places whatever
   the others ask for, the connections a browser opens to an HTTP/1.1 server, and up to 32 once an
   answer came over a connection that carries many (HTTP/2, HTTP/3), which the stack reports. The
   places past six are 26 for all origins together, so six origins always have their own. The next
   place goes to the origin with the fewest requests under way, and at one origin in order; a
   request that waits has its deadline, and one that is dropped gives its body up at once. A
   redirect to another origin waits for a place there and leaves its own. A body held unread keeps
   its place until it is dropped or its deadline passes, as in a browser. No stack starts a thread
   beside these: on Linux a server's name is looked up on the request's own thread, once a minute at
   most. A lookup that fails leaves the addresses that were known, so a name server that is gone ends
   no kept connection.
6. **Two limits, counted by the client.** `HttpRequest::deadline` ends the whole exchange, the wait
   for a place included. `HttpRequest::idle_limit` (30 seconds) ends one whose server is silent: it
   counts from the send on while the server owes the next step, which is to take the connection or to
   send bytes, so not while the request waits for a place, while its own body goes out or while the
   reader pauses. Both answer `HttpError::Timeout`. The stacks' own limits are off, since each counts
   something else, but for a connect that may not be interrupted, which the idle limit bounds too:
   one of `ureq`'s never is, and one of `HttpURLConnection`'s is unless it had only begun. A name
   lookup of the system's cannot be interrupted on those two: the caller has its answer on time, and
   the request's thread leaves once the system gives the name up. A page is told neither when a request leaves the browser's own queue
   nor when its body is out, so in a browser the idle limit counts from the response's head.

### Consequences

- Good, because a request's rules are tested on Linux for every host, and one table over a loopback
  server shows that each host's own stack leaves them alone.
- Good, because 200 images from one server take 6 connections and 6 threads on Linux in place of
  200, and text travels compressed on Windows, Android and Linux.
- Bad, because a host name in another script is refused until its caller writes it in Punycode.
- Bad, because an application that kept a session in cookies on Windows or macOS now sends the
  header itself.
- Neutral, because each redirect is one more request the client's thread sends, where a stack
  followed it inside one call.

### Confirmation

- The compiler: a request is built from an `HttpUrl` alone.
- `flui-platform`: `an_address_is_written_one_way`,
  `a_string_that_is_no_address_is_refused_with_its_reason` and
  `a_reference_leads_where_the_standard_says` (§1), `a_redirect_repeats_the_request_or_fetches_anew`,
  `another_origin_is_sent_no_credential` and `a_redirect_that_is_not_followed_fails_the_request`
  (§2), `a_request_does_not_frame_itself` and `a_get_or_a_head_with_a_body_is_never_sent` (§3).
- `flui-native`, over a scripted stack: `a_redirect_is_followed_to_its_answer` (§2),
  `a_gzip_body_arrives_decoded`, `a_gzip_body_is_every_member_of_it`,
  `a_broken_gzip_body_fails_where_it_breaks`, `a_gzip_body_that_swells_past_the_limit_is_cut_off`,
  `a_gzip_body_of_nothing_without_end_is_cut_off`, `a_coding_nobody_offered_is_left_in_place`,
  `a_system_that_decodes_hands_on_what_it_does_not`, `a_body_goes_out_with_a_type` and
  `a_body_shorter_than_its_length_is_cut_off` (§3),
  `an_origin_is_sent_a_few_requests_at_once`, `a_connection_that_carries_many_makes_room_for_more`,
  `the_next_place_goes_to_the_origin_with_the_fewest_under_way`,
  `a_redirect_waits_for_a_place_at_its_new_origin`,
  `requests_in_a_row_leave_one_thread_and_no_deadline`, `an_idle_thread_leaves`,
  `a_request_no_thread_starts_for_is_refused_or_waits` and, for `ureq`,
  `an_agent_asks_for_a_name_once_a_minute` (§5), `a_silent_server_ends_the_request_at_its_idle_limit`
  and `only_the_servers_silence_counts` (§6). A browser's client passes a test of the first name in
  headless Chrome, from the head on.
- `flui-native`, each host's own client over a loopback server (`http::host_client_tests`: Linux on
  every pull request, Windows and macOS nightly): `an_address_and_a_header_are_sent_as_they_are_written`,
  `a_request_says_what_its_body_is`, `a_body_is_held_to_what_its_head_says`,
  `a_redirect_is_followed_by_the_clients_rules`, `a_client_keeps_no_cookie_and_no_answer_unasked`,
  `a_body_travels_compressed_and_arrives_decoded`, `one_server_is_opened_a_few_connections`.
- Android's client is type-checked; a run on a device is owed, and one of an HTTP/2 answer on Windows
  and macOS, which no test server here speaks (`docs/gaps.md`).

## Pros and cons of the options

### 1. The rules above the system's stack

- Good, because a rule is one function with one test, and a new host inherits it.
- Good, because a user's proxy, VPN and certificates apply without code of FLUI's.
- Bad, because a stack must be told to do nothing by itself, in its own way on each host.

### 2. Each stack's own rules, set alike

- Good, because it is the least code.
- Bad, because the options do not reach: `HttpURLConnection` follows no redirect that changes the
  scheme, `NSURLSession` and `ureq` take no list of headers, and WinHTTP repeats every header the
  application added.
- Bad, because each host's difference is found by an application, not by a test.

### 3. One stack in Rust

- Good, because one implementation has one behaviour, HTTP/2 included.
- Bad, because the system's proxy settings, per-app VPN, client certificates and trust policy are
  each reached through code FLUI would write again per host.
- Bad, because every application carries a TLS and an HTTP stack the system already has.
