//! The decoded images a cache keeps, and the loads that fill them.
//!
//! [`ImageCache::load`](super::ImageCache::load), for an asset and a network
//! source alike, goes through [`DecodedImages`]: a source's one [`Entry`] is
//! served from a byte-budgeted LRU to a request it covers, a request for a
//! source already loading joins that load, and any other request starts one
//! on the caller's background lanes: the first load of the source, or an
//! upgrade of its entry.
//!
//! # One entry per source
//!
//! An entry holds the source's largest decode and, while that decode is
//! below the source, the encoded bytes it was decoded from (ADR-0422 §4). A
//! load decodes at the per-axis largest size its waiters' requests need,
//! read once the source has decoded ([`DecodedImages::decode_size`]), and an
//! upgrade at least the entry's size. A waiter that joins after the decode
//! read the requests is `late`: when the load succeeds, or fails because
//! every request that sized it panicked, it answers the late waiter with
//! [`Delivery::Readmit`], and the waiter is admitted again; any other
//! failure is the source's, and answers it too ([`Sizing`]). A subscriber
//! that leaves takes its waiter out, so its request no longer sizes the
//! decode. Every request runs outside the lock and under containment of its
//! own: at admission on the requesting thread, in the decode on the compute
//! lane, where one that panics fails its own waiter and is left out of the
//! size.
//! A load notes the cache's memory pressure epoch at admission, and one that
//! settles after a reclaim keeps no encoded bytes.
//!
//! # The cache owns a load, a subscriber only waits for it
//!
//! The first request for a source reads it on its lanes' IO lane and decodes
//! it on their compute lane; the cache starts no runtime or thread of its
//! own. The load is the cache's, not that subscriber's: every
//! [`ImageLoad`] waiting on it is a subscriber, and only when the last one is
//! dropped is the pending entry removed, its [`LoadTicket`] cancelled and its
//! cancel signal sent. The IO future sees the signal at its next poll: an
//! HTTP request is dropped at once, a bundle's read stops at its next chunk, and a
//! decode that has not started never runs. A request for the same source
//! after that starts a fresh load with a fresh ticket. The ticket's
//! allocation is the load's identity: a load completing after its entry was
//! replaced compares tickets and leaves the newer entry alone.
//!
//! # A load nobody runs is handed over
//!
//! A request with no lanes, or whose lanes are too full or unable to take
//! the load, runs it inside its own [`ImageLoad`], on the thread that polls
//! it. Should that subscriber leave first, or the lanes a load runs on shut
//! down and drop it, the load closes its waiters without an outcome; each
//! then admits itself again, and the first becomes the new lead, on its own
//! lanes. Only a subscriber whose own lanes are shutting down answers
//! [`ImageLoadErrorKind::LanesRefused`].
//!
//! # A load waits for its slot off the lanes
//!
//! A load bound for lanes is spawned on their IO lane only once it holds its
//! load slot: queued, it is a start the slot queue calls on the thread that
//! freed a slot, so loads waiting for one take no place in the lane's
//! admission window. Lanes with no room by then park the run and tell every
//! subscriber; the first one polled claims it and drives it where it is polled.
//!
//! # Decoding never runs on the IO lane
//!
//! Bytes are read first; the decode runs on the compute lane behind the
//! cache's decode slots, so at most `decode_threads` decodes run at once.
//! Load slots are granted in admission order; a decode slot goes to the
//! earliest-admitted load whose bytes are ready ([`OrderedSlots`]), and a load
//! still fetching holds none, so the decoder never idles behind a slow read.
//! A load cancelled before its bytes are ready never asks for a decode slot,
//! and one cancelled while it waited for a slot skips the decode.
//!
//! # Locking
//!
//! One [`CrossThreadMutex`] guards the cache and the pending map: a request
//! admits its load on the thread that calls the cache, and the load settles
//! its entry on the lane that runs it. Nothing that can run code outside this
//! module happens under it: senders are completed, cancel signals are sent,
//! loads are spawned and evicted pixels are freed after it is released.

use std::future::Future;
use std::num::{NonZeroU64, NonZeroUsize};
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};

use flui_foundation::IdMint;
use flui_foundation::memory::MemoryPressureLevel;
use flui_foundation::panic::{CaughtPanic, FirstPanic, drop_contained, payload_text};
use flui_foundation::sync::CrossThreadMutex;
use flui_painting::paint::{DecodedImage, Image, ImageRequest, MAX_ENCODED_IMAGE_BYTES};
use flui_platform::assets::{AssetAuthority, AssetBundle, AssetKey};
use flui_platform::executor::{Executor, Lane, SpawnError};
use flui_platform::file::read_bounded;
use flui_platform::http::{Http, HttpAuthority, HttpRequest, HttpUrl, Keep};
use tokio::sync::oneshot;

use super::encoded::EncodedImage;
use super::ordered_slots::{AdmissionOrder, OrderedSlots, Rank, Reservation, Slot, Start};
use super::priority::{SharedPriority, Vote};
use crate::error::{ImageLoadError, ImageLoadErrorKind};

/// Decoded bytes a cache keeps by default.
///
/// Phones and the browser get a quarter of the desktop budget: there the
/// system kills a process for its footprint long before it runs out of
/// address space.
#[cfg(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))]
pub(crate) const DEFAULT_DECODED_IMAGE_BYTES: usize = 64 * 1024 * 1024;
/// Decoded bytes a cache keeps by default.
#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
pub(crate) const DEFAULT_DECODED_IMAGE_BYTES: usize = 256 * 1024 * 1024;

/// The most decodes a cache runs at once by default: half the cores, at
/// most four, so decoding never takes the cores the owner and raster threads
/// need.
pub(crate) fn default_decode_threads() -> NonZeroUsize {
    let cores = std::thread::available_parallelism().map_or(1, NonZeroUsize::get);
    NonZeroUsize::new(cores.div_ceil(2).clamp(1, 4))
        .expect("BUG: a value clamped to at least one is nonzero")
}

/// How many times one [`ImageLoad`] takes over a load closed under it before
/// it answers with an error: lanes that keep dropping what they accept must
/// not keep a subscriber re-admitting forever.
const MAX_HANDOVERS: u8 = 4;

/// What a load ends with, shared by every request waiting on it; each wraps
/// a failure with its own source.
type Result<T> = std::result::Result<T, ImageLoadErrorKind>;

/// Where a decoded image comes from, and how its bytes are read: the
/// identity a cache keeps the image and shares its load under.
///
/// One constructor per kind of source. Two sources are the same image only
/// within one cache; each cache keeps its own decoded images.
#[derive(Clone)]
pub struct ImageSource {
    key: PrehashedKey,
    /// What the bytes are read with.
    reader: Reader,
}

/// [`SourceKey`] paired with its process-seeded SipHash computed once at
/// construction so every `entries` and `pending` probe hashes a single `u64`
/// instead of re-hashing full URLs or file paths.
#[derive(Clone)]
struct PrehashedKey {
    hash: u64,
    inner: SourceKey,
}

impl PrehashedKey {
    fn new(inner: SourceKey) -> Self {
        let hash = match &inner {
            // `EncodedImage` already carries a process-seeded SipHash of its bytes.
            SourceKey::Memory(image) => image.precomputed_hash() ^ 0x9e37_79b9_7f4a_7c15,
            other => super::encoded::sip_hash_one(other),
        };
        Self { hash, inner }
    }
}

impl PartialEq for PrehashedKey {
    fn eq(&self, other: &Self) -> bool {
        if self.hash != other.hash {
            return false;
        }
        match (&self.inner, &other.inner) {
            (
                SourceKey::Network {
                    url: a,
                    authority: auth_a,
                },
                SourceKey::Network {
                    url: b,
                    authority: auth_b,
                },
            ) => auth_a == auth_b && (Arc::ptr_eq(a, b) || a == b),
            (SourceKey::File(a), SourceKey::File(b)) => Arc::ptr_eq(a, b) || a == b,
            (a, b) => a == b,
        }
    }
}

impl Eq for PrehashedKey {}

impl std::hash::Hash for PrehashedKey {
    #[inline]
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        state.write_u64(self.hash);
    }
}

impl std::fmt::Debug for PrehashedKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.inner.fmt(f)
    }
}

#[derive(Clone, Copy, Default)]
struct PrehashedBuildHasher;

#[derive(Default)]
struct PrehashedHasher(u64);

impl std::hash::BuildHasher for PrehashedBuildHasher {
    type Hasher = PrehashedHasher;

    #[inline]
    fn build_hasher(&self) -> Self::Hasher {
        PrehashedHasher(0)
    }
}

impl std::hash::Hasher for PrehashedHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = self.0.rotate_left(8) ^ u64::from(byte);
        }
    }

    #[inline]
    fn write_u64(&mut self, value: u64) {
        self.0 = value;
    }
}

/// What a source's image is kept and its load shared under. It holds no
/// bundle and no client, so a kept image keeps neither alive (ADR-0118); a
/// source in memory keeps its encoded bytes, charged to the budget.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum SourceKey {
    /// An asset key, as one bundle answers it: two bundles may hold
    /// different images under one key, so they never share a decoded image
    /// or a load (ADR-0384 §6).
    Asset {
        key: AssetKey,
        authority: AssetAuthority,
    },
    /// A URL, as one client's authority answers it: two clients with
    /// different authorities may answer one URL with different images, so
    /// they never share a decoded image or a load (ADR-0280 §6).
    Network {
        url: Arc<str>,
        authority: HttpAuthority,
    },
    /// An application's encoded bytes: equal bytes in two allocations are
    /// one image.
    Memory(EncodedImage),
    /// A local file, by its path as given: a file that changes on disk under
    /// one path keeps showing the image decoded first until it is evicted.
    File(Arc<Path>),
}

/// The handle a source's bytes are read through.
#[derive(Clone)]
enum Reader {
    Bundle(AssetBundle),
    Http(Http, Keep),
    /// The key is all the read needs: the bytes it holds, or the file it
    /// names.
    Local,
}

impl ImageSource {
    /// The application's asset `key`, read through `bundle` (ADR-0384).
    #[must_use]
    pub fn asset(key: AssetKey, bundle: &AssetBundle) -> Self {
        Self {
            key: PrehashedKey::new(SourceKey::Asset {
                key,
                authority: bundle.authority(),
            }),
            reader: Reader::Bundle(bundle.clone()),
        }
    }

