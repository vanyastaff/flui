//! The masks of the last draws, each found by the contours it was cut along.
//!
//! The contours are laid out in the pixels of the mask, so a clip that stands
//! still has the ones of the draw before, and so does one that moved by whole
//! pixels, or its copy elsewhere on the screen: each is drawn with the mask
//! there is, and nothing is cut, uploaded or drawn for it.

use std::hash::Hasher as _;

use flui_foundation::MemoryHolderKind;
use rustc_hash::{FxHashMap, FxHasher};

use crate::{
    record::clip_contour::ClipContours,
    resources::{
        memory::{DrawTick, DroppedBytes, Evicted, HolderReport, MemoryClass, MemoryHolder},
        texture_pool::{PooledTexture, TexturePool},
    },
};

/// The draws in a row a mask may go unused before its texture is given back.
/// A draw is a turn of all windows, so a window of 30 Hz finds its masks
/// beside one of 240. A clip that changes in every draw holds one texture more
/// than this beside the one it is drawn with.
const KEPT_DRAWS: u64 = 8;

/// The edges all kept masks hold at most: 16 MiB. A mask past them is drawn
/// and not kept.
const KEPT_EDGES: usize = 1 << 19;

/// Where [`KeptMasks`] keeps the mask of some contours.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct MaskKey(u64);

impl MaskKey {
    pub(crate) fn of(contours: &ClipContours) -> Self {
        let mut hasher = FxHasher::default();
        contours.hash_into(&mut hasher);
        Self(hasher.finish())
    }
}

/// See the [module](self).
#[derive(Debug, Default)]
pub(crate) struct KeptMasks {
    masks: FxHashMap<MaskKey, KeptMask>,
    /// The edges the masks hold.
    edges: usize,
    /// The replay the open frame is in.
    replay: u32,
    now: DrawTick,
    dropped: DroppedBytes,
}

#[derive(Debug)]
struct KeptMask {
    contours: ClipContours,
    texture: PooledTexture,
    /// Whether it covers each of its pixels whole.
    whole: bool,
    used: DrawTick,
    drawn: Drawn,
}

/// Whose commands draw a mask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Drawn {
    /// A frame that was submitted: any later one may read it.
    Submitted,
    /// This replay of the open frame. A caller that replays a frame in parts
    /// may give each an encoder, and submit them in an order of its own.
    /// The texture is the layer pool's to count until the frame ends.
    Open(u32),
}

/// A mask found in [`KeptMasks`].
#[derive(Debug)]
pub(crate) struct FoundMask {
    pub(crate) view: wgpu::TextureView,
    /// Whether it covers each of its pixels whole.
    pub(crate) whole: bool,
}

impl KeptMasks {
    /// A replay of the frame begins: what an earlier one drew is not read
    /// until the frame is submitted.
    pub(crate) fn begin_replay(&mut self) {
        self.replay = self.replay.wrapping_add(1);
    }

    /// The mask cut along `contours`, whose key is `key`.
    pub(crate) fn find(&mut self, key: MaskKey, contours: &ClipContours) -> Option<FoundMask> {
        let mask = self.masks.get_mut(&key)?;
        let readable = match mask.drawn {
            Drawn::Submitted => true,
            Drawn::Open(replay) => replay == self.replay,
        };
        // The key is a hash, so the contours are compared.
        if !readable || !mask.contours.cut_alike(contours) {
            return None;
        }
        mask.used = self.now;
        Some(FoundMask {
            view: mask.texture.view().clone(),
            whole: mask.whole,
        })
    }

    /// Keeps `texture`, the mask the open frame draws along `contours`, or
    /// hands it back where its place is taken or there is no room.
    pub(crate) fn keep(
        &mut self,
        key: MaskKey,
        contours: &ClipContours,
        texture: PooledTexture,
        whole: bool,
    ) -> Option<PooledTexture> {
        let edges = contours.edges().len();
        if self.masks.contains_key(&key) || edges > KEPT_EDGES - self.edges {
            return Some(texture);
        }
        self.edges += edges;
        self.masks.insert(
            key,
            KeptMask {
                contours: contours.clone(),
                texture,
                whole,
                used: self.now,
                drawn: Drawn::Open(self.replay),
            },
        );
        None
    }

