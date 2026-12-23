//! The driver's pipeline cache, kept between runs in the application's
//! machine-local storage.
//!
//! A Vulkan driver compiles each pipeline into a `wgpu::PipelineCache` and
//! hands its data back on request. Desktop drivers keep a disk cache of their
//! own; Android's Vulkan drivers do not, and there every launch would compile
//! every pipeline again. [`PipelineStore::load`] seeds a context's cache with
//! what the last run saved, and [`PipelineStore::save`] writes it back from
//! the pipeline worker, off the frame path: after each format's first set,
//! after each hand-over of a set it grew,
//! and when it runs out of work with something unsaved (ADR-0456 §6). A pipeline a
//! frame builds after that is not saved before the worker's next order: the
//! platform stops admitting storage writes before the context retires, so a
//! save there would be refused.
//!
//! The value is one [`Storage`] name, [`PIPELINE_CACHE`], written with
//! [`WriteMode::Replace`]: the platform store stages each write in a file of
//! its own and renames it over the value (`flui_native::storage::FileStore`),
//! so a run killed mid-write leaves the previous value whole. What is stored
//! is an envelope ([`encode`]) that names the adapter the data is for and
//! hashes it, because `wgpu::Device::create_pipeline_cache` trusts its bytes:
//! wgpu checks only their header, and the driver reads the rest. Bytes the
//! envelope does not prove ([`decode`]) are never handed to wgpu; the value is
//! emptied instead, so it is not read again, and the context starts cold.

use std::sync::Arc;

use flui_foundation::sync::CrossThreadMutex;
use flui_platform::{Storage, StorageError, StorageName, WriteMode};
use std::hash::Hasher as _;

/// The [`Storage`] name the engine keeps the driver's pipeline cache under:
/// this machine's compiled pipelines, which another machine's driver cannot
/// use.
///
/// The engine alone writes it.
/// [`GpuContext::load_pipeline_cache`](crate::GpuContext::load_pipeline_cache)
/// hands the driver what it finds there, so a host that gives other code the
/// same storage keeps this name from it.
pub const PIPELINE_CACHE: StorageName = StorageName::machine_local("gpu-pipeline-cache");

/// The longest envelope read or written, in bytes. A driver's cache for the
/// engine's pipelines is a few megabytes at most; anything longer is not one.
pub(crate) const MAX_ENVELOPE_BYTES: u64 = 64 * 1024 * 1024;

/// The first bytes of every envelope, and its format's version.
const TAG: [u8; 8] = *b"FLUIPLC1";

/// The bytes of the envelope's digest, an `FxHasher` sum: it catches a value
/// torn or altered by accident, which is what a name only the engine writes
/// can suffer (see [`PipelineStore::load`]).
const DIGEST_BYTES: usize = 8;

/// Why stored bytes are not a pipeline cache for this adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// Longer than [`MAX_ENVELOPE_BYTES`].
    TooLarge,
    /// Not an envelope of this format.
    Tag,
    /// An envelope for another adapter or driver family.
    OtherAdapter,
    /// Shorter than its header or than the payload it announces.
    Truncated,
    /// Longer than the payload it announces.
    Extended,
    /// The digest does not match the adapter key and the payload.
    Corrupt,
}

/// The envelope of `payload`, the data `wgpu::PipelineCache::get_data`
/// returned on an adapter whose `wgpu::util::pipeline_cache_key` is `key`:
///
/// | bytes | content |
/// |---|---|
/// | 8 | [`TAG`] |
/// | 4 | the key's length, `u32` little-endian |
/// | key's length | the key, UTF-8 |
/// | 8 | the payload's length, `u64` little-endian |
/// | 8 | `FxHasher` sum of the key's length, the key and the payload, little-endian |
/// | payload's length | the payload |
///
/// `None` when the envelope would be longer than [`MAX_ENVELOPE_BYTES`],
/// checked before anything is copied.
pub(crate) fn encode(key: &str, payload: &[u8]) -> Option<Vec<u8>> {
    let key_len = u32::try_from(key.len()).ok()?;
    let payload_len = u64::try_from(payload.len()).ok()?;
    let header = TAG.len() + 4 + key.len() + 8 + DIGEST_BYTES;
    let total = u64::try_from(header).ok()?.checked_add(payload_len)?;
    if total > MAX_ENVELOPE_BYTES {
        return None;
    }
    let mut envelope = Vec::with_capacity(usize::try_from(total).ok()?);
    envelope.extend_from_slice(&TAG);
    envelope.extend_from_slice(&key_len.to_le_bytes());
    envelope.extend_from_slice(key.as_bytes());
    envelope.extend_from_slice(&payload_len.to_le_bytes());
    envelope.extend_from_slice(&digest(key_len, key.as_bytes(), payload));
    envelope.extend_from_slice(payload);
    Some(envelope)
}

