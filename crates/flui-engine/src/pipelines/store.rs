//! The compiled code of a context's pipelines, kept between runs in the application's
//! machine-local storage.
//!
//! What is kept depends on the backend. A Vulkan driver compiles each pipeline into a
//! `wgpu::PipelineCache` and hands its data back on request. Desktop drivers keep a disk cache
//! of their own; Android's Vulkan drivers do not, and there every launch would compile every
//! pipeline again. On Direct3D 12 the slow part is not the driver's: wgpu compiles each shader
//! to bytecode with a system library, at every launch, so the engine keeps that bytecode
//! (`crate::device::bytecode`, ADR-0519). Every other backend keeps nothing here.
//!
//! [`PipelineStore::load`] seeds a context with what the last run saved, and
//! [`PipelineStore::save`] writes it back from the pipeline warm-up, off the frame path: after
//! the likely pipelines, after each 64 and when nothing is left (ADR-0513 §4). A pipeline a
//! frame builds after that is not saved before the warm-up's next order: the platform stops
//! admitting storage writes before the context retires, so a save there would be refused.
//!
//! The value is one [`Storage`] name, [`PIPELINE_CACHE`], written with
//! [`WriteMode::Replace`]: the platform store stages each write in a file of
//! its own and renames it over the value (`flui_native::storage::FileStore`),
//! so a run killed mid-write leaves the previous value whole. What is stored
//! is an envelope ([`encode`]) that names what the data is for (an adapter, or the compiler of
//! the bytecode) and hashes it, because `wgpu::Device::create_pipeline_cache` and Direct3D
//! trust their bytes: they check only a header, and the driver reads the rest. Bytes the
//! envelope does not prove ([`decode`]) are never handed to either; the value is
//! emptied instead, so it is not read again, and the context starts cold.

use std::sync::Arc;

use flui_foundation::sync::CrossThreadMutex;
use flui_platform::{Storage, StorageError, StorageName, WriteMode};
use std::hash::Hasher as _;

#[cfg(any(windows, all(test, feature = "testing", not(target_arch = "wasm32"))))]
use crate::device::bytecode::shipped::ShippedBytecode;
#[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
use crate::device::bytecode::{Bytecode, Compiler, MalformedPayload};
use crate::device::pipeline_device::KeptCode;

/// The [`Storage`] name the engine keeps the compiled code of its pipelines under:
/// this machine's, which another machine's driver may not be able to
/// use.
///
/// The engine alone writes it.
/// [`GpuContext::load_pipeline_cache`](crate::GpuContext::load_pipeline_cache)
/// hands the driver what it finds there, so a host that gives other code the
/// same storage keeps this name from it.
pub const PIPELINE_CACHE: StorageName = StorageName::machine_local("gpu-pipeline-cache");

/// The longest envelope read or written, in bytes. What is kept of the
/// engine's pipelines is a few megabytes at most; anything longer is not one.
pub(crate) const MAX_ENVELOPE_BYTES: u64 = 64 * 1024 * 1024;

/// The first bytes of every envelope, and its format's version.
const TAG: [u8; 8] = *b"FLUIPLC1";

/// The bytes of the envelope's digest, an `FxHasher` sum: it catches a value
/// torn or altered by accident, which is what a name only the engine writes
/// can suffer (see [`PipelineStore::load`]).
const DIGEST_BYTES: usize = 8;

/// Why stored bytes are not what this context keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// Longer than [`MAX_ENVELOPE_BYTES`].
    TooLarge,
    /// Not an envelope of this format.
    Tag,
    /// An envelope for another adapter, driver family or compiler.
    OtherAdapter,
    /// Shorter than its header or than the payload it announces.
    Truncated,
    /// Longer than the payload it announces.
    Extended,
    /// The digest does not match the key and the payload.
    Corrupt,
}

/// The envelope of `payload`, which is for whoever has the key `key` ([`KeptAs::key`]):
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

/// The payload `envelope` holds for the key `key`:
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

/// How a device's compiled code is kept.
enum KeptAs {
    /// As the data of its driver's cache, for the adapter of this key.
    DriversData { adapter: String },
    /// As bytecode, which is no adapter's own.
    #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
    Bytecode(Compiler),
}