    /// The open frame was submitted, every encoder it was replayed into, and
    /// no fault was captured, so its masks hold what it drew.
    pub(crate) fn commit(&mut self) {
        for mask in self.masks.values_mut() {
            mask.drawn = Drawn::Submitted;
        }
    }

    /// The frame ended: gives `pool` the masks of one that was not submitted.
    pub(crate) fn end_frame(&mut self, pool: &mut TexturePool) {
        self.give_back(pool, |mask| mask.drawn != Drawn::Submitted);
    }

    /// Every window of the draw has had its frame: gives `pool` the masks none
    /// has used for [`KEPT_DRAWS`] draws, in whose textures the next ones are
    /// drawn.
    pub(crate) fn end_draw(&mut self, pool: &mut TexturePool) {
        let oldest = self.now.before(KEPT_DRAWS);
        self.give_back(pool, |mask| mask.used < oldest);
    }

    fn give_back(&mut self, pool: &mut TexturePool, over: impl Fn(&KeptMask) -> bool) {
        let edges = &mut self.edges;
        for (_, mask) in self.masks.extract_if(|_, mask| over(mask)) {
            *edges -= mask.contours.edges().len();
            pool.release(mask.texture);
        }
    }

    /// The masks a later frame may read.
    fn submitted(&self) -> impl Iterator<Item = (&MaskKey, &KeptMask)> {
        self.masks
            .iter()
            .filter(|(_, mask)| mask.drawn == Drawn::Submitted)
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn len(&self) -> usize {
        self.masks.len()
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn edges_held(&self) -> usize {
        self.edges
    }

    /// Whether [`Self::find`] would find the mask, without using it.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn holds(&self, key: MaskKey, contours: &ClipContours) -> bool {
        self.masks
            .get(&key)
            .is_some_and(|mask| mask.contours.cut_alike(contours))
    }
}

impl MemoryHolder for KeptMasks {
    fn report(&mut self, report: &mut HolderReport<'_>) {
        let kind = MemoryHolderKind::LayerTextures;
        let bytes = self.submitted().fold(0_u64, |sum, (_, mask)| {
            sum.saturating_add(mask.texture.size_bytes())
        });
        report.held(kind, MemoryClass::Cache, bytes);
        report.dropped(kind, &mut self.dropped);
    }

    fn begin_draw(&mut self, now: DrawTick) {
        self.now = now;
    }

    fn oldest(&self, class: MemoryClass, now: DrawTick) -> Option<DrawTick> {
        if class != MemoryClass::Cache {
            return None;
        }
        self.submitted()
            .map(|(_, mask)| mask.used)
            .min()
            .filter(|used| *used < now)
    }

    fn evict_oldest(&mut self, class: MemoryClass, before: DrawTick, need: u64) -> Evicted {
        let mut evicted = Evicted::default();
        if class != MemoryClass::Cache {
            return evicted;
        }
        let mut old: Vec<(DrawTick, MaskKey)> = self
            .submitted()
            .filter(|(_, mask)| mask.used < before)
            .map(|(key, mask)| (mask.used, *key))
            .collect();
        old.sort_unstable();
        for (_, key) in old {
            if evicted.bytes >= need {
                break;
            }
            if let Some(mask) = self.masks.remove(&key) {
                let bytes = mask.texture.size_bytes();
                self.edges -= mask.contours.edges().len();
                self.dropped.add(MemoryClass::Cache, bytes);
                evicted.bytes = evicted.bytes.saturating_add(bytes);
            }
        }
        if self.masks.is_empty() {
            self.masks.shrink_to_fit();
        }
        evicted
    }
}