/// The payload `envelope` holds for the adapter whose cache key is `key`:
/// `Ok(None)` for an empty value, which is what a refused value is replaced
/// with, since a [`Storage`] cannot delete one.
///
/// # Errors
/// The [`Refusal`] of the first check `envelope` fails; its payload is never
/// returned then.
pub(crate) fn decode<'a>(key: &str, envelope: &'a [u8]) -> Result<Option<&'a [u8]>, Refusal> {
    if envelope.is_empty() {
        return Ok(None);
    }
    if u64::try_from(envelope.len())
        .ok()
        .is_none_or(|len| len > MAX_ENVELOPE_BYTES)
    {
        return Err(Refusal::TooLarge);
    }
    let mut rest = envelope;
    if take(&mut rest, TAG.len())? != TAG {
        return Err(Refusal::Tag);
    }
    let key_len = u32::from_le_bytes(array(take(&mut rest, 4)?));
    let stored_key = take(
        &mut rest,
        usize::try_from(key_len).map_err(|_| Refusal::Truncated)?,
    )?;
    if stored_key != key.as_bytes() {
        return Err(Refusal::OtherAdapter);
    }
    let payload_len = u64::from_le_bytes(array(take(&mut rest, 8)?));
    let stored_digest = take(&mut rest, DIGEST_BYTES)?;
    let held = u64::try_from(rest.len()).map_err(|_| Refusal::TooLarge)?;
    if held < payload_len {
        return Err(Refusal::Truncated);
    }
    if held > payload_len {
        return Err(Refusal::Extended);
    }
    if digest(key_len, stored_key, rest) != stored_digest {
        return Err(Refusal::Corrupt);
    }
    Ok(Some(rest))
}

/// The first `len` bytes of `rest`, which keeps what follows them.
fn take<'a>(rest: &mut &'a [u8], len: usize) -> Result<&'a [u8], Refusal> {
    if rest.len() < len {
        return Err(Refusal::Truncated);
    }
    let (head, tail) = rest.split_at(len);
    *rest = tail;
    Ok(head)
}

/// `bytes` as an array; [`take`] took exactly `N` of them.
fn array<const N: usize>(bytes: &[u8]) -> [u8; N] {
    bytes
        .try_into()
        .expect("BUG: take returns exactly the length it was asked for")
}

fn digest(key_len: u32, key: &[u8], payload: &[u8]) -> [u8; DIGEST_BYTES] {
    let mut hasher = rustc_hash::FxHasher::default();
    hasher.write_u32(key_len);
    hasher.write(key);
    hasher.write(payload);
    hasher.finish().to_le_bytes()
}

/// Cache payload bytes proven to come from `wgpu::PipelineCache::get_data`
/// on an adapter whose `pipeline_cache_key` is `key`.
#[derive(Clone)]
struct VerifiedPayload {
    key: Arc<str>,
    bytes: Arc<[u8]>,
}

/// A context's pipeline cache and the storage its data is saved in.
///
/// Cloned into the warm-up worker, which saves what it has built;
/// every clone names the same cache and shares the latest verified payload so
/// a device rebuild reseeds the replacement device's cache without losing
/// pipelines built earlier.
#[derive(Clone)]
pub(crate) struct PipelineStore {
    cache: wgpu::PipelineCache,
    /// The `wgpu::util::pipeline_cache_key` of the adapter the cache's
    /// device is on.
    key: Arc<str>,
    storage: Arc<dyn Storage>,
    retained: Arc<CrossThreadMutex<Option<VerifiedPayload>>>,
    /// Whether wgpu took the stored data the cache was created from.
    #[cfg(test)]
    seeded: bool,
}