impl KeptAs {
    /// `None` where the device keeps nothing: it was not given the feature its backend needs
    /// ([`code_keeping_features`](crate::device::adapter::code_keeping_features)).
    fn of(device: &wgpu::Device, adapter: &wgpu::AdapterInfo) -> Option<Self> {
        let features = device.features();
        #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
        if adapter.backend == wgpu::Backend::Dx12
            && features.contains(wgpu::Features::PASSTHROUGH_SHADERS)
        {
            return Compiler::of_system().map(Self::Bytecode);
        }
        if !features.contains(wgpu::Features::PIPELINE_CACHE) {
            return None;
        }
        wgpu::util::pipeline_cache_key(adapter).map(|adapter| Self::DriversData { adapter })
    }

    /// What the envelope of the stored data names it by.
    fn key(&self) -> &str {
        match self {
            Self::DriversData { adapter } => adapter,
            #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
            Self::Bytecode(compiler) => compiler.name(),
        }
    }
}

/// The compiled code of a context's pipelines and the storage it is saved in.
///
/// Cloned into the warm-up, whose threads save what they have built;
/// every clone names the same code.
#[derive(Clone)]
pub(crate) struct PipelineStore {
    cache_backend: CacheBackend,
    storage: Arc<dyn Storage>,
    /// Whether the code of an earlier run was taken.
    #[cfg(test)]
    seeded: bool,
}

#[derive(Clone)]
enum CacheBackend {
    Driver(DriverCache),
    #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
    Bytecode(Bytecode),
}

/// The driver's cache on a context's device. Its clones share the latest verified payload, so
/// a device rebuild reseeds the replacement device's cache without losing pipelines built
/// earlier.
#[derive(Clone)]
struct DriverCache {
    cache: wgpu::PipelineCache,
    /// The `wgpu::util::pipeline_cache_key` of the adapter the cache's
    /// device is on.
    key: Arc<str>,
    retained: Arc<CrossThreadMutex<Option<VerifiedPayload>>>,
}

