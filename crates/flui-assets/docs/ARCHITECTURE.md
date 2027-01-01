# flui-assets architecture

`flui-assets` is the decoded-image cache of FLUI
([ADR-0385](../../../docs/adr/ADR-0385-flui-assets-is-the-decoded-image-cache.md)).
`flui-widgets` resolves `Image::memory`, `Image::file`, `Image::asset` and `Image::network`
through the `ImageCache` each UI runtime keeps
([ADR-0387](../../../docs/adr/ADR-0387-each-ui-runtime-keeps-one-image-cache.md)); nothing
else in the framework loads through it, and it holds no generic asset type. Its public surface
is the crate root:

| Item | What it is |
|------|------------|
| `ImageCache` | The decoded images one owner keeps, one entry per source, and the loads that fill them: `load` and the synchronous probe `get`, each for a `flui_painting::paint::ImageRequest` (what size of a source a load keeps: `full()`, or a `Send + Sync` function of the source's size, its answer clamped to `1..=source`); `ReclaimMemory` gives them back under pressure. |
| `ImageCacheConfig` | The byte budget and the number of decodes at once. |
| `ImageCacheCapability` | The cache of the acquiring widget's UI runtime; `per_runtime` is the provider every host registers. |
| `ImageSource` | What a load reads: an asset key with the bundle that reads it (ADR-0384 §6), a URL with the HTTP client that fetches it (ADR-0386), encoded bytes the application holds, or a local file by its path. |
| `EncodedImage` | Encoded bytes in memory, hashed once and compared by allocation, then by hash, length and content. |
| `LoadServices` | The caller's lanes a load runs on, and the priority it waits at. |
| `LoadPriority`, `SharedPriority` | The level a load waits at for its slots (`Visible`, `Prefetch`), and the handle a caller keeps to change it while its loads wait (ADR-0431). |
| `ImageLoad` | The future one request awaits, answering a `DecodedImage` (the pixels and the source's size); dropping the last one cancels the load. |
| `ImageLoadError`, `ImageLoadErrorKind` | The source a load failed for, and why. |

The crate has six private modules: `capability`, `error`, `image_cache` (the public types),
`image_cache::encoded` (where `EncodedImage` is defined), `image_cache::priority` (the levels and
the votes) and `image_cache::loads` (the LRU, the
pending map, the load and decode slots and the load's run), with `image_cache::ordered_slots`
beneath it.

## Failures

A failed load answers `ImageLoadError`: its source and a kind. An asset or a file answers `NotFound`,
`NotAFile` (never opened), `TooLarge` (refused before it is read whole) or `Io`; a request
`Http` or `HttpStatus`; bytes that do not decode `Decode`; lanes shutting down `LanesRefused`;
a panic in the read, the request, the decode or an `ImageRequest` asked for its size `Panicked`;
and a load the lanes kept dropping
unfinished `Abandoned`. Every waiter of one load gets the same kind with its own source, except
that an `ImageRequest` that panics fails its own waiter alone, and no failure is kept, so a later
request loads again.

The decode asks each joined `ImageRequest` for its size under containment of its own. One that
panics answers `Panicked` with its own message and is left out of the size, and the requests
joined beside it get the decode; when every one panicked the decode stops there, the first
payload is raised into the decode's containment and the later ones are discarded, and each waiter
still answers its own panic. A request joined after the size was chosen never ran, so it is
admitted again after a success or those panics, which were not its own; any other failure is the
source's, and it answers that failure like every waiter. `get` asks the request contained too,
and answers `None` for one that panics. `a_panicking_request_fails_only_its_own_load`,
`every_request_panicking_fails_each_with_its_own`,
`a_late_request_is_not_failed_by_the_panics_before_it`,
`a_decode_error_reaches_every_joined_request_from_one_read` and
`a_request_panicking_against_the_entry_is_contained` (in `tests/sized_entries.rs`) pin this, and
`a_late_waiter_answers_the_sources_failure_and_not_the_requests_panics` (beside `complete` in
`image_cache::loads`) pins a late request after a failure past the size, which no bytes reach.

A waiter's channels, its request and a pending load's cancel signal and parked run are dropped
outside the lock, each under containment of its own: a waker or a request's `Drop` that panics
leaves the rest dropped, and the first panic reaches the caller once all are, in the settled load,
the subscriber that leaves, and the lead its lanes refuse. A departed request whose last clone the
decode drops fails no waiter: its panic is discarded. The cases `a request whose drop panics`,
`a subscriber whose waker panics as it leaves` and `a departed request dropped in the decode`
pin this.

Each poll of the read or the request runs inside `FirstPanic::contain`, and so does the decode,
so a panicking client or decoder fails only its load: it unwinds through neither the lane nor
the request that polls it, and no waiter takes the load over to run it again. The ended future
is dropped under containment too. `a_client_that_panics` (in
`tests/network_load.rs`) calls a client that
panics once for two waiters.

## Network images

A network source is built with the HTTP client that fetches it
(`ImageSource::network(url, &http)`, the host's `HttpCapability` for the `Image` widget,
ADR-0280); this crate links no HTTP stack and keeps no connection pool. A caller without a client
cannot build one: `NetworkImage` answers that case itself. The client drives the request, so the
lane a load runs on needs no async runtime, and a load with no lanes fetches where it is polled.
Each request limits its body to 256 MiB and lets its answer come from what the host keeps on the disk,
an old one first (`Keep::OldFirst`, ADR-0612); `ImageSource::keep` says otherwise for a picture whose
address holds a token.
`tests/network_load.rs` (`decode_error_then_recovery`, `no_lanes`, `error_status`,
`failed_request`, `a_client_that_panics`, `handed_over`) covers recovery after
invalid image bytes, no lanes, an error status, a failed request, a panicking client and a load
handed over to the next request.

## Images in memory and in local files

`ImageSource::memory(EncodedImage)` loads bytes the application already holds: the load reads
nothing, shares the bytes with the decoder without a copy and only decodes. Equal bytes in two
allocations are one image, so two widgets showing one picture decode it once
(`equal_bytes_in_two_allocations_share_one_decode`). `ImageSource::file(path)` reads a local file
through `flui_platform::file::read_bounded`, the reader `DirectoryAssets` uses too: a regular
file only, opened without blocking, refused past `MAX_ENCODED_IMAGE_BYTES` before it is read
whole, one chunk per poll (`a_file_the_reader_refuses_keeps_its_kind`). A file is kept under its
path as given, so one that changes on disk keeps the image decoded first until it is evicted.

## Viewport priority

Load and decode slots are handed out by level, then by admission (ADR-0431): a load one or more of
whose subscribers vote `LoadPriority::Visible` waits ahead of every `Prefetch` load. Each
subscriber casts one vote, as the `SharedPriority` its `LoadServices` named says, or visible
without one, so a cache whose callers name no priority serves in admission order. A
`SharedPriority::set` moves every load still waiting under it, in both queues; a load shared with
a caller that still votes visible stays visible. A slot already held is never taken back, so up to
`LOADS_PER_DECODE_THREAD` prefetch loads holding load slots can finish before a visible load
admitted after them. The `Image` widget starts its priority at `Prefetch` and raises it once its
`RenderImage` is painted (ADR-0431 §2).

`visible_rows_decode_first_after_a_fling_over_ten_thousand_rows` flings over 10 000 rows, a
viewport a frame with a cache extent on each side, and pins the decode order when it stops: the
rows shown, then the rows behind and ahead by admission.
`a_load_waits_at_the_highest_level_its_subscribers_ask_for` pins a demotion another subscriber
outvotes and a promotion of a load already queued.

## KTX2 containers

A `KTX 2.0` container loads like any encoded image (`Image::decode_at`, ADR-0431 §3): at its own
size whatever its requests ask, as its blocks and mip levels for the GPU upload and no pixels
(ADR-0474). An entry is charged the blocks of its levels
(`the_image_cache_charges_a_ktx2_entry_its_blocks`). The `ktx2-software-decode` feature forwards
to `flui-painting`'s, which lets the engine decode `BC7`, `ETC2` and `ASTC 4x4` levels for a
device without the format. `ktx2_assets_decode_on_the_lanes_at_their_own_size` loads one of each
through an asset bundle.

## One entry per source, at the size its requests need

A load is asked with an `ImageRequest`: the size to keep as a function of the source's size,
which is known only once the source has decoded (ADR-0422 §3, §4). The cache keeps one entry
per source, never one per size: the source's largest decode as a `DecodedImage` (the pixels and
the source's size) and, while that decode is below the source, the encoded bytes it was decoded
from. Those bytes count against the budget beside the pixels and go first: an entry is kept with
its bytes only when they fit beside every entry already kept, and otherwise without them, so they
never evict another entry; entries are evicted, least recently used first, only to make room for
its pixels. Memory pressure takes the bytes from every entry before it evicts one. A load admitted before a reclaim keeps no bytes when it settles, since
an upgrade holds a share of the bytes the reclaim took from its entry. A source in memory keeps
none, since its key holds its bytes already, and the key's bytes are charged once per entry.

- **A hit.** A request whose size, asked of the entry's source size on the requesting thread
  outside the lock, the entry covers on both axes answers at once, reads nothing and makes the
  entry most recently used; a `get` or a `load` the entry does not cover leaves its place.
- **One load per source.** Every request for a source joins its one load in flight. The decode
  asks each joined request still waiting for its size once the source has decoded, on the
  compute lane and outside the lock, and keeps the per-axis largest; a subscriber that left takes
  its request out first. A request joined after that is admitted again once the load succeeds or
  fails on the panics of every request that sized it ("Failures"), and is served by the entry or
  starts the next load.
- **An upgrade.** A request larger than the entry starts a load that decodes the kept bytes,
  with no read, or reads the source again once pressure or the budget dropped them. It keeps at
  least the entry's size on each axis, so every request the entry covered stays covered. Since a
  source has one load in flight, it has at most one upgrade. An upgrade that fails answers its
  error to its waiters and leaves the entry in place, still served to every request it covers.
- **Another source size.** An upgrade whose source now answers another size (a file rewritten, a
  URL that answers another image) keeps the entry and answers it, as an entry keyed by its path
  or URL already does until it is evicted.

`tests/sized_entries.rs` pins this (`a_request_keeps_the_size_it_answers`,
`joined_requests_decode_once_at_their_largest`, `a_covered_request_loads_nothing`,
`an_upgrade_decodes_from_the_kept_bytes`, `an_upgrade_after_pressure_reads_again`,
`pressure_during_an_upgrade_keeps_its_bytes_out`,
`one_upgrade_in_flight_and_the_late_request_upgrades_after_it`,
`a_request_late_for_every_upgrade_is_still_served`,
`a_request_that_left_does_not_size_the_decode`, `a_failed_upgrade_keeps_the_entry`,
`an_upgrade_of_another_source_size_keeps_the_entry`,
`an_upgrade_keeps_the_size_of_the_entry_on_the_other_axis`,
`the_budget_counts_the_kept_bytes`, `kept_bytes_never_evict_another_entry`,
`a_decode_of_the_whole_source_keeps_no_bytes`, `a_decode_over_the_budget_evicts_nothing`,
`pressure_drops_the_bytes_of_every_entry_from_the_total`,
`a_source_in_memory_is_charged_its_bytes_once`, `a_hit_moves_only_the_entry_it_serves`).

## Decoded images are kept, shared and cancelled by their cache

Each cache keeps the decoded images of its loads in its own LRU, one entry per source, bounded by
the bytes each entry holds (its pixels with a gain map's samples, `Image::held_bytes`, the encoded
bytes it keeps, and a memory source's key bytes) (`ImageCacheConfig::budget`; 256 MiB, 64 MiB on Android, iOS and the web); an entry
whose pixels and key bytes alone pass the budget is handed to its waiters and not kept.
`get` is the synchronous probe a frame makes before it starts a load: it answers the entry when
the entry covers the request.
There is no process-wide image cache, so equal sources in two caches are two
images (ADR-0250). Each UI runtime keeps one, made by `ImageCacheCapability::per_runtime` at
its first acquisition and kept in `ProviderContext::runtime_cache`, so the runtime trims it
under memory pressure before any subscriber hears the notice and ends it when it retires
(ADR-0387). Images and loads are kept under the source's identity: the encoded bytes, the path,
the asset key with the `AssetAuthority` of the source's bundle, or the URL with the
`HttpAuthority` of the source's client. So two clients answering different images at one URL never
share a decoded image or a load (ADR-0280 §6), nor do two bundles holding different images under
one key (ADR-0384 §6). The key holds no client and no bundle, so a kept image keeps neither alive;
a source in memory keeps its encoded bytes, which count against the budget beside the pixels.

A load runs on the `LoadServices` its first request hands it: lanes (an
`Arc<dyn flui_platform::executor::Executor>`, the UI runtime's for the `Image`
widget): read or fetched on the IO lane, decoded on the compute lane.
The cache starts no runtime or thread (ADR-0279). With no lanes, or lanes
refusing it for want of room, the load runs inside the requesting `ImageLoad`,
on the thread that polls it; lanes shutting down answer `LanesRefused`.

A request for a source already loading joins that load. The load is the
cache's: every `ImageLoad` waiting on it is a subscriber, and only when the
last one is dropped is the pending entry removed, its ticket cancelled and its
cancel signal sent, which the load sees before its next step. An HTTP request is
dropped at once. A bundle or a file source reads a file in chunks with a yield between them
(`flui_platform::file::read_bounded`), so
the read stops at the next chunk. A load cancelled before its bytes are ready
never asks for a decode slot, and a decode that has not started never runs. The
ticket's allocation is the load's identity: a load finishing after its entry was
abandoned or replaced compares tickets and leaves the newer entry alone.

A load that ends without an outcome, because the request it ran in left or its
lanes shut down and dropped it, closes its waiters, and each admits itself again:
the first becomes the new lead, on its own lanes, at most four times before it answers
`Abandoned`. A panic is answered where it happens (see "Failures"), not taken over.

Decodes run at most `ImageCacheConfig::decode_threads` at once (half the cores, at most four),
never on the IO lane. A compute lane with no room is waited for through
`Executor::room`, and the decode spawned again once it has room; a compute
lane whose workers could not start hands the decode back to where the load runs;
lanes shutting down, by refusing the decode or dropping it unrun,
close the load unsettled for a waiter on other lanes to take over. At admission,
on the calling thread and under the lock that assigns its order, a load reserves
one of four load slots per decode thread. A load bound for lanes is admitted when
it is requested; a load with no lanes runs only while its request polls it, so it
is admitted at its first poll: loads a caller holds unpolled keep no slot from
the one it awaits, and open no entry that a request for the same source would
wait on with nobody driving it. A load bound for lanes is spawned on their IO
lane only once it holds its slot: a queued one is a start the slot queue calls,
on the thread that freed the slot, so loads waiting for a slot spend none of
the IO lane's admission window and other IO work is never refused for them. If
the lanes have no room by then, the run is parked and every subscriber told; the
first one polled claims it and drives it where it is polled; if they are shutting down, the lead
answers `LanesRefused` and the rest take the load over. A load
waits for its slot before it reads and holds it until its decode
returns, so the reads in flight and the encoded bytes waiting to decode are
bounded by count, and each read by size: a response body by `MAX_ENCODED_IMAGE_BYTES`, an asset
or a file by the same 256 MiB (`an_oversized_file_is_refused_before_it_is_read`,
`a_file_the_reader_refuses_keeps_its_kind`), refused before more than that is buffered; bytes
already in memory are read by nothing, and their decode is bounded by `MAX_DECODED_IMAGE_BYTES`.
The bundle and a file source read only a regular file and open it without blocking (ADR-0384
§2), so a FIFO or a
device cannot hold the shared IO lane. Once its bytes are read it asks for a decode
slot. Both slot queues serve by the load's level, then by admission ("Viewport
priority"): a load slot goes to the earliest-admitted waiter of the higher level, and
a decode slot to the earliest-admitted load of the higher level
whose bytes are ready; a load still fetching holds none,
so a ready load admitted later decodes first rather than leaving the decoder idle
behind a slow response. Strict admission order would be head-of-line blocking:
one stalled request would stop every visible image behind it. A load abandoned
while it waited for either slot skips the decode and frees its load slot.

One `CrossThreadMutex` (ADR-0418) guards the cache and the pending map: a request
admits its load on the thread that calls the cache, and the load settles its entry
on the lane that runs it. The slot queues lock the same way, since a slot is freed
on whichever lane drops it. Senders are completed, cancel
signals sent, loads spawned and evicted pixels freed after it is released: lanes
that refuse a load drop it inside `spawn_io`, and that drop settles its entry
through the same lock.

Under memory pressure the cache first drops the encoded bytes every entry keeps, then trims
entries to half the budget
(moderate) or drops them all (critical); loads in flight run on, and settle without the encoded
bytes they decoded.

`asset_images_share_their_runtimes_cache_until_memory_pressure` (in `flui-widgets`) pins one
cache per UI runtime and the runtime trimming it.
`tests/image_load.rs` (`budget_evicts_the_least_recently_used_image`,
`an_image_over_the_budget_is_returned_but_not_kept`,
`moderate_pressure_trims_to_half_the_budget`, `critical_pressure_drops_every_image`)
pins byte eviction, the over-budget image and both pressure levels, and its
lane and cancellation tests (`loads_on_the_given_lanes`,
`a_request_that_leaves_does_not_cancel_the_load_for_the_rest`,
`a_load_whose_request_left_is_taken_over`,
`a_cancelled_load_never_reaches_the_decoder`, and their siblings) pin the
lanes, sharing, handover and cancellation.
`an_image_request_lives_exactly_as_long_as_someone_waits_for_it` pins coalescing
onto one HTTP connection, which stays open while one waiter remains and closes
when the last is dropped. The separate `image_decode_scheduling` target, which
registers real decoder hooks, runs
`decodes_leave_the_io_lane_free` (a decode waits for a task on the IO lane's only
worker) and
`abandoned_loads_never_decode_and_do_not_delay_a_live_one` (one decode thread:
five loads abandoned behind a running decode never decode, and the live load
queued after them decodes next) and
`decode_slots_go_to_the_earliest_admitted_ready_load` (with the decoder free,
a file load decodes while an earlier network load still fetches; with both
waiting behind a running decode, the earlier-admitted network load goes first)
and `loads_past_admission_are_bounded_by_count` (one decode thread: while a
decode holds its slot only three more requests go out, and the next starts
when it returns).
In `tests/network_load.rs`, `spawned_once_its_slot_is_freed`, `no_room_leads_here`,
`shutting_down_refuses_the_lead` and `shutting_down_refuses_a_long_queue_in_turn`
pin slot queueing (one decode
thread: six held loads put four tasks on the IO lane, a freed slot spawns the
next; lanes with no room park the run for the subscriber polled first, even
when the lead is never polled again; lanes shutting down refuse only the lead,
and a long queue of them is refused in turn on a small stack).

A network image's request carries `HttpRequest`'s default deadline (two minutes,
body included), so a server that drips one byte at a time cannot hold a load
slot forever, and its 256 MiB body limit; the host's built-in client also gives
up on a connection and on a silent response after 30 seconds.

Every image decode reads the header first and refuses an
image whose pixels would pass 256 MiB (128 MiB on Android, iOS and the
web) at their stored depth: four bytes a pixel as RGBA8, eight as the `Rgba16Float`
copy of an HDR image or one its profile makes wider than sRGB, which is refused before
that copy is allocated; a JPEG's gain map is decoded only into what its base leaves. This is also the decoder's allocation limit: an image that compresses
small but decodes huge fails with a typed error instead of allocating. With at
most four decodes at once, their transient memory stays a few times that.
`decoded_pixels_are_bounded_before_decoding` decodes a header that declares
too many pixels.