impl PipelineStore {
    /// `device`'s pipeline cache, seeded with the data `storage` kept for
    /// `adapter`; `None` where the device has no pipeline cache (another
    /// backend than Vulkan, or a device without
    /// [`wgpu::Features::PIPELINE_CACHE`]).
    ///
    /// Never fails: a read error leaves the cache cold, and a value the
    /// envelope refuses is emptied as well, so the next run does not read it
    /// again.
    ///
    /// # Safety
    ///
    /// A value `storage` holds under [`PIPELINE_CACHE`] that decodes as an
    /// envelope for `adapter` carries bytes that `wgpu::PipelineCache::get_data`
    /// returned on an adapter with the same `pipeline_cache_key`: [`Self::save`]
    /// wrote it. The envelope's digest catches a value torn or altered by
    /// accident, not one forged, so no other code may write that name.
    #[expect(
        unsafe_code,
        reason = "the stored bytes reach wgpu's unsafe `create_pipeline_cache`, whose contract only the storage's writer can keep"
    )]
    pub(crate) async unsafe fn load(
        device: &wgpu::Device,
        adapter: &wgpu::AdapterInfo,
        storage: Arc<dyn Storage>,
    ) -> Option<Self> {
        let key: Arc<str> = cache_key(device, adapter)?.into();
        let held = match storage.read(&PIPELINE_CACHE, MAX_ENVELOPE_BYTES).await {
            Ok(stored) => stored.bytes,
            Err(StorageError::TooLarge { len, .. }) => {
                tracing::warn!(len, "the stored pipeline cache is too large; starting cold");
                empty(&*storage);
                None
            }
            Err(error) => {
                tracing::debug!(%error, "the stored pipeline cache cannot be read; starting cold");
                None
            }
        };
        let verified = match held.as_deref().map(|bytes| decode(&key, bytes)) {
            Some(Ok(Some(payload))) => Some(VerifiedPayload {
                key: Arc::clone(&key),
                bytes: Arc::from(payload),
            }),
            Some(Ok(None)) | None => None,
            Some(Err(refusal)) => {
                tracing::info!(
                    ?refusal,
                    "the stored pipeline cache is refused; starting cold"
                );
                empty(&*storage);
                None
            }
        };
        let (cache, retained) = seed_cache(device, verified, &*storage).await;
        let seeded = retained.is_some();
        tracing::debug!(seeded, "pipeline cache created");
        Some(Self {
            cache,
            key,
            storage,
            retained: Arc::new(CrossThreadMutex::new(retained)),
            #[cfg(test)]
            seeded,
        })
    }

    /// A cold cache on `device` for `adapter`, saved to `storage`, for a
    /// context whose stored data was not read; `None` where that device has
    /// no pipeline cache.
    pub(crate) fn cold(
        device: &wgpu::Device,
        adapter: &wgpu::AdapterInfo,
        storage: Arc<dyn Storage>,
    ) -> Option<Self> {
        let key = cache_key(device, adapter)?;
        Some(Self {
            cache: cold_cache(device),
            key: key.into(),
            storage,
            retained: Arc::new(CrossThreadMutex::new(None)),
            #[cfg(test)]
            seeded: false,
        })
    }

    /// Invalidates the retained cache payload for corruption and empties
    /// [`PIPELINE_CACHE`] in storage so a subsequent [`Self::restart`] or
    /// launch starts cold.
    #[cfg(test)]
    pub(crate) fn invalidate(&self) {
        let dropped = self.retained.lock().take();
        drop(dropped);
        empty(&*self.storage);
    }

    /// A pipeline cache on `device`, a rebuilt device on `adapter`, saved to
    /// the same storage: reseeded from the last valid loaded or saved payload
    /// when `adapter`'s cache key matches, and cold only when no valid payload
    /// exists for that adapter or the cache was invalidated for corruption.
    /// `None` where `device` has no pipeline cache.
    pub(crate) fn restart(
        self,
        device: &wgpu::Device,
        adapter: &wgpu::AdapterInfo,
    ) -> Option<Self> {
        let key: Arc<str> = cache_key(device, adapter)?.into();
        let retained = self
            .retained
            .lock()
            .clone()
            .filter(|verified| verified.key == key);
        let (cache, retained) = pollster::block_on(seed_cache(device, retained, &*self.storage));
        #[cfg(test)]
        let seeded = retained.is_some();
        Some(Self {
            cache,
            key,
            storage: self.storage,
            retained: Arc::new(CrossThreadMutex::new(retained)),
            #[cfg(test)]
            seeded,
        })
    }

    /// The cache every pipeline of the context is created through.
    pub(crate) fn cache(&self) -> &wgpu::PipelineCache {
        &self.cache
    }

    /// Whether wgpu took the stored data the cache was created from.
    #[cfg(test)]
    pub(crate) const fn is_seeded(&self) -> bool {
        self.seeded
    }

    /// Hand the cache's data to the storage. The storage accepts it before
    /// this returns and writes it on its own threads; how the write ends is
    /// not awaited, since a lost write costs the next launch only the
    /// compilation it would have saved.
    ///
    /// Runs the storage's code, which may panic.
    pub(crate) fn save(&self) {
        let Some(payload) = self.cache.get_data() else {
            return;
        };
        let Some(envelope) = encode(&self.key, &payload) else {
            tracing::warn!(
                len = payload.len(),
                "the pipeline cache is too large to save"
            );
            return;
        };
        let verified = VerifiedPayload {
            key: Arc::clone(&self.key),
            bytes: Arc::from(payload),
        };
        let replaced = self.retained.lock().replace(verified);
        drop(replaced);
        drop(
            self.storage
                .publish(&PIPELINE_CACHE, envelope, WriteMode::Replace),
        );
    }

    /// Saves `store` off the frame path while `domain` is live, containing and
    /// logging any panic from the storage implementation.
    pub(crate) fn save_contained(
        domain: &crate::device::domain::DeviceDomain,
        store: Option<&Self>,
    ) {
        let Some(store) = store.filter(|_| !domain.is_lost()) else {
            return;
        };
        let mut caught = flui_foundation::panic::FirstPanic::new();
        caught.contain(|| store.save());
        crate::executor::pulse::beat();
        if let Some(payload) = caught.into_payload() {
            crate::pipelines::discard_logged(
                payload,
                "the storage panicked saving the pipeline cache",
            );
        }
    }
}

