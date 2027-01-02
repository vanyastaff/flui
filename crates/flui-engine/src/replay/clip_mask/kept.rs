//! The masks of the last draws, each found by the contours it was cut along.
//!
//! The contours are laid out in the pixels of the mask, so a clip that stands
//! still has the ones of the draw before, and so does one that moved by whole
//! pixels, or its copy elsewhere on the screen: each is drawn with the mask
//! there is, and nothing is cut, uploaded or drawn for it.

use std::hash::Hasher as _;

use flui_foundation::MemoryHolderKind;
use rustc_hash::{FxHashMap, FxHasher};
use smallvec::SmallVec;

use super::sheet::SheetMask;
use crate::{
    record::clip_contour::ClipContours,
    resources::{
        memory::{DrawTick, DroppedBytes, EvictionResult, HolderReport, MemoryClass, MemoryHolder},
        texture_pool::PooledTexture,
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
    /// The textures they lie in, each with one of them at least.
    sheets: FxHashMap<u64, KeptSheet>,
    /// How many textures were ever kept: the number of the last.
    count: u64,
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
    /// Which texture holds it, and where.
    sheet: u64,
    at: [u32; 2],
    texels: u64,
    /// Whether it covers each of its pixels whole.
    whole: bool,
    used: DrawTick,
}

/// A texture that masks lie in side by side.
#[derive(Debug)]
struct KeptSheet {
    texture: PooledTexture,
    mask_owner: MaskOwner,
    /// The texels of the masks in it that are kept, and those of all that were drawn in it.
    texels: u64,
    drawn_texels: u64,
    used: DrawTick,
}

/// Whose commands draw a mask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MaskOwner {
    /// A frame that was submitted: any later one may read it.
    Submitted,
    /// This replay of the open frame. A caller that replays a frame in parts
    /// may give each an encoder, and submit them in an order of its own.
    /// The texture is the layer pool's to count until it is submitted.
    Open(u32),
}