impl PipelineStore {
    /// What `device` keeps, seeded with the data `storage` has for it; `None` where the device
    /// keeps nothing: another backend than Vulkan and Direct3D 12, or a device without the
    /// feature its backend needs.
    ///
    /// Never fails: a read error starts cold, and a value the
    /// envelope refuses is emptied as well, so the next run does not read it
    /// again.
    ///
    /// # Safety
    ///
    /// A value `storage` holds under [`PIPELINE_CACHE`] that decodes as an
    /// envelope carries bytes that [`Self::save`] wrote: for `adapter`'s key, what
    /// `wgpu::PipelineCache::get_data` returned on an adapter with the same
    /// `pipeline_cache_key`; for the compiler's, bytecode it answered with.
    /// The envelope's digest catches a value torn or altered by
    /// accident, not one forged, so no other code may write that name.
    #[expect(
        unsafe_code,
        reason = "the stored bytes reach unsafe calls of wgpu, whose contracts only the storage's writer can keep"
    )]
    pub(crate) async unsafe fn load(
        device: &wgpu::Device,
        adapter: &wgpu::AdapterInfo,
        storage: Arc<dyn Storage>,
    ) -> Option<Self> {
        let kept_as = KeptAs::of(device, adapter)?;
        let payload = read(kept_as.key(), &*storage).await;
        Some(Self::with(device, kept_as, payload, storage).await)
    }

    /// Nothing kept yet for `device`, and what it compiles saved to `storage`, for a
    /// context whose stored data was not read; `None` where that device keeps nothing.
    pub(crate) fn cold(
        device: &wgpu::Device,
        adapter: &wgpu::AdapterInfo,
        storage: Arc<dyn Storage>,
    ) -> Option<Self> {
        let kept_as = KeptAs::of(device, adapter)?;
        Some(pollster::block_on(Self::with(
            device, kept_as, None, storage,
        )))
    }

    /// What `device` keeps as `kept_as`, from `payload`, which an envelope for its key held.
    async fn with(
        device: &wgpu::Device,
        kept_as: KeptAs,
        payload: Option<Arc<[u8]>>,
        storage: Arc<dyn Storage>,
    ) -> Self {
        let (cache_backend, seeded) = match kept_as {
            KeptAs::DriversData { adapter } => {
                let key: Arc<str> = adapter.into();
                let verified = payload.map(|bytes| VerifiedPayload {
                    key: Arc::clone(&key),
                    bytes,
                });
                let cache = DriverCache::seeded(device, key, verified, &*storage).await;
                let seeded = cache.retained.lock().is_some();
                (CacheBackend::Driver(cache), seeded)
            }
            #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
            KeptAs::Bytecode(compiler) => {
                let earlier = payload.and_then(|payload| {
                    Bytecode::from_payload(compiler.clone(), &payload)
                        .inspect_err(|MalformedPayload| {
                            tracing::info!("the stored bytecode is malformed; starting cold");
                            empty(&*storage);
                        })
                        .ok()
                });
                let seeded = earlier.is_some();
                let bytecode = earlier.unwrap_or_else(|| Bytecode::empty(compiler));
                // Away from Windows the compiler is a stand-in, and no device takes this bytecode.
                #[cfg(windows)]
                let bytecode = bytecode.shipping(ShippedBytecode::of_the_engine());
                (CacheBackend::Bytecode(bytecode), seeded)
            }
        };
        tracing::debug!(seeded, "compiled code is kept between runs");
        Self {
            cache_backend,
            storage,
            #[cfg(test)]
            seeded,
        }
    }

    /// Invalidates the retained cache payload for corruption and empties
    /// [`PIPELINE_CACHE`] in storage so a subsequent [`Self::restart`] or
    /// launch starts cold.
    #[cfg(test)]
    pub(crate) fn invalidate(&self) {
        if let CacheBackend::Driver(driver) = &self.cache_backend {
            let dropped = driver.retained.lock().take();
            drop(dropped);
        }
        empty(&*self.storage);
    }

    /// The store with `shipped` in place of the bytecode built into the engine.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn shipping(self, shipped: ShippedBytecode) -> Self {
        let CacheBackend::Bytecode(bytecode) = self.cache_backend else {
            panic!("the device keeps no bytecode");
        };
        Self {
            cache_backend: CacheBackend::Bytecode(bytecode.shipping(shipped)),
            ..self
        }
    }

    /// The store with its bytecode compiled by `compiler` from now on.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn compiled_by(self, compiler: Compiler) -> Self {
        let CacheBackend::Bytecode(bytecode) = self.cache_backend else {
            panic!("the device keeps no bytecode");
        };
        Self {
            cache_backend: CacheBackend::Bytecode(bytecode.compiled_by(compiler)),
            ..self
        }
    }

    /// What `device`, a rebuilt device on `adapter`, keeps, saved to
    /// the same storage. A driver's cache is reseeded from the last valid loaded or saved payload
    /// when `adapter`'s cache key matches, and cold only when no valid payload
    /// exists for that adapter or the cache was invalidated for corruption. Bytecode is no
    /// device's, and stays.
    /// `None` where `device` keeps nothing.
    pub(crate) fn restart(
        self,
        device: &wgpu::Device,
        adapter: &wgpu::AdapterInfo,
    ) -> Option<Self> {
        let kept_as = KeptAs::of(device, adapter)?;
        let retained = match (&kept_as, &self.cache_backend) {
            #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
            (KeptAs::Bytecode(_), CacheBackend::Bytecode(_)) => return Some(self),
            (KeptAs::DriversData { adapter }, CacheBackend::Driver(lost)) => lost
                .retained
                .lock()
                .clone()
                .filter(|verified| *verified.key == **adapter)
                .map(|verified| verified.bytes),
            #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
            _ => None,
        };
        Some(pollster::block_on(Self::with(
            device,
            kept_as,
            retained,
            self.storage,
        )))
    }

    /// The code every pipeline of the context is created with.
    pub(crate) fn code(&self) -> KeptCode {
        match &self.cache_backend {
            CacheBackend::Driver(driver) => KeptCode::Driver(driver.cache.clone()),
            #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
            CacheBackend::Bytecode(bytecode) => KeptCode::Bytecode(bytecode.clone()),
        }
    }

    /// Whether the code of an earlier run was taken.
    #[cfg(test)]
    pub(crate) const fn is_seeded(&self) -> bool {
        self.seeded
    }

    /// Hand what is kept to the storage. The storage accepts it before
    /// this returns and writes it on its own threads; how the write ends is
    /// not awaited, since a lost write costs the next launch only the
    /// compilation it would have saved.
    ///
    /// Runs the storage's code, which may panic.
    pub(crate) fn save(&self) {
        let envelope = match &self.cache_backend {
            CacheBackend::Driver(driver) => driver.cache.get_data().and_then(|data| {
                let envelope = encode(&driver.key, &data);
                if envelope.is_none() {
                    tracing::warn!(len = data.len(), "the pipeline cache is too large to save");
                    return None;
                }
                let verified = VerifiedPayload {
                    key: Arc::clone(&driver.key),
                    bytes: Arc::from(data),
                };
                let replaced = driver.retained.lock().replace(verified);
                drop(replaced);
                envelope
            }),
            #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
            CacheBackend::Bytecode(bytecode) => bytecode
                .unsaved_payload()
                .and_then(|payload| encode(bytecode.compiler_name(), &payload)),
        };
        let Some(envelope) = envelope else {
            return;
        };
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
        crate::pulse::beat();
        if let Some(caught) = caught.into_caught() {
            #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
            if let CacheBackend::Bytecode(bytecode) = &store.cache_backend {
                bytecode.save_again();
            }
            crate::error::log_contained(caught, "the storage panicked saving the pipeline cache");
        }
    }
}