/// The key `adapter`'s cache data is stored under, when `device` has a
/// pipeline cache.
fn cache_key(device: &wgpu::Device, adapter: &wgpu::AdapterInfo) -> Option<String> {
    if !device.features().contains(wgpu::Features::PIPELINE_CACHE) {
        return None;
    }
    wgpu::util::pipeline_cache_key(adapter)
}

/// Replace the stored value with an empty one, which [`decode`] reads as
/// absent.
fn empty(storage: &dyn Storage) {
    drop(storage.publish(&PIPELINE_CACHE, Vec::new(), WriteMode::Replace));
}

/// Seeds a pipeline cache on `device` from `verified`, falling back to a cold
/// cache and emptying `storage` when wgpu refuses the payload.
#[expect(
    unsafe_code,
    reason = "VerifiedPayload holds bytes proven to come from `get_data` for `device`'s adapter key"
)]
async fn seed_cache(
    device: &wgpu::Device,
    verified: Option<VerifiedPayload>,
    storage: &dyn Storage,
) -> (wgpu::PipelineCache, Option<VerifiedPayload>) {
    let Some(verified) = verified else {
        return (cold_cache(device), None);
    };
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    // SAFETY: `VerifiedPayload` is constructed only for `device`'s adapter key
    // from `PipelineStore::load` (after `decode` verified the envelope under
    // `load`'s safety contract) or from `wgpu::PipelineCache::get_data` on a
    // live device of the same adapter key in `PipelineStore::save`.
    let (cache, _) = unsafe { create_cache(device, Some(&verified.bytes)) };
    match scope.pop().await {
        None => (cache, Some(verified)),
        // wgpu refused data the driver did not make for this device
        // (`DeviceMismatch`); the cache it answered with is an error
        // value, so a cold one replaces it.
        Some(error) => {
            tracing::info!(%error, "wgpu refused the stored pipeline cache; starting cold");
            empty(storage);
            (cold_cache(device), None)
        }
    }
}

/// A pipeline cache on `device`, from `data` when given, and whether it was.
///
/// # Safety
///
/// `data` is `None`, or bytes that `wgpu::PipelineCache::get_data` returned
/// on an adapter with the same `pipeline_cache_key` as `device`'s, unaltered:
/// wgpu checks only their header, and the driver reads the rest.
#[expect(
    unsafe_code,
    reason = "wgpu creates a pipeline cache only through an unsafe call"
)]
unsafe fn create_cache(device: &wgpu::Device, data: Option<&[u8]>) -> (wgpu::PipelineCache, bool) {
    // SAFETY: this function's contract is `create_pipeline_cache`'s: `data`
    // is `None` or bytes `get_data` returned for this adapter's key.
    let cache = unsafe {
        device.create_pipeline_cache(&wgpu::PipelineCacheDescriptor {
            label: Some("FLUI Pipeline Cache"),
            data,
            fallback: true,
        })
    };
    (cache, data.is_some())
}