/// A mask found in [`KeptMasks`].
#[derive(Debug)]
pub(crate) struct FoundMask {
    pub(crate) view: wgpu::TextureView,
    /// Its first texel there.
    pub(crate) at: [u32; 2],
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
        let sheet = self.sheets.get_mut(&mask.sheet)?;
        let readable = match sheet.mask_owner {
            MaskOwner::Submitted => true,
            MaskOwner::Open(replay) => replay == self.replay,
        };
        // The key is a hash, so the contours are compared.
        if !readable || !mask.contours.cut_alike(contours) {
            return None;
        }
        mask.used = self.now;
        sheet.used = self.now;
        Some(FoundMask {
            view: sheet.texture.view().clone(),
            at: mask.at,
            whole: mask.whole,
        })
    }

    /// Keeps those of `masks`, which the open frame draws in `texture`, whose places are free and that
    /// there is room for. Hands the texture back where it keeps none.
    pub(crate) fn keep(
        &mut self,
        texture: PooledTexture,
        masks: impl IntoIterator<Item = SheetMask>,
    ) -> Option<PooledTexture> {
        let (mut texels, mut drawn) = (0, 0);
        for mask in masks {
            let own = u64::from(mask.pixels.0) * u64::from(mask.pixels.1);
            drawn += own;
            let edges = mask.contours.edges().len();
            if self.masks.contains_key(&mask.key) || edges > KEPT_EDGES - self.edges {
                continue;
            }
            self.edges += edges;
            texels += own;
            let kept = KeptMask {
                contours: mask.contours,
                sheet: self.count + 1,
                at: mask.at,
                texels: own,
                whole: mask.whole,
                used: self.now,
            };
            self.masks.insert(mask.key, kept);
        }
        if texels == 0 {
            return Some(texture);
        }
        self.count += 1;
        let sheet = KeptSheet {
            texture,
            mask_owner: MaskOwner::Open(self.replay),
            texels,
            drawn_texels: drawn,
            used: self.now,
        };
        self.sheets.insert(self.count, sheet);
        None
    }

    /// The open frame was submitted, every encoder it was replayed into, and
    /// no fault was captured, so its masks hold what it drew.
    pub(crate) fn commit(&mut self) {
        for sheet in self.sheets.values_mut() {
            sheet.mask_owner = MaskOwner::Submitted;
            sheet.texture.keep();
        }
    }

    /// The frame ended: gives back the masks of one that was not submitted.
    pub(crate) fn end_frame(&mut self) {
        self.give_back(|sheet| sheet.mask_owner != MaskOwner::Submitted);
    }

    /// Every window of the draw has had its frame: forgets the masks none
    /// has used for [`KEPT_DRAWS`] draws, and gives back the textures of which
    /// less than half of what was drawn is kept then, in which the next ones are drawn. What was
    /// kept in such a texture is drawn once more, in one of its size.
    pub(crate) fn end_draw(&mut self) {
        let oldest = self.now.before(KEPT_DRAWS);
        let (edges, sheets) = (&mut self.edges, &mut self.sheets);
        for (_, mask) in self.masks.extract_if(|_, mask| mask.used < oldest) {
            *edges -= mask.contours.edges().len();
            if let Some(sheet) = sheets.get_mut(&mask.sheet) {
                sheet.texels -= mask.texels;
            }
        }
        self.give_back(|sheet| sheet.texels * 2 < sheet.drawn_texels);
    }

    fn give_back(&mut self, over: impl Fn(&KeptSheet) -> bool) {
        let mut released = false;
        for (_, sheet) in self.sheets.extract_if(|_, sheet| over(sheet)) {
            sheet.texture.give_back();
            released = true;
        }
        if !released {
            return;
        }
        self.prune_orphaned_masks();
    }

    /// Forgets every kept mask whose sheet has been removed from [`Self::sheets`] in one `O(M)` pass.
    fn prune_orphaned_masks(&mut self) {
        let (edges, sheets) = (&mut self.edges, &self.sheets);
        for (_, mask) in self
            .masks
            .extract_if(|_, mask| !sheets.contains_key(&mask.sheet))
        {
            *edges -= mask.contours.edges().len();
        }
    }

    /// The textures a later frame may read.
    fn submitted(&self) -> impl Iterator<Item = (&u64, &KeptSheet)> {
        self.sheets
            .iter()
            .filter(|(_, sheet)| sheet.mask_owner == MaskOwner::Submitted)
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
        let bytes = self.submitted().fold(0_u64, |sum, (_, sheet)| {
            sum.saturating_add(sheet.texture.size_bytes())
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
            .map(|(_, sheet)| sheet.used)
            .min()
            .filter(|used| *used < now)
    }

    fn evict_oldest(&mut self, class: MemoryClass, before: DrawTick, need: u64) -> EvictionResult {
        let mut eviction_result = EvictionResult::default();
        if class != MemoryClass::Cache {
            return eviction_result;
        }
        let mut old: SmallVec<[(DrawTick, u64); 8]> = self
            .submitted()
            .filter(|(_, sheet)| sheet.used < before)
            .map(|(id, sheet)| (sheet.used, *id))
            .collect();
        old.sort_unstable();
        let mut removed_any = false;
        for (_, sheet_id) in old {
            if eviction_result.bytes >= need {
                break;
            }
            if let Some(sheet) = self.sheets.remove(&sheet_id) {
                removed_any = true;
                let bytes = sheet.texture.size_bytes();
                self.dropped.add(MemoryClass::Cache, bytes);
                eviction_result.bytes = eviction_result.bytes.saturating_add(bytes);
            }
        }
        if removed_any {
            self.prune_orphaned_masks();
        }
        if self.masks.is_empty() {
            self.masks.shrink_to_fit();
            self.sheets.shrink_to_fit();
        }
        eviction_result
    }
}