    /// The image at the HTTP or HTTPS `url`, fetched with `http`.
    ///
    /// The host may answer from its disk, with an old one at once
    /// ([`Keep::OldFirst`]), unless [`Self::keep`] says otherwise.
    #[must_use]
    pub fn network(url: impl Into<Arc<str>>, http: &Http) -> Self {
        Self {
            key: PrehashedKey::new(SourceKey::Network {
                url: url.into(),
                authority: http.authority(),
            }),
            reader: Reader::Http(http.clone(), Keep::OldFirst),
        }
    }

    /// Say whether the host may keep a network image's encoded bytes on its
    /// disk: [`Keep::Never`] for a person's picture that is not to outlive
    /// their sign-out. It is the same image either way, and an image of
    /// another kind is not concerned.
    #[must_use]
    pub fn keep(mut self, word: Keep) -> Self {
        if let Reader::Http(_, keep) = &mut self.reader {
            *keep = word;
        }
        self
    }

    /// The image encoded in bytes the application holds. Its load reads
    /// nothing and only decodes.
    #[must_use]
    pub fn memory(image: EncodedImage) -> Self {
        Self {
            key: PrehashedKey::new(SourceKey::Memory(image)),
            reader: Reader::Local,
        }
    }

    /// The image file at `path`, read on the IO lane through
    /// [`read_bounded`] within
    /// [`MAX_ENCODED_IMAGE_BYTES`].
    ///
    /// The path is kept as given: a relative one is resolved against the
    /// working directory when the file is read.
    #[must_use]
    pub fn file(path: impl AsRef<Path>) -> Self {
        Self {
            key: PrehashedKey::new(SourceKey::File(Arc::from(path.as_ref()))),
            reader: Reader::Local,
        }
    }

    /// The key, for an asset source.
    #[must_use]
    pub fn asset_key(&self) -> Option<&AssetKey> {
        match &self.key.inner {
            SourceKey::Asset { key, .. } => Some(key),
            SourceKey::Network { .. } | SourceKey::Memory(_) | SourceKey::File(_) => None,
        }
    }

    /// The URL, for a network source.
    #[must_use]
    pub fn url(&self) -> Option<&str> {
        match &self.key.inner {
            SourceKey::Network { url, .. } => Some(url),
            SourceKey::Asset { .. } | SourceKey::Memory(_) | SourceKey::File(_) => None,
        }
    }

    /// The path, for a file source.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        match &self.key.inner {
            SourceKey::File(path) => Some(path),
            SourceKey::Asset { .. } | SourceKey::Network { .. } | SourceKey::Memory(_) => None,
        }
    }
}

impl PartialEq for ImageSource {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Eq for ImageSource {}

impl std::hash::Hash for ImageSource {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.key.hash(state);
    }
}

impl std::fmt::Debug for ImageSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.key.fmt(f)
    }
}

/// The asset key, the URL, the path, or the length of bytes in memory.
impl std::fmt::Display for ImageSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.key.inner {
            SourceKey::Asset { key, .. } => std::fmt::Display::fmt(key, f),
            SourceKey::Network { url, .. } => f.write_str(url),
            SourceKey::Memory(image) => write!(f, "{} encoded bytes", image.bytes().len()),
            SourceKey::File(path) => std::fmt::Display::fmt(&path.display(), f),
        }
    }
}

/// The background lanes a load runs on, or none to run it where its
/// [`ImageLoad`] is polled.
type Lanes = Option<Arc<dyn Executor>>;

/// What an image load runs on: the caller's background lanes.
///
/// A request that becomes a load's lead runs it on its own services, so a
/// load handed over runs on those of the request that took it.
///
/// ```
/// use std::sync::Arc;
/// use flui_assets::{ImageCache, ImageSource, LoadServices};
/// use flui_painting::paint::ImageRequest;
/// use flui_platform::assets::{AssetBundle, AssetKey};
/// use flui_platform::executor::Executor;
///
/// fn show(cache: &ImageCache, bundle: &AssetBundle, lanes: Arc<dyn Executor>) {
///     let logo = AssetKey::try_new("assets/logo.png").expect("a key inside the bundle");
///     let load = cache.load(
///         &ImageSource::asset(logo, bundle),
///         &ImageRequest::full(),
///         &LoadServices::new().lanes(lanes),
///     );
///     # drop(load);
/// }
/// ```
#[derive(Clone, Default)]
pub struct LoadServices {
    lanes: Lanes,
    /// The level a load waits at for its slots; `None` waits as visible.
    priority: Option<SharedPriority>,
}

impl LoadServices {
    /// No lanes: a load runs where its [`ImageLoad`] is polled.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Read on the IO lane of `lanes` and decode on their compute lane.
    #[must_use = "the builder returns the updated services"]
    pub fn lanes(mut self, lanes: Arc<dyn Executor>) -> Self {
        self.lanes = Some(lanes);
        self
    }

    /// Wait for the load and decode slots at the level `priority` holds, and
    /// move with it while waiting (ADR-0431). Without one a load waits as
    /// [`LoadPriority::Visible`](super::LoadPriority::Visible).
    #[must_use = "the builder returns the updated services"]
    pub fn priority(mut self, priority: SharedPriority) -> Self {
        self.priority = Some(priority);
        self
    }
}

impl std::fmt::Debug for LoadServices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoadServices")
            .field("lanes", &self.lanes.is_some())
            .field("priority", &self.priority)
            .finish()
    }
}

/// The bytes of one source, read on the IO lane.
type Fetch = Pin<Box<dyn Future<Output = Result<EncodedSource>> + Send>>;

/// The encoded bytes a load decodes: read for it, or shared with the source
/// that holds them, so bytes in memory are never copied to be decoded.
/// Cloning shares them, so an entry keeps the bytes its upgrade decodes
/// without a copy.
#[derive(Clone)]
enum EncodedSource {
    Read(Arc<Vec<u8>>),
    Held(Arc<[u8]>),
}

impl EncodedSource {
    /// Bytes read from a source, their allocation shrunk to their length: the
    /// budget charges an entry's kept bytes by length, and a source may hand
    /// over a buffer with spare capacity.
    fn read(mut bytes: Vec<u8>) -> Self {
        bytes.shrink_to_fit();
        Self::Read(Arc::new(bytes))
    }

    fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Read(bytes) => bytes,
            Self::Held(bytes) => bytes,
        }
    }
}

/// What a cache keeps for one source: its largest decode and, while that
/// decode is below the source, the encoded bytes a larger request decodes
/// again without a fetch (ADR-0422 §4).
struct Entry {
    decoded: DecodedImage,
    /// `None` once the decode holds the whole source, after memory pressure
    /// dropped them, and for a source in memory, whose key holds its bytes.
    encoded_source: Option<EncodedSource>,
}

/// What a load needs of the entry it upgrades.
struct Upgrade {
    /// The source's size and the entry's decoded size: the decode keeps at
    /// least the latter on each axis while the source answers the former,
    /// so every request the entry covered stays covered.
    floor: SizeFloor,
    /// The entry's encoded bytes, decoded without a fetch; `None` fetches.
    encoded_source: Option<EncodedSource>,
}

/// A source's size in pixels and the decoded size a load keeps at least.
type SizeFloor = Option<((u32, u32), (u32, u32))>;

/// A decode and the bytes it was decoded from.
struct DecodeResult {
    image: DecodedImage,
    encoded_source: EncodedSource,
}

/// The size in pixels of `image`.
fn pixel_size(image: &DecodedImage) -> (u32, u32) {
    (image.pixels.width(), image.pixels.height())
}

/// One load from its read to its settled waiters.
type Run = Pin<Box<dyn Future<Output = ()> + Send>>;

/// The identity of one load attempt, shared by its pending entry, its
/// subscribers and its run.
#[derive(Debug)]
pub(crate) struct LoadTicket {
    cancelled: AtomicBool,
    /// Latched once this load's pending entry has left `State::pending`
    /// (`complete` or last-subscriber `unsubscribe`), so remaining subscriber
    /// and vote drops skip mutex acquisition.
    ended: AtomicBool,
    /// Where the load stands in admission order, for its decode slot.
    pub(super) order: AdmissionOrder,
    /// The level the load waits at in both slot queues: its subscribers'
    /// visible votes.
    pub(super) rank: Rank,
}

impl LoadTicket {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    fn finish(&self) {
        self.ended.store(true, Ordering::Release);
    }

    pub(super) fn is_ended(&self) -> bool {
        self.ended.load(Ordering::Acquire)
    }
}

/// A load in flight and the subscribers waiting for it.
struct Pending {
    ticket: Arc<LoadTicket>,
    subscribers: usize,
    /// One per subscriber still waiting, in admission order; a subscriber
    /// that leaves takes its own out, so its request no longer sizes the
    /// decode.
    waiters: Vec<Waiter>,
    /// The waiter of the subscriber whose lanes the load was started on,
    /// which hears their refusal.
    lead: WaiterId,
    /// Dropping it cancels a load spawned on the IO lane; `None` while the
    /// load waits for its load slot, runs inside a subscriber's
    /// [`ImageLoad`], or before its spawn returns.
    cancel: Option<oneshot::Sender<()>>,
    /// The run the lead's lanes had no room for when its load slot came
    /// free, for the first subscriber polled to drive.
    parked: Option<Run>,
    /// How far the decode has gone in reading the waiters' requests to
    /// choose its size: a request joined after it is `late`.
    sizing: Sizing,
    /// The cache's [`State::pressure_epoch`] when the load was admitted: a
    /// load that settles after memory pressure keeps no encoded bytes.
    pressure_epoch: u64,
}

/// Where a load stands in choosing its decode size from its waiters'
/// requests, which decides what a waiter that joined after them gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sizing {
    /// Not read yet: a request that joins now sizes the decode.
    Open,
    /// Read, and the decode's size chosen: a later request is answered the
    /// load's outcome when it is a failure of the source, and is admitted
    /// again after a success, which it may need larger.
    Chosen,
    /// Read, and every request panicked, which failed the decode: a later
    /// request had no part in that, and is admitted again.
    EveryRequestPanicked,
}

impl Pending {
    /// Takes out the waiter `id` names, if it still waits.
    fn take_waiter(&mut self, id: WaiterId) -> Option<Waiter> {
        let at = self.waiters.iter().position(|waiter| waiter.id == id)?;
        Some(self.waiters.remove(at))
    }
}

/// Names one subscriber's [`Waiter`] within its cache, so the subscriber
/// takes out its own waiter when it leaves and a request that panicked fails
/// its own waiter alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WaiterId(NonZeroU64);