/// An empty pipeline cache on `device`.
#[expect(
    unsafe_code,
    reason = "wgpu creates a pipeline cache only through an unsafe call"
)]
fn cold_cache(device: &wgpu::Device) -> wgpu::PipelineCache {
    // SAFETY: no data is handed to the driver.
    unsafe { create_cache(device, None) }.0
}

#[cfg(test)]
mod tests {
    use super::{DIGEST_BYTES, MAX_ENVELOPE_BYTES, Refusal, decode, encode};

    const KEY: &str = "wgpu_pipeline_cache_vulkan_4318_7938";
    const PAYLOAD: &[u8] = b"compiled pipelines";

    fn envelope() -> Vec<u8> {
        encode(KEY, PAYLOAD).expect("a small payload fits an envelope")
    }

    /// An envelope decodes to the payload it was made from, for its key; an
    /// empty value is absent.
    #[test]
    fn an_envelope_returns_its_payload_for_its_key() {
        assert_eq!(decode(KEY, &envelope()), Ok(Some(PAYLOAD)));
        assert_eq!(decode(KEY, &[]), Ok(None));
        let empty_payload = encode(KEY, &[]).expect("an empty payload fits");
        assert_eq!(decode(KEY, &empty_payload), Ok(Some(&[][..])));
    }

    /// Each way stored bytes can fail to be this adapter's cache is refused
    /// with its own reason, and no payload is returned.
    #[test]
    fn bytes_the_envelope_does_not_prove_are_refused_with_their_reason() {
        let whole = envelope();
        let mut flipped = whole.clone();
        let last = flipped.len() - 1;
        flipped[last] ^= 0x01;
        let mut other_tag = whole.clone();
        other_tag[7] = b'2';
        let mut extended = whole.clone();
        extended.push(0);
        let cases: [(&str, &[u8], &str, Refusal); 7] = [
            (
                "payload cut short",
                &whole[..whole.len() - 1],
                KEY,
                Refusal::Truncated,
            ),
            ("header cut short", &whole[..10], KEY, Refusal::Truncated),
            ("a byte appended", &extended, KEY, Refusal::Extended),
            ("a payload byte flipped", &flipped, KEY, Refusal::Corrupt),
            ("another format version", &other_tag, KEY, Refusal::Tag),
            (
                "another adapter's key",
                &whole,
                "wgpu_pipeline_cache_vulkan_4318_7939",
                Refusal::OtherAdapter,
            ),
            ("not an envelope", b"garbage", KEY, Refusal::Truncated),
        ];
        for (case, bytes, key, refusal) in cases {
            assert_eq!(decode(key, bytes), Err(refusal), "{case}");
        }
        assert_eq!(decode(KEY, b"not a pipeline cache"), Err(Refusal::Tag));
    }

    /// Nothing over the limit is decoded or encoded, so a run never writes
    /// what the next one refuses to read.
    #[test]
    fn an_envelope_over_the_limit_is_neither_read_nor_written() {
        let limit = usize::try_from(MAX_ENVELOPE_BYTES).expect("64 MiB fits usize");
        let over = vec![0_u8; limit + 1];
        assert_eq!(decode(KEY, &over), Err(Refusal::TooLarge));
        assert_eq!(encode(KEY, &over[..limit]), None);
        let fits = limit - (8 + 4 + KEY.len() + 8 + DIGEST_BYTES);
        let largest = encode(KEY, &over[..fits]).expect("the largest payload that fits");
        assert_eq!(largest.len(), limit);
        assert_eq!(decode(KEY, &largest), Ok(Some(&over[..fits])));
    }

