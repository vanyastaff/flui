# ADR-0612: An answer a server allows to keep is kept on disk, for the requests that ask for it

- **Status:** Implemented (2026-12-30)
- **Date:** 2026-12-30
- **Supersedes:** [ADR-0498](ADR-0498-an-http-request-means-the-same-on-every-host.md) for §4's rule that nothing is answered
  from a cache; a client keeps no cookie still
- **Related:** [ADR-0280](ADR-0280-http-is-a-capability-of-the-host.md) (the capability),
  [ADR-0387](ADR-0387-each-ui-runtime-keeps-one-image-cache.md) (the cache of decoded images above it)

## Context and problem statement

No native host of FLUI keeps an answer: each start of an application loads each picture of its pages again. A map cannot be
built on that: the servers of OpenStreetMap ask an application to
[honour `Cache-Control`, `Expires` and `ETag` and to send conditional requests](https://operations.osmfoundation.org/policies/tiles/),
and block without notice one that does not.

| | Kept on disk | How long |
|---|---|---|
| a page's `fetch`, FLUI's host in a browser | yes | the server's word (RFC 9111) |
| Flutter's `Image.network` | no, in memory alone | |
| [`flutter_cache_manager`](https://github.com/Baseflow/flutter_cache_manager), under `cached_network_image` | yes, 200 files for 30 days | `max-age`, else seven days; the old picture is shown while the new one comes |
| FLUI on a native host | no | |

The question is which answers a native host keeps, who asks for it, and where the rules live.

## Decision drivers

- A picture that was seen is shown at the next start before the network is asked, and without a network.
- An answer that belongs to a person is never kept because someone forgot to forbid it.
- One set of rules on every host, tested without a network and without a clock.
- An answer found on disk takes no connection, none of its server's places and no work of the owner thread.
- A process that is killed, or two of them, leave no broken answer behind.

| Target | Bar |
|---|---|
| a second start with 200 pictures that are fresh | no connection |
| one with 200 that are stale, the network gone or silent | all shown without a wait |
| a picture of 20 KB from the disk, from `send` to its last byte | under 1 ms at the median (0.09 ms measured by hand, Linux, a build for tests; 40 of them at once 2 ms) |

## Considered options

1. The request asks; the host's client answers from disk by RFC 9111, an old answer first where the request takes one.
2. The client keeps everything it may, as a browser does.
3. The cache of images keeps files of its own.
4. Each system's own cache: `NSURLCache`, `HttpResponseCache`, WinINet's.

## Decision

Chosen option: 1.

### §1. Who asks

`HttpRequest::keep(Keep)` says whether the answer may come from what the host keeps, and be kept:

| `Keep` | An answer that is fresh | One that is stale |
|---|---|---|
| `Never`, the default | not looked for, and nothing is kept | |
| `ByTheServer` | answers | the server is asked whether it still holds; one that is not reached, or fails with 500 and above, leaves it in force |
| `OldFirst` | answers | answers at once and is renewed behind it, for the next request; one stale for more than a week is asked for as `ByTheServer` |

The pictures of `Image::network` ask `OldFirst`, and one whose address holds a token says otherwise with
`ImageSource::keep` or `NetworkImage::keep`. A server that takes the connection and stays silent would otherwise hold
back a picture that lies on the disk for the thirty seconds of the idle limit.

A request of the application's own is `Never` until it says otherwise: its answers are data, and data that outlives a sign-out is a
leak nobody wrote. The type is `#[non_exhaustive]`: a word for "what is kept alone" comes with its first user.

In a browser the page's own cache decides, as it did, and `Keep` changes nothing: a page is not told what came from that cache, and
cannot empty it.

### §2. What is kept

The rules are functions of `flui_platform::http`, as a redirect is, over a request, a head and a time that is handed in.

- **Kept** is an answer 200 to a `GET`. Every header the application gave the request, before any redirect, is one that names no person: `accept`,
  `accept-encoding`, `accept-language` and `user-agent`. Another one (`authorization`, `x-api-key`, one nobody heard of) keeps nothing, unless the answer
  says `public`. A list of names that betray a person would lack one, as ADR-0498 §2 says of redirects.
- A request with `range`, `cache-control`, `pragma` or a condition (`if-none-match` and its siblings) of its own neither looks nor keeps.
- **Not kept** is a head with `no-store`, `Vary: *`, `Set-Cookie`, or neither a time nor a validator.
- **Fresh** it is for `max-age`, else for `Expires` less `Date`, else for a tenth of the time from `Last-Modified` to `Date`, a day at most. Its age is the one it
  came with (`Age`, or `Date` against the clock) and the time since. `no-cache` and a clock that went back make it stale.
- **Asked for again** it is with `If-None-Match`, and `If-Modified-Since` where it has no tag. A 304 renews its head, but for the fields that describe the body
  (`content-length`, `content-encoding`, `content-range`, `content-type`), since what is kept is decoded. A renewed head is judged by the same rules as a new one, so a 304 that says `no-store` removes the answer, and one to a request with a header that may name a person, unless it says `public`.
  A 200 takes its place, or removes it where it may not be kept; a 404, a 410 and a permanent redirect (301, 308)
  remove it. Any other answer (a 429 of a busy server among them) goes to the one who asked and leaves what is kept.
- `must-revalidate` and `no-cache` are obeyed: such an answer never stands in for a server, whatever `Keep` says.
- One address has one answer. One that varies by a header is kept with what the request had there, and does not answer a
  request with another; where that header is one that may name a person, the answer is not kept. `Vary: accept-encoding` is no difference: a body
  arrives decoded.
- An answer below 400 to a method that changes something (`PUT`, `POST`, `PATCH`, `DELETE`) removes the one kept for its address, whatever its `Keep`.
  What answers such a method is never kept, also where a redirect turned it into a `GET`.
- A redirect is followed anew each time, and its goal is the address that is kept.

### §3. Where

One file for an answer, in the folder the system gives for what may be lost: `$XDG_CACHE_HOME`, `~/Library/Caches`, `%LOCALAPPDATA%\<application>.cache` and a
package's `LocalCache`, Android's `getCacheDir()`. A backup leaves it out, and the system may empty it. The folder and its files are their
owner's alone.

- A file is named by the SHA-256 of its address, and the address is written nowhere: one may hold a signature or a token.
- It is a mark with the format's version, the length and the hash of the body, the body, and one or more heads: the times and the headers, each head
  with a hash of its own at its end. A head goes behind the body it was asked for by, which its hash tells, and behind no other that took the file's place meanwhile. The last whole head counts. So the body is never written twice, and a 304 appends a head while others
  read; a write that is torn leaves the head before it in force. A file with 64 KiB of heads is not renewed any more and is loaded anew.
- An answer is read whole and its hash compared before the first byte goes out. What does not fit is removed, and the server is asked.
- A body is gathered in memory beside its reader and written once it ended whole, into a file of a passing name that takes its own at the end. A reader that
  leaves before the last parts of the body arrived keeps nothing. A rename or a removal the system refuses (Windows, while another process reads) keeps nothing and fails no request.
- An answer is 16 MiB at most, an eighth of the limit of all or the request's `body_limit`, whichever is less, and all of them take 256 MiB, or what the application says in
  `AppConfig::kept_answers_limit`, where 0 keeps none and removes what an earlier run kept once the application has its client. A desktop application without a name, whose folder every other such one shares, keeps none. The ones used longest ago go first, down to nine tenths. When one was used is the time of its file, set at a renewal and otherwise not more than once an
  hour. There is no index that could be lost: the first write of a run lists the folder, once nobody waits for the disk, and takes away what a killed process
  left there.
- The disk is read by the client's own threads. A look takes one of the disk's places, six that are its own and up to 32 as an origin that multiplexes has, and none of a server's (so the disk is one of the six
  origins ADR-0498 §5 always has places for); what is not found goes
  on to its server as a redirect to another origin does (ADR-0498 §5). The request's deadline counts meanwhile, the server's silence does not.
- One renewal of an address is under way at a time and 256 in all; past them an old answer is renewed at a later request. A renewal and the writing of a file
  wait behind every request somebody waits for, and a failed renewal is told to nobody. A renewal holds no slot of the IO lane, which counts what
  callers sent, and ends by its request's own limits.

### §4. Forgetting

`Http::forget_kept()` removes all of it, for a sign-out and for a setting "clear the cache", and answers once it is gone, or with the first file the system would not remove. An
answer that was on its way in this process then is not kept. In a browser it fails: a page cannot empty the browser's cache. The decoded pictures in memory are
`ImageCache`'s to forget.

### Consequences

- Good, because an application's pictures are there at its second start, also without a network.
- Good, because a map may be drawn from a public server by the server's own rules.
- Bad, because a picture that changed is seen once more as it was, and is new at the next request.
- Bad, because an address that now redirects for a time keeps its old picture first, for a week past its time; only a permanent redirect removes it.
- Bad, because a server that says nothing about time and has no validator has its pictures loaded at each start still.
- Bad, because a picture behind a redirect needs the network for the redirect.
- Bad, because a picture whose address holds a token is kept unless its request says `Never` or its server `no-store`.
- Bad, because an application takes up to 256 MiB of disk that it did not ask for by name.
- Neutral, because two processes of one application share the folder: each file is whole, the limit holds for both at the next list, and what the
  other had on its way when one forgot is kept.

### Confirmation

- `flui-platform`, `tests/http_kept.rs`: tables over heads and times for §2: what is kept, how long it is fresh, what the next request says, what an answer to it does.
- `flui-native`, `http/blocking/kept/tests.rs`, the files: `a_file_that_is_cut_or_altered_anywhere_is_no_answer`, `a_renewed_head_counts_and_a_torn_one_leaves_the_one_before`,
  `a_head_goes_behind_its_own_body_alone`, `the_ones_used_longest_ago_make_room`.
- `flui-native`, `http/blocking/tests/kept.rs`, a client over a scripted stack and a folder: `two_hundred_pictures_wait_for_nobody_at_the_next_start`, `a_kept_answer_stands_in_for_a_server_that_does_not_answer`,
  `a_request_somebody_waits_for_goes_before_the_renewals`, `what_is_forgotten_is_gone_also_when_it_was_on_its_way`. `a_client_keeps_no_cookie_and_no_answer_unasked`, on each host's own stack, holds what stays of ADR-0498 §4, and
  `a_client_answers_from_the_disk_what_it_kept` that a second client asks no server.
- `flui-assets`: `a_picture_may_come_from_what_the_host_keeps_unless_it_says_no`. `flui-app`, `tests/kept_answers.rs`: an application's second run answers from its folder.
- The Windows and macOS lanes run the folder's tests on their own file systems.

## Pros and cons of the options

### 1. The request asks

- Good, because the one who knows whether an answer is a person's says it.
- Bad, because an application whose own requests could be kept has to know the word.

### 2. The client keeps everything it may

- Good, because nothing has to be said, as in a browser.
- Bad, because a service that forgot `no-store` on an answer has it on the disk of each of its users. A browser has the same risk, with
  private windows and a button to clear for it; an application has neither.

### 3. The cache of images keeps files

- Good, because it could keep decoded pixels, which show sooner.
- Bad, because a map's vector tile and a font are no images, and each would bring a store of its own. A decoded tile of 256 by 256 takes 256 KiB, a
  coded one some 20.

### 4. Each system's own

- Good, because there is nothing to write.
- Bad, because WinHTTP and `ureq` have none, and the others would each be a set of rules of its own.

## More information

- [RFC 9111, HTTP caching](https://www.rfc-editor.org/rfc/rfc9111); [RFC 5861](https://www.rfc-editor.org/rfc/rfc5861), an old answer while the new one comes
- [Chromium's simple cache](https://www.chromium.org/developers/design-documents/network-stack/disk-cache/very-simple-backend/): a file for an entry
  and an index that may be stale after a crash. Its authors would put the head into the body's file too.