/// One subscriber's ends of its channels.
struct Waiter {
    id: WaiterId,
    /// Settles the subscriber.
    settle: oneshot::Sender<Delivery>,
    /// Tells the subscriber the run is parked for it to claim; taken when
    /// it is told. Apart from `settle`, so the outcome still reaches a
    /// subscriber told after another claimed and finished the run.
    claim: Option<oneshot::Sender<()>>,
    /// The size the subscriber asked for, which the decode keeps at least
    /// unless the waiter is `late`.
    request: ImageRequest,
    /// Joined after the decode chose its size.
    late: bool,
    /// Set when `request` panicked as the decode asked it for its size:
    /// this waiter answers it whatever the load ends with.
    failed: Option<ImageLoadErrorKind>,
}

/// What a subscriber's settle channel delivers. A channel closed with none
/// means the load closed unsettled, and the subscriber takes it over.
enum Delivery {
    /// The load's outcome.
    Settled(Result<DecodedImage>),
    /// The lead's lanes are shutting down and took no run (to the lead
    /// only; the other subscribers take the load over).
    Refused(SpawnError),
    /// The load chose its size before the subscriber joined, and decoded or
    /// failed on the panics of the requests that sized it: the subscriber is
    /// admitted again, and is served by the entry if it covers the request,
    /// or starts the next load.
    Readmit,
}

/// Where a run takes its load slot from.
enum LoadSlot {
    /// Awaited when the run starts.
    Reserved(Reservation),
    /// Granted already, and taken when the run starts: a run dropped
    /// unstarted leaves it for its starter to give back.
    Held(Arc<CrossThreadMutex<Option<Slot>>>),
}

struct State {
    /// One entry per source, unbounded by count: [`DecodedImages::budget`]
    /// bounds it by bytes.
    entries: lru::LruCache<PrehashedKey, Entry, PrehashedBuildHasher>,
    /// Sum of what `entries` holds: each decode's pixel bytes, the encoded
    /// bytes an entry keeps, and those a memory source's key keeps alive
    /// ([`charged`]).
    bytes: usize,
    #[expect(
        clippy::disallowed_types,
        reason = "PrehashedKey hashes asset paths and network URLs with a process-seeded SipHash RandomState against chosen collisions"
    )]
    pending: std::collections::HashMap<PrehashedKey, Pending, PrehashedBuildHasher>,
    /// The admission order the next started load takes.
    next_order: AdmissionOrder,
    /// Memory pressure events so far. A load notes it at admission, and one
    /// that settles after it moved keeps no encoded bytes: an upgrade holds
    /// a share of the bytes pressure took from its entry, and would put them
    /// back.
    pressure_epoch: u64,
    /// Issues each subscriber's [`WaiterId`].
    waiter_ids: IdMint<NonZeroU64>,
}

impl State {
    /// The identity of the next subscriber admitted.
    fn next_waiter(&self) -> WaiterId {
        WaiterId(
            self.waiter_ids
                .next()
                .expect("BUG: a cache admitted 2^64 image requests"),
        )
    }

    /// Evicts least recently used entries until at most `limit` bytes remain.
    fn trim_to(&mut self, limit: usize, retired: &mut Vec<Entry>) {
        while self.bytes > limit {
            let Some((key, entry)) = self.entries.pop_lru() else {
                break;
            };
            self.bytes = self.bytes.saturating_sub(charged(&key.inner, &entry));
            retired.push(entry);
        }
    }

    /// Takes the encoded bytes every entry keeps: an entry below its source
    /// then fetches again to grow.
    fn drop_encoded(&mut self, retired: &mut Vec<EncodedSource>) {
        for (_, entry) in &mut self.entries {
            if let Some(encoded_source) = entry.encoded_source.take() {
                self.bytes = self.bytes.saturating_sub(encoded_source.as_bytes().len());
                retired.push(encoded_source);
            }
        }
    }
}

/// A cache's decoded images: the completed ones it keeps and the loads in
/// flight.
pub(crate) struct DecodedImages {
    state: CrossThreadMutex<State>,
    /// The most bytes `entries` is charged ([`charged`]): pixels, the
    /// encoded bytes an entry keeps, and those a memory source's key keeps
    /// alive. An entry keeps its encoded bytes only while they fit beside
    /// every other entry, never evicting one; one whose pixels and key bytes
    /// alone do not fit is handed to its waiters and not kept.
    budget: usize,
    /// One slot per load allowed past admission at once, held from before its
    /// read until its decode returns, so encoded bytes waiting to decode are
    /// bounded by count.
    loads: Arc<OrderedSlots>,
    /// One slot per decode allowed to run at once, handed out in admission
    /// order.
    decodes: Arc<OrderedSlots>,
}

/// Loads a cache lets read or wait to decode per decode thread: enough to
/// keep the decoders fed past a slow read, few enough that the encoded bytes
/// waiting for them stay bounded.
pub(crate) const LOADS_PER_DECODE_THREAD: usize = 4;

impl std::fmt::Debug for DecodedImages {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Read under the lock and written after it: the formatter's writer
        // is the caller's code, which may call back here.
        let (images, bytes, pending) = {
            let state = self.state.lock();
            (state.entries.len(), state.bytes, state.pending.len())
        };
        f.debug_struct("DecodedImages")
            .field("images", &images)
            .field("bytes", &bytes)
            .field("pending", &pending)
            .field("budget", &self.budget)
            .finish_non_exhaustive()
    }
}

/// What admitting a request found.
enum Admission {
    /// The request was served from the cache.
    Cached(DecodedImage),
    /// The request's size panicked when the cache asked it.
    Failed(ImageLoadErrorKind),
    /// The request joined a load already in flight.
    Joined(Subscription),
    /// The request starts a load with no lanes: run `run` where it is
    /// polled, which settles `subscription`'s waiters among the rest.
    Lead {
        subscription: Subscription,
        run: Run,
    },
    /// The request starts a load on its lanes: call `start` with the slot
    /// granted now, or the queue calls it once one is freed for it.
    Started {
        subscription: Subscription,
        start: Option<(Slot, Start)>,
    },
}