    fn vulkan_adapter_and_device() -> Option<(wgpu::Adapter, wgpu::Device)> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            apply_limit_buckets: false,
        }))
        .ok()?;
        if !adapter.features().contains(wgpu::Features::PIPELINE_CACHE) {
            return None;
        }
        wgpu::util::pipeline_cache_key(&adapter.get_info())?;
        let (device, _queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("PipelineStore test device"),
                required_features: wgpu::Features::PIPELINE_CACHE,
                ..Default::default()
            }))
            .ok()?;
        Some((adapter, device))
    }

    /// A normal device rebuild reseeds the replacement device's cache from the
    /// last valid loaded or saved payload when `pipeline_cache_key` matches, so
    /// saving after a rebuild never overwrites a warmed disk cache with a cold
    /// one; a rebuild onto another adapter key or after corruption invalidation
    /// starts cold.
    ///
    /// Red-check: delegate `PipelineStore::restart` to `PipelineStore::cold`
    /// and `rebuilt.is_seeded()` is `false`.
    #[test]
    #[expect(
        unsafe_code,
        reason = "tests `PipelineStore::load`, whose storage holds only what `save` wrote"
    )]
    fn restart_reseeds_matching_adapter_and_starts_cold_on_mismatch_or_invalidation() {
        use std::sync::Arc;

        use super::{PIPELINE_CACHE, PipelineStore};

        let Some((adapter, first_device)) = vulkan_adapter_and_device() else {
            eprintln!("skipping: no Vulkan adapter with PIPELINE_CACHE");
            return;
        };
        let info = adapter.get_info();
        let storage = flui_platform::testing::MemoryStorage::new();
        let shared_storage: Arc<dyn flui_platform::Storage> = Arc::new(storage.clone());

        // Worker clone saves on the first device; restarting the owner's handle
        // on a rebuilt device of the same adapter reseeds from those saved bytes.
        let store = PipelineStore::cold(&first_device, &info, Arc::clone(&shared_storage))
            .expect("Vulkan device creates a pipeline cache");
        assert!(!store.is_seeded());
        let worker_clone = store.clone();
        worker_clone.save();
        let saved_before = storage
            .contents(&PIPELINE_CACHE)
            .expect("save published an envelope");

        let (second_device, _) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("PipelineStore rebuilt device"),
                required_features: wgpu::Features::PIPELINE_CACHE,
                ..Default::default()
            }))
            .expect("adapter creates a second device");
        let rebuilt = store
            .restart(&second_device, &info)
            .expect("rebuilt device keeps a pipeline cache");
        assert!(
            rebuilt.is_seeded(),
            "a rebuild on the same adapter reseeds from the retained payload"
        );

        // Loaded cache bytes also survive a rebuild before any new save runs.
        // SAFETY: `shared_storage` holds only the envelope `store.save()` just
        // wrote for this adapter.
        let loaded = pollster::block_on(unsafe {
            PipelineStore::load(&second_device, &info, Arc::clone(&shared_storage))
        })
        .expect("loaded cache");
        assert!(loaded.is_seeded());
        let (third_device, _) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("PipelineStore third device"),
                required_features: wgpu::Features::PIPELINE_CACHE,
                ..Default::default()
            }))
            .expect("adapter creates a third device");
        let rebuilt_from_load = loaded
            .restart(&third_device, &info)
            .expect("rebuilt from loaded cache");
        assert!(
            rebuilt_from_load.is_seeded(),
            "a loaded cache reseeds across a rebuild before any save"
        );

        // Another adapter's key starts cold without wiping the stored envelope.
        let mut other_info = info.clone();
        other_info.device = info.device.wrapping_add(1);
        let mismatched = rebuilt_from_load
            .restart(&third_device, &other_info)
            .expect("mismatched adapter still gets a cold cache");
        assert!(
            !mismatched.is_seeded(),
            "a rebuild onto a different adapter key starts cold"
        );
        assert_eq!(
            storage.contents(&PIPELINE_CACHE).as_deref(),
            Some(saved_before.as_slice()),
            "an adapter switch alone does not empty the stored envelope"
        );

        // Explicit corruption invalidation empties storage and forces a cold restart.
        rebuilt.invalidate();
        assert_eq!(
            storage.contents(&PIPELINE_CACHE),
            Some(Vec::new()),
            "invalidation empties the corrupt stored value"
        );
        let cold_after_invalidation = rebuilt
            .restart(&third_device, &info)
            .expect("invalidated store restarts cold");
        assert!(
            !cold_after_invalidation.is_seeded(),
            "an invalidated store restarts cold even on the same adapter"
        );
    }
}