impl DriverCache {
    /// A cache on `device` made from `verified`, or a cold one.
    async fn seeded(
        device: &wgpu::Device,
        key: Arc<str>,
        verified: Option<VerifiedPayload>,
        storage: &dyn Storage,
    ) -> Self {
        let (cache, retained) = seed_cache(device, verified, storage).await;
        Self {
            cache,
            key,
            retained: Arc::new(CrossThreadMutex::new(retained)),
        }
    }
}

/// The payload `storage` holds for `key`. A value that cannot be read, or that the envelope
/// refuses, is none, and is emptied where it is there.
async fn read(key: &str, storage: &dyn Storage) -> Option<Arc<[u8]>> {
    let stored = match storage.read(&PIPELINE_CACHE, MAX_ENVELOPE_BYTES).await {
        Ok(stored_value) => stored_value.bytes?,
        Err(StorageError::TooLarge { len, .. }) => {
            tracing::warn!(len, "the stored pipeline cache is too large; starting cold");
            empty(storage);
            return None;
        }
        Err(error) => {
            tracing::debug!(%error, "the stored pipeline cache cannot be read; starting cold");
            return None;
        }
    };
    match decode(key, &stored) {
        Ok(payload) => payload.map(Arc::from),
        Err(refusal) => {
            tracing::info!(
                ?refusal,
                "the stored pipeline cache is refused; starting cold"
            );
            empty(storage);
            None
        }
    }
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
    /// Red-check: have `PipelineStore::restart` keep nothing of what was
    /// retained, and `rebuilt.is_seeded()` is `false`.
    /// ```diff
    /// src/pipelines/store.rs
    /// -                .filter(|verified| *verified.key == **adapter)
    /// +                .filter(|_| false)
    /// ```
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

    /// On Direct3D 12 a context saves the bytecode it compiled and the next one has it; a
    /// rebuilt device keeps it without a read. What another compiler left, or bytes that are no
    /// entries, are emptied, and the context starts cold.
    ///
    /// Red-check: start `PipelineStore::restart` cold and the rebuilt device
    /// compiles again.
    /// ```diff
    /// src/pipelines/store.rs
    /// -            (KeptAs::Bytecode(_), CacheBackend::Bytecode(_)) => return Some(self),
    /// +            (KeptAs::Bytecode(_), CacheBackend::Bytecode(_)) => None,
    /// ```
    ///
    /// Red-check: drop the `empty` after `Bytecode::from_payload` and the
    /// malformed value stays.
    /// ```diff
    /// src/pipelines/store.rs
    /// -                            empty(&*storage);
    /// ```
    #[test]
    #[cfg(all(feature = "testing", not(windows)))]
    #[expect(
        unsafe_code,
        reason = "tests `PipelineStore::load`, and no driver is handed what it reads"
    )]
    fn bytecode_is_saved_and_found_by_the_next_context_and_by_a_rebuilt_device() {
        use std::sync::Arc;

        use super::{CacheBackend, PIPELINE_CACHE, PipelineStore};
        use crate::{
            device::bytecode::{Compiler, hlsl::Hlsl},
            tests::support::noop_device_and_queue_with,
        };

        let (device, _queue) = noop_device_and_queue_with(wgpu::Features::PASSTHROUGH_SHADERS);
        let direct3d = wgpu::AdapterInfo {
            backend: wgpu::Backend::Dx12,
            ..device.adapter_info()
        };
        let stage = Hlsl {
            source: "text".to_owned(),
            entry_point: "main".to_owned(),
            profile: "ps_5_1".to_owned(),
        };
        let compile = |store: &PipelineStore| {
            let CacheBackend::Bytecode(bytecode) = &store.cache_backend else {
                panic!("a Direct3D 12 device keeps bytecode");
            };
            bytecode.compiles(&stage)
        };
        let storage = flui_platform::testing::MemoryStorage::new();
        let shared: Arc<dyn flui_platform::Storage> = Arc::new(storage.clone());
        let load = || {
            // SAFETY: a no-op device creates nothing from what is read.
            let loading = unsafe { PipelineStore::load(&device, &direct3d, Arc::clone(&shared)) };
            pollster::block_on(loading).expect("a Direct3D 12 device keeps something")
        };

        let first = load();
        assert!(!first.is_seeded());
        assert!(compile(&first), "nothing was stored");
        first.save();
        let saved = storage.contents(&PIPELINE_CACHE).expect("saved");
        storage.put(&PIPELINE_CACHE, b"no save after this");
        first.save();
        assert_eq!(
            storage.contents(&PIPELINE_CACHE).as_deref(),
            Some(&b"no save after this"[..]),
            "nothing was compiled since"
        );
        let rebuilt = first
            .restart(&device, &direct3d)
            .expect("the rebuilt device keeps it");
        assert!(!compile(&rebuilt), "the run compiled it before");

        storage.put(&PIPELINE_CACHE, saved);
        let next = load();
        assert!(next.is_seeded());
        assert!(!compile(&next), "the run before compiled it");

        let refused = [
            encode("another compiler", b"").expect("a small envelope"),
            encode(
                Compiler::of_system().expect("a test has one").name(),
                b"no entries",
            )
            .expect("a small envelope"),
        ];
        for envelope in refused {
            storage.put(&PIPELINE_CACHE, envelope);
            let cold = load();
            assert!(!cold.is_seeded());
            assert_eq!(storage.contents(&PIPELINE_CACHE), Some(Vec::new()));
        }
    }

    /// A save the storage panics in is made up for by the next one.
    ///
    /// Red-check: leave `save_again` out of `PipelineStore::save_contained` and
    /// nothing is stored.
    /// ```diff
    /// src/pipelines/store.rs
    /// -                bytecode.save_again();
    /// ```
    #[test]
    #[cfg(all(feature = "testing", not(windows)))]
    fn a_save_the_storage_panicked_in_is_made_again() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        use flui_platform::{
            CopiedAside, Storage, StorageFuture, StorageName, StoredValue, StoredVersion,
            WriteMode, testing::MemoryStorage,
        };

        use super::{CacheBackend, PIPELINE_CACHE, PipelineStore};
        use crate::{
            device::{bytecode::hlsl::Hlsl, domain::DeviceDomain},
            tests::support::noop_device_and_queue_with,
        };

        /// Panics in its first write.
        struct BrokenOnce(MemoryStorage, AtomicBool);

        impl Storage for BrokenOnce {
            fn read(&self, name: &StorageName, limit: u64) -> StorageFuture<StoredValue> {
                self.0.read(name, limit)
            }

            fn publish(
                &self,
                name: &StorageName,
                bytes: Vec<u8>,
                mode: WriteMode,
            ) -> StorageFuture<StoredVersion> {
                assert!(self.1.swap(true, Ordering::Relaxed), "the first write");
                self.0.publish(name, bytes, mode)
            }

            fn copy_aside(&self, name: &StorageName) -> StorageFuture<CopiedAside> {
                self.0.copy_aside(name)
            }
        }

        let (device, queue) = noop_device_and_queue_with(wgpu::Features::PASSTHROUGH_SHADERS);
        let direct3d = wgpu::AdapterInfo {
            backend: wgpu::Backend::Dx12,
            ..device.adapter_info()
        };
        let domain = DeviceDomain::new(Arc::clone(&device), queue);
        let storage = MemoryStorage::new();
        let broken = BrokenOnce(storage.clone(), AtomicBool::new(false));
        let store = PipelineStore::cold(&device, &direct3d, Arc::new(broken))
            .expect("a Direct3D 12 device keeps something");
        let CacheBackend::Bytecode(bytecode) = &store.cache_backend else {
            panic!("a Direct3D 12 device keeps bytecode");
        };
        assert!(bytecode.compiles(&Hlsl {
            source: "text".to_owned(),
            entry_point: "main".to_owned(),
            profile: "ps_5_1".to_owned(),
        }));
        PipelineStore::save_contained(&domain, Some(&store));
        assert_eq!(storage.contents(&PIPELINE_CACHE), None);
        PipelineStore::save_contained(&domain, Some(&store));
        assert!(storage.contents(&PIPELINE_CACHE).is_some());
    }
}