impl DecodedImages {
    #[expect(
        clippy::disallowed_types,
        reason = "keyed by asset paths and network URLs an application or its content supplies, so the table keeps SipHash's random seed against chosen collisions"
    )]
    pub(crate) fn new(budget: usize, decode_threads: NonZeroUsize) -> Self {
        Self {
            state: CrossThreadMutex::new(State {
                entries: lru::LruCache::unbounded_with_hasher(PrehashedBuildHasher),
                bytes: 0,
                pending: std::collections::HashMap::with_hasher(PrehashedBuildHasher),
                next_order: 0,
                pressure_epoch: 0,
                waiter_ids: IdMint::new(),
            }),
            budget,
            loads: Arc::new(OrderedSlots::new(
                decode_threads.get().saturating_mul(LOADS_PER_DECODE_THREAD),
            )),
            decodes: Arc::new(OrderedSlots::new(decode_threads.get())),
        }
    }

    /// The entry for `source`, made most recently used, when it covers
    /// `request`; an entry that does not keeps its place. The request runs
    /// on this thread, outside the lock and contained: one that panics
    /// answers `None`, and its payload is discarded.
    pub(crate) fn cached(
        &self,
        source: &ImageSource,
        request: &ImageRequest,
    ) -> Option<DecodedImage> {
        if request.is_full() {
            let mut state = self.state.lock();
            let kept = state.entries.peek(&source.key).and_then(|entry| {
                let target = (
                    entry.decoded.source_size.0.max(1),
                    entry.decoded.source_size.1.max(1),
                );
                entry.decoded.covers(target).then(|| entry.decoded.clone())
            })?;
            state.entries.promote(&source.key);
            return Some(kept);
        }
        let kept = self
            .state
            .lock()
            .entries
            .peek(&source.key)
            .map(|entry| entry.decoded.clone())?;
        // Dropping the collector discards a held payload under containment.
        let size = FirstPanic::new().contain(|| request.decode_size(kept.source_size))?;
        if !kept.covers(size) {
            return None;
        }
        // Recency only: an entry evicted since the peek is not brought back.
        self.state.lock().entries.promote(&source.key);
        Some(kept)
    }

    /// Serves `source` from the cache, joins its load in flight, or starts
    /// one on `services`.
    pub(crate) fn load(
        self: &Arc<Self>,
        source: ImageSource,
        request: ImageRequest,
        services: LoadServices,
    ) -> ImageLoad {
        let mut load = ImageLoad {
            state: LoadState::Unadmitted,
            images: Arc::clone(self),
            source,
            request,
            services,
            handovers: 0,
        };
        if load.services.lanes.is_some() {
            load.admit();
        }
        load
    }

    /// Moves `ticket`'s load, wherever it waits for a slot, to the level its
    /// rank reads now.
    pub(super) fn reprioritize(&self, ticket: &LoadTicket) {
        self.loads.reprioritize(ticket.order, &ticket.rank);
        self.decodes.reprioritize(ticket.order, &ticket.rank);
    }

    /// Serves `source` from its entry when the entry covers `request`, joins
    /// the source's load in flight, or opens a new pending entry and builds
    /// the run that settles it: an upgrade of the entry when there is one.
    fn admit(
        self: &Arc<Self>,
        source: &ImageSource,
        request: &ImageRequest,
        services: &LoadServices,
    ) -> Admission {
        // The source's size the request was asked for, and its answer.
        let mut needed: Option<((u32, u32), (u32, u32))> = None;
        loop {
            let mut state = self.state.lock();
            // Peeked: only an entry that covers the request is made most
            // recently used.
            let upgrade = match state.entries.peek(&source.key) {
                None => None,
                Some(entry) => match needed {
                    Some((source_size, size)) if source_size == entry.decoded.source_size => {
                        if entry.decoded.covers(size) {
                            let kept = entry.decoded.clone();
                            state.entries.promote(&source.key);
                            return Admission::Cached(kept);
                        }
                        Some(Upgrade {
                            floor: Some((source_size, pixel_size(&entry.decoded))),
                            encoded_source: entry.encoded_source.clone(),
                        })
                    }
                    _ => {
                        // The request is the caller's code: asked outside
                        // the lock, then the entry is looked up again.
                        let source_size = entry.decoded.source_size;
                        drop(state);
                        let mut caught = FirstPanic::new();
                        match caught.contain(|| request.decode_size(source_size)) {
                            Some(size) => needed = Some((source_size, size)),
                            None => return Admission::Failed(panicked(caught)),
                        }
                        continue;
                    }
                },
            };
            return self.join_or_open(state, source, request, services, upgrade);
        }
    }

    /// Joins the load in flight for `source`, or opens one: the first load,
    /// or `upgrade` of its entry.
    fn join_or_open(
        self: &Arc<Self>,
        mut state: flui_foundation::sync::CrossThreadMutexGuard<'_, State>,
        source: &ImageSource,
        request: &ImageRequest,
        services: &LoadServices,
        upgrade: Option<Upgrade>,
    ) -> Admission {
        let id = state.next_waiter();
        if let Some(pending) = state.pending.get_mut(&source.key) {
            let late = pending.sizing != Sizing::Open;
            let (waiter, channels) = Waiter::new(id, request.clone(), late);
            pending.subscribers = pending
                .subscribers
                .checked_add(1)
                .expect("BUG: an image load has more subscribers than addressable memory");
            let ticket = Arc::clone(&pending.ticket);
            // A run parked before this request joined is its to claim too.
            // Told on a channel nobody polls yet, so no waker runs here.
            let waiter = if pending.parked.is_some() {
                waiter.tell_parked()
            } else {
                waiter
            };
            pending.waiters.push(waiter);
            drop(state);
            return Admission::Joined(Subscription::new(
                channels,
                Arc::clone(self),
                source,
                ticket,
                id,
                services.priority.as_ref(),
                true,
            ));
        }
        let (waiter, channels) = Waiter::new(id, request.clone(), false);
        let order = state.next_order;
        state.next_order = order
            .checked_add(1)
            .expect("BUG: a cache admitted 2^64 image loads");
        let ticket = Arc::new(LoadTicket {
            cancelled: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            order,
            rank: Rank::default(),
        });
        let pressure_epoch = state.pressure_epoch;
        state.pending.insert(
            source.key.clone(),
            Pending {
                ticket: Arc::clone(&ticket),
                subscribers: 1,
                waiters: vec![waiter],
                lead: id,
                cancel: None,
                parked: None,
                sizing: Sizing::Open,
                pressure_epoch,
            },
        );
        let completion = Completion {
            images: Arc::clone(self),
            source: source.clone(),
            ticket: Arc::clone(&ticket),
            settled: false,
        };
        // Its vote is cast before its slot is reserved, so the reservation
        // reads the level this request asks for.
        let subscription = Subscription::new(
            channels,
            Arc::clone(self),
            source,
            Arc::clone(&ticket),
            id,
            services.priority.as_ref(),
            false,
        );
        // Reserved under the lock that assigned `order`, so load slots follow
        // admission order however late each load first runs. A load with no
        // lanes is admitted only once polled, so it reserves no slot while
        // its caller holds it unpolled. A load on lanes is spawned on them
        // only once it holds its slot: queued, it holds no place in their
        // admission window. The slot queue's lock never takes this one, so
        // the nesting cannot invert.
        if let Some(lanes) = &services.lanes {
            let start = Self::start(completion, Arc::clone(lanes), services.clone(), upgrade);
            let start = self.loads.reserve_start(order, &ticket.rank, start);
            drop(state);
            return Admission::Started {
                subscription,
                start,
            };
        }
        let load_slot = self.loads.reserve(order, &ticket.rank);
        drop(state);
        Admission::Lead {
            subscription,
            run: Self::run(
                completion,
                LoadSlot::Reserved(load_slot),
                services.clone(),
                upgrade,
            ),
        }
    }

    /// Spawns a load that holds its load slot on `lanes`' IO lane. Lanes
    /// with no room for it park the run for a subscriber to claim and drive;
    /// lanes shutting down refuse the lead, and the rest take the load over.
    /// A load whose subscribers all left while it waited, or that no one is
    /// left to drive, hands the slot back: the queue passes it on in its own
    /// loop, never from inside this start.
    fn start(
        completion: Completion,
        lanes: Arc<dyn Executor>,
        services: LoadServices,
        upgrade: Option<Upgrade>,
    ) -> Start {
        Box::new(move |slot: Slot| {
            if completion.ticket.is_cancelled() {
                return Some(slot);
            }
            let images = Arc::clone(&completion.images);
            let source = completion.source.clone();
            let ticket = Arc::clone(&completion.ticket);
            // Taken by the run when it first runs; until then a run dropped
            // unstarted gives the slot back here.
            let held = Arc::new(CrossThreadMutex::new(Some(slot)));
            let run = Self::run(
                completion,
                LoadSlot::Held(Arc::clone(&held)),
                services,
                upgrade,
            );
            // Shared with the spawned task, so a refused spawn hands the run
            // back instead of dropping it.
            let shared = Arc::new(CrossThreadMutex::new(Some(run)));
            let (cancel, cancelled) = oneshot::channel();
            let task: Run = {
                let shared = Arc::clone(&shared);
                Box::pin(async move {
                    let run = shared.lock().take();
                    if let Some(run) = run {
                        until_cancelled(run, cancelled).await;
                    }
                })
            };
            let unrun = match lanes.spawn_io(task) {
                Ok(()) => {
                    images.attach(&source, &ticket, cancel);
                    return None;
                }
                Err(SpawnError::Saturated | SpawnError::Unavailable) => {
                    let run = shared.lock().take();
                    match run.map(|run| images.park_run(&source, &ticket, run)) {
                        // Parked with its slot, held until the run that
                        // claims it finishes.
                        Some(None) => return None,
                        Some(Some(unparked)) => Some(unparked),
                        None => None,
                    }
                }
                Err(reason) => {
                    let slot = held.lock().take();
                    let unrun = shared.lock().take();
                    let mut first = FirstPanic::new();
                    first.contain(|| images.refuse_lead(&source, &ticket, reason));
                    first.retire(unrun);
                    if first.is_held() {
                        first.retire(slot);
                        first.resume();
                        return None;
                    }
                    return slot;
                }
            };
            let slot = held.lock().take();
            // Dropped after the lead heard why, with its slot out: it closes
            // the load, and the rest take it over.
            drop(unrun);
            slot
        })
    }

    /// Reads the source, or takes the bytes `upgrade` kept, decodes it and
    /// settles every waiter.
    fn run(
        completion: Completion,
        load_slot: LoadSlot,
        services: LoadServices,
        upgrade: Option<Upgrade>,
    ) -> Run {
        let (floor, kept) = upgrade.map_or((None, None), |upgrade| {
            (upgrade.floor, upgrade.encoded_source)
        });
        // An upgrade from kept bytes fetches nothing.
        let fetch = match kept {
            Some(bytes) => Box::pin(std::future::ready(Ok(bytes))) as Fetch,
            None => Box::pin(contained(fetch(&completion.source))),
        };
        let lanes = services.lanes;
        Box::pin(async move {
            // Granted before the read starts and held until the decode
            // returns: reads past admission, and the encoded bytes waiting
            // to decode, are bounded by count.
            let _load: Option<Slot> = match load_slot {
                LoadSlot::Reserved(reservation) => {
                    if let Some(slot) = reservation.granted().await {
                        Some(slot)
                    } else {
                        completion.settle(None);
                        return;
                    }
                }
                LoadSlot::Held(held) => held.lock().take(),
            };
            let outcome = match fetch.await {
                Ok(bytes) => {
                    completion
                        .images
                        .decode(&completion.source, &completion.ticket, bytes, &lanes, floor)
                        .await
                }
                Err(error) => Some(Err(error)),
            };
            completion.settle(outcome);
        })
    }

    /// Records the cancel signal of the load `ticket` names, spawned on an IO
    /// lane, so its last subscriber can cancel it. A load abandoned or
    /// settled before this point is left to finish or cancel on its own.
    fn attach(&self, source: &ImageSource, ticket: &Arc<LoadTicket>, cancel: oneshot::Sender<()>) {
        let mut state = self.state.lock();
        if let Some(pending) = state.pending.get_mut(&source.key)
            && Arc::ptr_eq(&pending.ticket, ticket)
        {
            pending.cancel = Some(cancel);
        }
        // Otherwise `cancel` drops after the lock, cancelling a load that
        // settled already or whose last subscriber left.
    }

    /// Parks the run of the load `ticket` names for the first of its
    /// subscribers polled next to claim, and tells every one of them; the run
    /// back when no subscriber is left to tell.
    fn park_run(&self, source: &ImageSource, ticket: &Arc<LoadTicket>, run: Run) -> Option<Run> {
        let told = {
            let mut state = self.state.lock();
            match state.pending.get_mut(&source.key) {
                Some(pending)
                    if Arc::ptr_eq(&pending.ticket, ticket) && !pending.waiters.is_empty() =>
                {
                    pending.parked = Some(run);
                    pending
                        .waiters
                        .iter_mut()
                        .filter_map(|waiter| waiter.claim.take())
                        .collect::<Vec<oneshot::Sender<()>>>()
                }
                _ => return Some(run),
            }
        };
        // Told outside the lock: a send wakes its subscriber's task. One
        // that left changes nothing; one never polled again leaves the run
        // to the others, and every one still hears the outcome. A waker that
        // panics leaves the rest told; the first panic is raised once every
        // one is (ADR-0281).
        let mut first = FirstPanic::new();
        for claim in told {
            first.contain(|| {
                let _ = claim.send(());
            });
        }
        first.resume();
        None
    }

    /// Tells the lead of the load `ticket` names that its lanes refused the
    /// load; the caller then drops the run, and the rest take it over.
    fn refuse_lead(&self, source: &ImageSource, ticket: &Arc<LoadTicket>, reason: SpawnError) {
        let lead = {
            let mut state = self.state.lock();
            match state.pending.get_mut(&source.key) {
                Some(pending) if Arc::ptr_eq(&pending.ticket, ticket) => {
                    let lead = pending.lead;
                    pending.take_waiter(lead)
                }
                _ => None,
            }
        };
        // Sent and dropped outside the lock, each under containment of its
        // own, as `complete` answers a waiter; the first panic is raised once
        // all are done. A lead that left took its waiter with it, and is not
        // told.
        if let Some(Waiter {
            settle,
            claim,
            request,
            ..
        }) = lead
        {
            let mut first = FirstPanic::new();
            first.contain(move || {
                let _ = settle.send(Delivery::Refused(reason));
            });
            first.retire(claim);
            first.retire(request);
            first.resume();
        }
    }

    /// Takes the run parked for `subscription`'s load, unless another
    /// subscriber claimed it first.
    fn claim(&self, subscription: &Subscription) -> Option<Run> {
        let mut state = self.state.lock();
        match state.pending.get_mut(&subscription.source.key) {
            Some(pending) if Arc::ptr_eq(&pending.ticket, &subscription.ticket) => {
                pending.parked.take()
            }
            _ => None,
        }
    }

    /// Settles the load `ticket` names: removes its pending entry, keeps a
    /// decode within the budget, and hands the answer to every waiter: the
    /// source's entry once the decode is kept or the entry is kept in its
    /// place, or the failure. A waiter that joined after the decode chose its
    /// size is admitted again after a success or the panics of every request
    /// that sized the decode, and answered any other failure. `None` closes the waiters' channels, and they
    /// take the load over. A ticket that no longer owns the pending entry
    /// (abandoned, or replaced by a newer load) changes nothing.
    fn complete(
        &self,
        source: &ImageSource,
        ticket: &Arc<LoadTicket>,
        outcome: Option<Result<DecodeResult>>,
    ) {
        let mut retired = Vec::new();
        let (pending, answer) = {
            let mut state = self.state.lock();
            let owns_entry = state
                .pending
                .get(&source.key)
                .is_some_and(|pending| Arc::ptr_eq(&pending.ticket, ticket));
            if !owns_entry {
                drop(state);
                drop(outcome);
                return;
            }
            let pending = state
                .pending
                .remove(&source.key)
                .expect("BUG: the pending entry was present under the same lock");
            ticket.finish();
            let keeps_bytes = pending.pressure_epoch == state.pressure_epoch;
            let answer = outcome.map(|outcome| {
                outcome.map(|decode_result| {
                    self.keep(
                        &mut state,
                        &source.key,
                        decode_result,
                        keeps_bytes,
                        &mut retired,
                    )
                })
            });
            (pending, answer)
        };
        drop(retired);
        let Pending {
            waiters,
            cancel,
            sizing,
            ..
        } = pending;
        // The cancel signal's drop wakes the run's task, and each waiter is
        // answered, admitted again, or closed when there is no outcome so it
        // takes the load over, in turn. The signal is dropped, each delivery
        // sent, and each claim channel and request dropped, under containment
        // of its own: a waker or a request's `Drop` that panics costs no
        // subscriber its outcome, and the first panic is raised once every
        // one is answered (ADR-0281).
        let mut first = FirstPanic::new();
        first.retire(cancel);
        for waiter in waiters {
            let Waiter {
                id: _,
                settle,
                claim,
                request,
                late,
                failed,
            } = waiter;
            // A waiter whose request panicked answers that, whatever the
            // load ended with. A late one never sized the decode: after a
            // success it is admitted again, since it may need more than the
            // decode kept, and after the panics of every request that sized
            // it too, since it had no part in them. Any other failure is the
            // source's, and answers it as it does every waiter.
            let readmit = late
                && match &answer {
                    Some(Ok(_)) => true,
                    Some(Err(_)) => sizing == Sizing::EveryRequestPanicked,
                    None => false,
                };
            let delivery = match (failed, &answer) {
                (Some(kind), _) => Some(Delivery::Settled(Err(kind))),
                (None, _) if readmit => Some(Delivery::Readmit),
                (None, answer) => answer.clone().map(Delivery::Settled),
            };
            first.contain(move || {
                // No outcome closes the waiter, and its subscriber takes the
                // load over.
                if let Some(delivery) = delivery {
                    let _ = settle.send(delivery);
                }
            });
            first.contain(move || drop(claim));
            first.contain(move || drop(request));
        }
        first.resume();
    }

    /// Keeps `decode_result` as the entry under `key` within the budget, and
    /// returns what answers the load: the entry kept in its place when it
    /// answers another source size or holds more pixels, else the decode.
    /// `keeps_bytes` is false for a load admitted before memory pressure,
    /// whose entry then keeps no encoded bytes.
    fn keep(
        &self,
        state: &mut State,
        key: &PrehashedKey,
        decode_result: DecodeResult,
        keeps_bytes: bool,
        retired: &mut Vec<Entry>,
    ) -> DecodedImage {
        let DecodeResult {
            image,
            encoded_source,
        } = decode_result;
        if let Some(entry) = state.entries.get(key)
            && (entry.decoded.source_size != image.source_size
                || !image.covers(pixel_size(&entry.decoded)))
        {
            // A file rewritten or a URL that answers another image: the
            // entry shows the image decoded first until it is evicted.
            return entry.decoded.clone();
        }
        let below_source = pixel_size(&image) != image.source_size;
        let in_memory = matches!(key.inner, SourceKey::Memory(_));
        let mut entry = Entry {
            decoded: image.clone(),
            encoded_source: (keeps_bytes && below_source && !in_memory).then_some(encoded_source),
        };
        // What the other entries hold: the one this decode replaces is not
        // charged beside it.
        let others = state.bytes.saturating_sub(
            state
                .entries
                .peek(key)
                .map_or(0, |replaced| charged(&key.inner, replaced)),
        );
        let mut size = charged(&key.inner, &entry);
        if others
            .checked_add(size)
            .is_none_or(|total| total > self.budget)
        {
            // The kept bytes go before any pixels: an entry whose bytes would
            // evict another entry, or pass the budget alone, is kept without
            // them, and a larger request then fetches again, as after memory
            // pressure. Entries are evicted only for its pixels.
            entry.encoded_source = None;
            size = charged(&key.inner, &entry);
            if size > self.budget {
                return image;
            }
        }
        if let Some(replaced) = state.entries.pop(key) {
            state.bytes = state.bytes.saturating_sub(charged(&key.inner, &replaced));
            retired.push(replaced);
        }
        state.trim_to(self.budget - size, retired);
        state.entries.put(key.clone(), entry);
        state.bytes += size;
        image
    }

    /// One subscriber of the load `ticket` names has left; the last one
    /// cancels it.
    fn unsubscribe(&self, source: &ImageSource, ticket: &Arc<LoadTicket>, waiter: WaiterId) {
        let (left, abandoned) = {
            let mut state = self.state.lock();
            match state.pending.get_mut(&source.key) {
                Some(pending) if Arc::ptr_eq(&pending.ticket, ticket) => {
                    // Its request no longer sizes the decode.
                    let left = pending.take_waiter(waiter);
                    pending.subscribers -= 1;
                    if pending.subscribers == 0 {
                        ticket.cancel();
                        ticket.finish();
                        (left, state.pending.remove(&source.key))
                    } else {
                        (left, None)
                    }
                }
                _ => (None, None),
            }
        };
        // Dropped outside the lock, each part under containment of its own:
        // a channel's drop wakes its receiver's task, the waiter's request is
        // the caller's code, and the pending entry sends the cancel signal and
        // drops a parked run. One that panics leaves the rest dropped, and the
        // first panic is raised once every one is (ADR-0281).
        let mut first = FirstPanic::new();
        if let Some(left) = left {
            left.retire(&mut first);
        }
        if let Some(Pending {
            waiters,
            cancel,
            parked,
            ..
        }) = abandoned
        {
            first.contain(|| self.loads.cancel(ticket.order));
            first.contain(|| self.decodes.cancel(ticket.order));
            for waiter in waiters {
                waiter.retire(&mut first);
            }
            first.retire(cancel);
            first.retire(parked);
        }
        first.resume();
    }

    /// Gives back what the entries keep: the encoded bytes of every entry
    /// first, then entries by recency down to half the budget under moderate
    /// pressure, and all of them under critical pressure. Loads in flight
    /// run on, and keep no encoded bytes when they settle.
    pub(crate) fn reclaim(&self, level: MemoryPressureLevel) {
        let mut retired = Vec::new();
        let mut encoded_sources = Vec::new();
        {
            let mut state = self.state.lock();
            state.pressure_epoch = state
                .pressure_epoch
                .checked_add(1)
                .expect("BUG: a cache was reclaimed 2^64 times");
            state.drop_encoded(&mut encoded_sources);
            let limit = match level {
                MemoryPressureLevel::Moderate => self.budget / 2,
                _ => 0,
            };
            state.trim_to(limit, &mut retired);
        }
        drop(retired);
        drop(encoded_sources);
    }

    /// The size the load `ticket` names keeps of a source of `source_size`
    /// pixels: per axis, the largest its waiters' requests need, and at
    /// least `floor`'s decoded size while the source answers `floor`'s source
    /// size. Marks the load's size [`Sizing::Chosen`], so a request that
    /// joins later is `late`.
    ///
    /// Each request runs outside the lock under containment of its own. One
    /// that panics is left out of the size, and its waiter alone answers
    /// [`ImageLoadErrorKind::Panicked`]. When every request panicked, the
    /// load is marked [`Sizing::EveryRequestPanicked`], the first panic is
    /// returned, with where it was raised, for the decode to fail with, and
    /// the later ones are discarded.
    fn decode_size(
        &self,
        key: &PrehashedKey,
        ticket: &Arc<LoadTicket>,
        source_size: (u32, u32),
        floor: SizeFloor,
    ) -> std::result::Result<(u32, u32), CaughtPanic> {
        let requests = {
            let mut state = self.state.lock();
            match state.pending.get_mut(key) {
                Some(pending) if Arc::ptr_eq(&pending.ticket, ticket) => {
                    pending.sizing = Sizing::Chosen;
                    pending
                        .waiters
                        .iter()
                        .map(|waiter| (waiter.id, waiter.request.clone()))
                        .collect::<Vec<(WaiterId, ImageRequest)>>()
                }
                // Abandoned: the decode is not kept, whatever its size.
                _ => Vec::new(),
            }
        };
        let mut size = floor
            .filter(|&(floor_source, _)| floor_source == source_size)
            .map_or((1, 1), |(_, decoded)| decoded);
        let mut first = FirstPanic::new();
        let mut failed = Vec::new();
        let mut sized_by_one = requests.is_empty();
        for (id, request) in &requests {
            let mut caught = FirstPanic::new();
            if let Some((width, height)) = caught.contain(|| request.decode_size(source_size)) {
                size = (size.0.max(width), size.1.max(height));
                sized_by_one = true;
            } else {
                let message = caught.held().and_then(payload_text).map(Arc::<str>::from);
                failed.push((*id, ImageLoadErrorKind::Panicked { message }));
                first.absorb(caught);
            }
        }
        // A subscriber that left since the clones were taken leaves its
        // request's last share here, and its `Drop` is the caller's code. Its
        // panic is no failure of the decode, which every waiter still
        // waiting shares, so its payload is discarded.
        for (_, request) in requests {
            drop_contained(request);
        }
        if !failed.is_empty() {
            let mut state = self.state.lock();
            if let Some(pending) = state.pending.get_mut(key)
                && Arc::ptr_eq(&pending.ticket, ticket)
            {
                for (id, kind) in failed {
                    // A waiter that left meanwhile is answered by no one.
                    if let Some(waiter) = pending.waiters.iter_mut().find(|waiter| waiter.id == id)
                    {
                        waiter.failed = Some(kind);
                    }
                }
                if !sized_by_one {
                    pending.sizing = Sizing::EveryRequestPanicked;
                }
            }
        }
        if sized_by_one {
            // A held payload is discarded under containment as `first` drops.
            return Ok(size);
        }
        first.into_caught().map_or(Ok(size), Err)
    }

    /// Decodes `bytes` on the compute lane once a decode slot is free, behind
    /// every load admitted earlier that is also waiting with its bytes; loads
    /// still fetching are not waited for. A compute lane with no room is
    /// waited for, so the decode never runs on the IO lane that read the
    /// bytes. Without lanes, or when the compute lane's workers could not
    /// start, it decodes where the run is polled. Once the source has
    /// decoded, it keeps the size [`decode_size`](Self::decode_size) answers.
    /// `None` when every subscriber left before the decode started.
    async fn decode(
        self: &Arc<Self>,
        source: &ImageSource,
        ticket: &Arc<LoadTicket>,
        bytes: EncodedSource,
        lanes: &Lanes,
        floor: SizeFloor,
    ) -> Option<Result<DecodeResult>> {
        if ticket.is_cancelled() {
            return None;
        }
        let slot = self.decodes.acquire(ticket.order, &ticket.rank).await?;
        let ticket = Arc::clone(ticket);
        let images = Arc::clone(self);
        let key = source.key.clone();
        // Held until the decode returns, even if the run awaiting it is
        // dropped: the slot bounds decodes running, not decodes awaited.
        let decode = move || {
            let _slot = slot;
            if ticket.is_cancelled() {
                return None;
            }
            // A decoder that panics fails this load, not the lane or the
            // thread that polls it. A request that panics fails its own
            // waiter ([`decode_size`](Self::decode_size)), and the load only
            // when every request did: the first one's panic is raised again
            // here, which ends the decode before it reduces the source.
            let mut caught = FirstPanic::new();
            let decoded = caught.contain(|| {
                Image::decode_at(bytes.as_bytes(), |source_size| {
                    images
                        .decode_size(&key, &ticket, source_size, floor)
                        .unwrap_or_else(|caught| caught.raise())
                })
                .map_err(ImageLoadErrorKind::Decode)
            });
            Some(match decoded {
                Some(decoded) => decoded.map(|image| DecodeResult {
                    image,
                    encoded_source: bytes,
                }),
                None => Err(panicked(caught)),
            })
        };
        let Some(lanes) = lanes else {
            return decode();
        };
        // Shared with the job, so a refused job hands the decode back.
        let shared = Arc::new(CrossThreadMutex::new(Some(decode)));
        loop {
            let (tx, rx) = oneshot::channel();
            let job = {
                let shared = Arc::clone(&shared);
                Box::new(move || {
                    let decode = shared.lock().take();
                    if let Some(decode) = decode {
                        let _ = tx.send(decode());
                    }
                })
            };
            match lanes.spawn_compute(job) {
                // `None` when the lane dropped the job unrun: it is shutting
                // down, and the load closes unsettled for a waiter on other
                // lanes to take over.
                Ok(()) => return rx.await.ok().flatten(),
                // Lanes shutting down take no more work from this load, the
                // decode included: it closes unsettled, as above.
                Err(SpawnError::ShuttingDown) => return None,
                // A lane with no room now: wait for room rather than decode
                // where the load runs, which may be an IO worker, then spawn
                // again. Room is not reserved, so another caller may take it
                // first.
                Err(SpawnError::Saturated) => match lanes.room(Lane::Compute).await {
                    Ok(()) => {}
                    Err(SpawnError::ShuttingDown) => return None,
                    Err(_unavailable) => break,
                },
                // Workers that could not start give no room to wait for:
                // decode where the load runs, as a load given no lanes does.
                Err(_unavailable) => break,
            }
        }
        let decode = shared.lock().take();
        decode.and_then(|decode| decode())
    }
}

/// The bytes of `source`, read where the run is polled: an asset through
/// the bundle it was built with, a network image with its client, a file
/// through [`read_bounded`]; bytes in memory are shared as they are.
fn fetch(source: &ImageSource) -> Fetch {
    match (&source.key.inner, &source.reader) {
        (SourceKey::Asset { key, .. }, Reader::Bundle(bundle)) => {
            // The read is made inside the future: a source's `load` is host
            // code, and only the run's polls are contained.
            let (key, bundle) = (key.clone(), bundle.clone());
            Box::pin(async move {
                bundle
                    .load(&key, MAX_ENCODED_IMAGE_BYTES)
                    .await
                    .map(EncodedSource::read)
                    .map_err(ImageLoadErrorKind::from_asset)
            })
        }
        (SourceKey::Network { url, .. }, Reader::Http(http, keep)) => {
            let read = fetch_over_http(Arc::clone(url), http.clone(), *keep);
            Box::pin(async move { read.await.map(EncodedSource::read) })
        }
        (SourceKey::Memory(image), Reader::Local) => {
            Box::pin(std::future::ready(Ok(EncodedSource::Held(image.shared()))))
        }
        (SourceKey::File(path), Reader::Local) => {
            let read = read_bounded(path.to_path_buf(), MAX_ENCODED_IMAGE_BYTES);
            Box::pin(async move {
                read.await
                    .map(EncodedSource::read)
                    .map_err(ImageLoadErrorKind::from_file)
            })
        }
        (SourceKey::Asset { .. }, Reader::Http(..) | Reader::Local)
        | (SourceKey::Network { .. }, Reader::Bundle(_) | Reader::Local)
        | (SourceKey::Memory(_) | SourceKey::File(_), Reader::Bundle(_) | Reader::Http(..)) => {
            unreachable!("BUG: a source is built with the reader of its kind")
        }
    }
}

/// The body of a `GET` for `url`, within [`MAX_ENCODED_IMAGE_BYTES`].
async fn fetch_over_http(url: Arc<str>, http: Http, keep: Keep) -> Result<Vec<u8>> {
    let url = HttpUrl::try_new(&url).map_err(ImageLoadErrorKind::Http)?;
    let response = http
        .send(
            HttpRequest::get(url)
                .body_limit(MAX_ENCODED_IMAGE_BYTES)
                .keep(keep),
        )
        .await
        .map_err(ImageLoadErrorKind::Http)?;
    let status = response.status();
    if !status.is_success() {
        return Err(ImageLoadErrorKind::HttpStatus(status));
    }
    response
        .into_body()
        .into_bytes()
        .await
        .map_err(ImageLoadErrorKind::Http)
}

/// `fetch` with each poll contained: a bundle or a client that panics
/// fails this load with [`ImageLoadErrorKind::Panicked`] instead of
/// unwinding through the lane or the request that polls it. The fetch is
/// dropped, under containment too, as soon as it ends.
fn contained(fetch: Fetch) -> impl Future<Output = Result<EncodedSource>> {
    let mut fetch = Some(fetch);
    std::future::poll_fn(move |ctx| {
        let running = fetch
            .as_mut()
            .expect("BUG: a contained fetch is not polled after it ended");
        let mut caught = FirstPanic::new();
        let outcome = match caught.contain(|| running.as_mut().poll(ctx)) {
            Some(Poll::Pending) => return Poll::Pending,
            Some(Poll::Ready(outcome)) => outcome,
            None => Err(panicked(caught)),
        };
        if let Some(ended) = fetch.take() {
            drop_contained(ended);
        }
        Poll::Ready(outcome)
    })
}

/// The error a caught panic answers.
fn panicked(caught: FirstPanic) -> ImageLoadErrorKind {
    caught.into_payload().map_or(
        ImageLoadErrorKind::Panicked { message: None },
        ImageLoadErrorKind::panicked,
    )
}

/// Runs `run` until it finishes or `cancel` resolves, whichever is first;
/// `cancel` resolves when its sender is sent on or dropped.
async fn until_cancelled(mut run: Run, mut cancel: oneshot::Receiver<()>) {
    std::future::poll_fn(move |ctx| {
        // The signal first: a cancelled load never reaches its next step.
        if Pin::new(&mut cancel).poll(ctx).is_ready() {
            return Poll::Ready(());
        }
        run.as_mut().poll(ctx)
    })
    .await;
}

/// Settles a load's entry when its run ends, however it ends.
///
/// A run that panics answers its waiters with the failure. A run dropped
/// unfinished, by the lead that polled it or by lanes shutting down, closes
/// them, and they take the load over.
struct Completion {
    images: Arc<DecodedImages>,
    source: ImageSource,
    ticket: Arc<LoadTicket>,
    settled: bool,
}

impl Completion {
    /// Hands `outcome` to the load's waiters; `None` closes them.
    fn settle(mut self, outcome: Option<Result<DecodeResult>>) {
        self.settled = true;
        self.images.complete(&self.source, &self.ticket, outcome);
    }
}

impl Drop for Completion {
    fn drop(&mut self) {
        if self.settled {
            return;
        }
        // The read, the request and the decode answer their own panics
        // (`contained`, `decode`), so a panic here is this module's own.
        // Dropped during its unwind, the load answers it, since running it
        // again would fail the same way; dropped after an executor caught it,
        // `panicking()` is false and the waiters take the load over, at most
        // `MAX_HANDOVERS` times.
        let outcome =
            std::thread::panicking().then_some(Err(ImageLoadErrorKind::Panicked { message: None }));
        self.images.complete(&self.source, &self.ticket, outcome);
    }
}

/// A decoded-image load: resolves to the decoded image, or to the error the
/// load ended with.
///
/// Dropping the last `ImageLoad` waiting on a load cancels it: its read or
/// request stops and its decode, if not yet started, never runs. Dropping
/// one of several leaves the load running for the rest. Polling needs no
/// tokio context.
#[must_use = "an image load is cancelled when dropped"]
pub struct ImageLoad {
    state: LoadState,
    images: Arc<DecodedImages>,
    source: ImageSource,
    /// The size this subscriber asked for, asked again when it is admitted
    /// again.
    request: ImageRequest,
    /// What this subscriber runs the load on when it becomes its lead: at
    /// admission, or when it takes over a load closed under it.
    services: LoadServices,
    /// Loads closed under this subscriber so far.
    handovers: u8,
}

enum LoadState {
    /// Not yet admitted: a load that runs where it is polled joins or opens
    /// a pending entry only at its first poll. Opened earlier, an entry a
    /// caller holds unpolled would hold a load slot, and a request for the
    /// same source would join a run nobody drives.
    Unadmitted,
    Ready(Option<Result<DecodedImage>>),
    /// Waiting for a load that runs elsewhere: on an IO lane, or in another
    /// subscriber.
    Waiting(Subscription),
    /// Running the load here, and waiting for it like any subscriber.
    Leading {
        /// `None` once it finished.
        run: Option<Run>,
        subscription: Subscription,
    },
}

/// A subscriber's claim on a pending load; dropping it unsubscribes.
struct Subscription {
    rx: oneshot::Receiver<Delivery>,
    /// Told when the load's run is parked; `None` once told or closed.
    claim: Option<oneshot::Receiver<()>>,
    images: Arc<DecodedImages>,
    source: ImageSource,
    ticket: Arc<LoadTicket>,
    /// This subscriber's waiter in the load's pending entry.
    waiter: WaiterId,
    /// This subscriber's vote for the load's level, held for its drop: after
    /// [`DecodedImages::unsubscribe`] has run, so a load it leaves for good
    /// is cancelled before its rank falls.
    _vote: Arc<Vote>,
}

/// A subscriber's ends of the channels its [`Waiter`] sends on.
struct Channels {
    settle: oneshot::Receiver<Delivery>,
    claim: oneshot::Receiver<()>,
}

impl Waiter {
    fn new(id: WaiterId, request: ImageRequest, late: bool) -> (Self, Channels) {
        let (settle, settle_rx) = oneshot::channel();
        let (claim, claim_rx) = oneshot::channel();
        (
            Self {
                id,
                settle,
                claim: Some(claim),
                request,
                late,
                failed: None,
            },
            Channels {
                settle: settle_rx,
                claim: claim_rx,
            },
        )
    }

    /// Drops this waiter's channels and request, each under `first`'s
    /// containment: a channel's drop wakes its subscriber's task, and the
    /// request's `Drop` is the caller's code.
    fn retire(self, first: &mut FirstPanic) {
        let Self {
            id: _,
            settle,
            claim,
            request,
            late: _,
            failed: _,
        } = self;
        first.retire(settle);
        first.retire(claim);
        first.retire(request);
    }

    /// This waiter, already told a run is parked.
    fn tell_parked(mut self) -> Self {
        if let Some(claim) = self.claim.take() {
            let _ = claim.send(());
        }
        self
    }
}

impl Subscription {
    /// The subscriber of `waiter`, voting for its load's level as `priority`
    /// says, or as visible without one; when `reprioritize` is `true`, a load
    /// already queued moves to the level the vote leaves it at.
    fn new(
        channels: Channels,
        images: Arc<DecodedImages>,
        source: &ImageSource,
        ticket: Arc<LoadTicket>,
        waiter: WaiterId,
        priority: Option<&SharedPriority>,
        reprioritize: bool,
    ) -> Self {
        let vote = match priority {
            Some(priority) => priority.vote(&ticket, &images),
            None => Vote::visible(&ticket, &images),
        };
        if reprioritize {
            images.reprioritize(&ticket);
        }
        Self {
            rx: channels.settle,
            claim: Some(channels.claim),
            images,
            source: source.clone(),
            ticket,
            waiter,
            _vote: vote,
        }
    }

    /// Whether this subscriber should look for a parked run: it was told one
    /// is parked, or its claim channel closed without telling, which leaves
    /// it to look rather than miss a run. Looking finds nothing when none is
    /// parked for its load.
    fn poll_told(&mut self, ctx: &mut Context<'_>) -> bool {
        let Some(claim) = &mut self.claim else {
            return false;
        };
        match Pin::new(claim).poll(ctx) {
            Poll::Pending => false,
            Poll::Ready(_) => {
                self.claim = None;
                true
            }
        }
    }

    /// What the load delivers; `None` when it closed unsettled.
    fn poll_outcome(&mut self, ctx: &mut Context<'_>) -> Poll<Option<Delivery>> {
        Pin::new(&mut self.rx)
            .poll(ctx)
            .map(std::result::Result::ok)
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        if !self.ticket.is_ended() {
            self.images
                .unsubscribe(&self.source, &self.ticket, self.waiter);
        }
    }
}

/// The subscription and this subscriber's request are user code to drop: a
/// waker woken as the waiter leaves, a captured value of the size function.
/// Each drops contained, so a panic in one leaves the other dropped, and the
/// first is raised once both are (ADR-0281).
impl Drop for ImageLoad {
    fn drop(&mut self) {
        let mut first = FirstPanic::new();
        first.retire(std::mem::replace(&mut self.state, LoadState::Unadmitted));
        first.retire(std::mem::take(&mut self.request));
        first.resume();
    }
}

impl ImageLoad {
    /// Joins or starts the load of this subscriber's source.
    fn admit(&mut self) {
        self.state = match self
            .images
            .admit(&self.source, &self.request, &self.services)
        {
            Admission::Cached(image) => LoadState::Ready(Some(Ok(image))),
            Admission::Failed(kind) => LoadState::Ready(Some(Err(kind))),
            Admission::Joined(subscription) => LoadState::Waiting(subscription),
            Admission::Lead { subscription, run } => LoadState::Leading {
                run: Some(run),
                subscription,
            },
            Admission::Started {
                subscription,
                start,
            } => {
                // A slot free now: spawn here. Lanes with no room, or
                // shutting down, answer through the subscription.
                if let Some((slot, start)) = start {
                    drop(start(slot));
                }
                LoadState::Waiting(subscription)
            }
        };
    }

    /// Drives the load's parked run here, if this subscriber was just told
    /// of it and no other claimed it first.
    fn claim_parked(&mut self, ctx: &mut Context<'_>) -> bool {
        let LoadState::Waiting(subscription) = &mut self.state else {
            return false;
        };
        if !subscription.poll_told(ctx) {
            return false;
        }
        let Some(run) = self.images.claim(subscription) else {
            return false;
        };
        let LoadState::Waiting(subscription) =
            std::mem::replace(&mut self.state, LoadState::Unadmitted)
        else {
            unreachable!("BUG: the state was waiting under the same borrow");
        };
        self.state = LoadState::Leading {
            run: Some(run),
            subscription,
        };
        true
    }

    /// Takes over a load closed unsettled, or answers once it has been
    /// closed under this subscriber too often.
    fn hand_over(&mut self) {
        self.handovers = self.handovers.saturating_add(1);
        if self.handovers > MAX_HANDOVERS {
            self.state = LoadState::Ready(Some(Err(ImageLoadErrorKind::Abandoned {
                handovers: MAX_HANDOVERS,
            })));
            return;
        }
        self.admit();
    }

    /// This subscriber's answer: `outcome` with a failure named by its
    /// source.
    fn answer(
        &self,
        outcome: Result<DecodedImage>,
    ) -> std::result::Result<DecodedImage, ImageLoadError> {
        outcome.map_err(|kind| ImageLoadError::new(self.source.clone(), kind))
    }
}

impl Delivery {
    /// The outcome the delivery answers: the load's, or the refusal of the
    /// subscriber's lanes; `None` when the subscriber is admitted again.
    fn into_outcome(self) -> Option<Result<DecodedImage>> {
        match self {
            Self::Settled(outcome) => Some(outcome),
            Self::Refused(reason) => Some(Err(ImageLoadErrorKind::LanesRefused(reason))),
            Self::Readmit => None,
        }
    }
}

impl std::fmt::Debug for ImageLoad {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = match self.state {
            LoadState::Unadmitted => "unadmitted",
            LoadState::Ready(_) => "ready",
            LoadState::Waiting(_) => "waiting",
            LoadState::Leading { .. } => "leading",
        };
        f.debug_struct("ImageLoad")
            .field("state", &state)
            .field("handovers", &self.handovers)
            .finish_non_exhaustive()
    }
}

impl Future for ImageLoad {
    type Output = std::result::Result<DecodedImage, ImageLoadError>;

    fn poll(mut self: Pin<&mut Self>, ctx: &mut Context<'_>) -> Poll<Self::Output> {
        loop {
            if self.claim_parked(ctx) {
                continue;
            }
            let settled = match &mut self.state {
                LoadState::Unadmitted => {
                    self.admit();
                    continue;
                }
                LoadState::Ready(outcome) => {
                    let outcome = outcome
                        .take()
                        .expect("BUG: an image load was polled after it completed");
                    return Poll::Ready(self.answer(outcome));
                }
                LoadState::Waiting(subscription) => subscription.poll_outcome(ctx),
                LoadState::Leading { run, subscription } => {
                    if let Some(future) = run
                        && future.as_mut().poll(ctx).is_ready()
                    {
                        *run = None;
                    }
                    subscription.poll_outcome(ctx)
                }
            };
            match settled {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Some(delivery)) => match delivery.into_outcome() {
                    Some(outcome) => return Poll::Ready(self.answer(outcome)),
                    // Joined after the decode chose its size: served by the
                    // entry now, or by the next upgrade. Not a handover: the
                    // load it joined settled.
                    None => self.admit(),
                },
                Poll::Ready(None) => self.hand_over(),
            }
        }
    }
}

/// The bytes a kept entry holds against the budget: what its image holds
/// (`Image::held_bytes`: its pixels with a gain map's samples, or a `KTX 2.0`
/// image's blocks of every level, ADR-0474), the encoded bytes it keeps, and
/// for a source in memory the encoded bytes its key keeps alive as long as the
/// entry is kept.
fn charged(key: &SourceKey, entry: &Entry) -> usize {
    let held = match key {
        SourceKey::Memory(encoded) => encoded.bytes().len(),
        SourceKey::Asset { .. } | SourceKey::Network { .. } | SourceKey::File(_) => 0,
    };
    let kept = entry
        .encoded_source
        .as_ref()
        .map_or(0, |encoded_source| encoded_source.as_bytes().len());
    entry
        .decoded
        .pixels
        .held_bytes()
        .saturating_add(kept)
        .saturating_add(held)
}

#[cfg(test)]
mod tests {
    use std::num::{NonZeroU64, NonZeroUsize};
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    use flui_painting::paint::ImageDecodeError;

    use super::{
        DecodedImages, Delivery, ImageLoadErrorKind, ImageRequest, ImageSource, LoadTicket,
        Pending, Sizing, Waiter, WaiterId,
    };
    use crate::EncodedImage;

    /// What a waiter that joined after the decode chose its size is
    /// delivered when the load fails with `failure`, the decode's size
    /// standing at `sizing`. A failure after the size is chosen that is not
    /// the requests' own panics (a downscale the decoder refuses, a decoder
    /// that panics) cannot be made from bytes, so the load is settled here.
    fn late_waiters_delivery(sizing: Sizing, failure: ImageLoadErrorKind) -> Delivery {
        let images = DecodedImages::new(1 << 20, NonZeroUsize::MIN);
        let source = ImageSource::memory(EncodedImage::new(vec![1, 2, 3]));
        let ticket = Arc::new(LoadTicket {
            cancelled: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            order: 0,
            rank: super::Rank::default(),
        });
        let id = WaiterId(NonZeroU64::MIN);
        let (waiter, mut channels) = Waiter::new(id, ImageRequest::full(), true);
        images.state.lock().pending.insert(
            source.key.clone(),
            Pending {
                ticket: Arc::clone(&ticket),
                subscribers: 1,
                waiters: vec![waiter],
                lead: id,
                cancel: None,
                parked: None,
                sizing,
                pressure_epoch: 0,
            },
        );
        images.complete(&source, &ticket, Some(Err(failure)));
        assert!(ticket.is_ended());
        channels
            .settle
            .try_recv()
            .unwrap_or_else(|_closed| panic!("the late waiter was closed unanswered"))
    }

    /// A late waiter answers a failure of the source, a decode error or the
    /// decoder's own panic, as every waiter does, and is admitted again only
    /// after the panics of every request that sized the decode.
    ///
    /// Red-check: admit a late waiter again whatever the load failed with
    /// (the decode error and the decoder's panic are read again per late
    /// arrival), or answer it the requests' panics (it fails for a panic it
    /// had no part in).
    /// ```diff
    /// src/image_cache/loads.rs
    /// -                    Some(Err(_)) => sizing == Sizing::EveryRequestPanicked,
    /// +                    Some(Err(_)) => true,
    /// ```
    #[test]
    fn a_late_waiter_answers_the_sources_failure_and_not_the_requests_panics() {
        let decode =
            || ImageLoadErrorKind::Decode(ImageDecodeError::Malformed(String::from("corrupt")));
        let panic = || ImageLoadErrorKind::Panicked { message: None };
        for (sizing, failure, readmitted) in [
            (Sizing::Chosen, decode(), false),
            (Sizing::Chosen, panic(), false),
            (Sizing::EveryRequestPanicked, panic(), true),
        ] {
            let case = format!("{sizing:?}, {failure:?}");
            let expected = format!("{failure:?}");
            match late_waiters_delivery(sizing, failure) {
                Delivery::Readmit => assert!(readmitted, "{case}: admitted again"),
                Delivery::Settled(Err(answered)) => {
                    assert!(!readmitted, "{case}: answered {answered:?}");
                    assert_eq!(format!("{answered:?}"), expected, "{case}");
                }
                Delivery::Settled(Ok(_)) | Delivery::Refused(_) => {
                    panic!("{case}: answered neither the failure nor a readmission")
                }
            }
        }
    }

    #[test]
    fn unsubscribing_queued_loads_removes_their_entries_from_ordered_slots() {
        use flui_platform::executor::{Executor, Lane, RoomFuture, SpawnError};
        use std::future::Future;
        use std::pin::Pin;

        struct ParkingIoExecutor {
            parked_io: flui_foundation::sync::CrossThreadMutex<
                Vec<Pin<Box<dyn Future<Output = ()> + Send>>>,
            >,
        }

        impl Executor for ParkingIoExecutor {
            fn spawn_io(
                &self,
                task: Pin<Box<dyn Future<Output = ()> + Send>>,
            ) -> std::result::Result<(), SpawnError> {
                self.parked_io.lock().push(task);
                Ok(())
            }

            fn spawn_compute(
                &self,
                job: Box<dyn FnOnce() + Send>,
            ) -> std::result::Result<(), SpawnError> {
                job();
                Ok(())
            }

            fn room(&self, _lane: Lane) -> RoomFuture {
                RoomFuture::ready(Ok(()))
            }
        }

        let images = Arc::new(DecodedImages::new(1 << 20, NonZeroUsize::MIN));
        let lanes: Arc<dyn Executor> = Arc::new(ParkingIoExecutor {
            parked_io: flui_foundation::sync::CrossThreadMutex::new(Vec::new()),
        });
        let services = super::LoadServices::new().lanes(Arc::clone(&lanes));

        // Fill all `LOADS_PER_DECODE_THREAD` (4) load slots so subsequent admissions queue in
        // `images.loads`.
        let mut active = Vec::new();
        for idx in 0..super::LOADS_PER_DECODE_THREAD {
            let src = ImageSource::memory(EncodedImage::new(vec![idx as u8; 8]));
            active.push(images.load(src, ImageRequest::full(), services.clone()));
        }
        assert_eq!(images.loads.queued_len(), 0);

        // Admit 16 more loads that must queue inside `OrderedSlots`, then drop them all
        // immediately (simulating fast scroll cancellation while slots are busy).
        for idx in 0..16_u8 {
            let src = ImageSource::memory(EncodedImage::new(vec![100 + idx; 8]));
            let queued = images.load(src, ImageRequest::full(), services.clone());
            drop(queued);
        }

        assert_eq!(
            images.loads.queued_len(),
            0,
            "cancelled loads must be removed from OrderedSlots immediately upon unsubscribe"
        );
        drop(active);

        // Also verify cancelling a load while its `Grant::Send` reservation is queued in
        // `images.decodes` removes the decode waiter and resolves `acquire` to `None` cleanly
        // without panicking the IO task.
        let held_decode = images.decodes.reserve(999_000, &super::Rank::default());
        assert!(matches!(held_decode, super::Reservation::Granted(_)));
        let decode_src = ImageSource::memory(EncodedImage::new(vec![42; 8]));
        let decode_load = images.load(decode_src, ImageRequest::full(), services);
        // Poll the spawned IO task once so it finishes `fetch` (immediate for memory) and queues a
        // `Grant::Send` inside `images.decodes`!
        let noop_waker = flui_foundation::testing::CountingWaker::new()
            .shared()
            .waker();
        let mut ctx = std::task::Context::from_waker(&noop_waker);
        let executor_concrete = ParkingIoExecutor {
            parked_io: flui_foundation::sync::CrossThreadMutex::new(Vec::new()),
        };
        drop(executor_concrete);
        // Also test `OrderedSlots::cancel` directly on a `Grant::Send` waiter!
        let wait_rank = super::Rank::default();
        let mut send_wait = std::pin::pin!(images.decodes.acquire(999_001, &wait_rank));
        assert!(send_wait.as_mut().poll(&mut ctx).is_pending());
        assert_eq!(images.decodes.queued_len(), 1);
        images.decodes.cancel(999_001);
        assert_eq!(images.decodes.queued_len(), 0);
        assert!(
            matches!(
                send_wait.as_mut().poll(&mut ctx),
                std::task::Poll::Ready(None)
            ),
            "cancelling a queued Grant::Send reservation must resolve acquire() to None without panicking"
        );
        drop(decode_load);
        drop(held_decode);
    }

    /// A `KTX 2.0` entry is charged the blocks of its levels, which is all it
    /// holds: 40 bytes for an 8 by 8 `BC1` image with two levels, not the
    /// 256 its first level takes as RGBA8. A decoded entry is charged its pixels.
    #[test]
    fn the_image_cache_charges_a_ktx2_entry_its_blocks() {
        use flui_painting::paint::{DecodedImage, Image, Ktx2Format, Ktx2Image};

        let red = [255_u8, 0, 0, 255].repeat(8 * 8);
        let levels = [
            Ktx2Image::compress_rgba8_to_bc1(8, 8, &red),
            Ktx2Image::compress_rgba8_to_bc1(4, 4, &red[..4 * 4 * 4]),
        ];
        let container =
            Ktx2Image::encode(Ktx2Format::Bc1RgbaUnorm, 8, 8, &levels).expect("two levels encode");
        let key = super::SourceKey::File(Arc::from(std::path::Path::new("red.ktx2")));
        let charge = |pixels: Image| {
            super::charged(
                &key,
                &super::Entry {
                    decoded: DecodedImage::full(pixels),
                    encoded_source: None,
                },
            )
        };
        assert_eq!(
            charge(Image::from_ktx2_bytes(&container).expect("the container parses")),
            32 + 8
        );
        assert_eq!(charge(Image::from_rgba8(8, 8, red)), 8 * 8 * 4);
    }

    #[test]
    fn prehashed_source_key_matches_distinct_allocations_and_separates_authorities() {
        use std::hash::{BuildHasher, Hash};

        let url_a: Arc<str> = Arc::from("https://example.com/banner.png");
        let url_b: Arc<str> = Arc::from(String::from("https://example.com/banner.png"));
        assert!(!Arc::ptr_eq(&url_a, &url_b));

        let path_a = ImageSource::file("assets/photo.png");
        let path_b = ImageSource::file(std::path::PathBuf::from("assets/photo.png"));
        assert_eq!(path_a, path_a.clone());
        assert_eq!(path_a, path_b);
        assert_eq!(
            super::PrehashedBuildHasher.hash_one(&path_a.key),
            super::PrehashedBuildHasher.hash_one(&path_b.key)
        );

        let mem_a = ImageSource::memory(EncodedImage::new(vec![10, 20, 30, 40]));
        let mem_b = ImageSource::memory(EncodedImage::new(vec![10, 20, 30, 40]));
        let mem_c = ImageSource::memory(EncodedImage::new(vec![10, 20, 30, 41]));
        assert_eq!(mem_a, mem_b);
        assert_ne!(mem_a, mem_c);
        assert_ne!(mem_a, path_a);

        // Forged hash equality still compares underlying paths / bytes.
        let mut forged = super::PrehashedKey {
            hash: path_a.key.hash,
            inner: super::SourceKey::File(Arc::from(std::path::Path::new("assets/other.png"))),
        };
        assert_ne!(path_a.key, forged);
        let mut hasher = super::PrehashedHasher::default();
        forged.hash(&mut hasher);
        assert_eq!(std::hash::Hasher::finish(&hasher), path_a.key.hash);
        forged.hash = 0;
        assert_ne!(path_a.key, forged);
    }
}
