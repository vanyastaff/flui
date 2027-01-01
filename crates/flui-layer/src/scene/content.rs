//! What one boundary paints (ADR-0304 §2).

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Rect};
use flui_foundation::{NativeViewId, PopupId, RenderId};
use flui_painting::paint::Paint;
use flui_painting::paint::TextureId;
use flui_painting::{DisplayList, DrawOp};
use smallvec::SmallVec;

pub use self::entries::{ContentEntries, ContentEntriesIter};
use self::layers::{LayerLists, Layers, Listing};
use super::geometry::{Reach, Scope};
use super::holders::Feature;
use super::id::{ContentVersion, NodeKey, SceneNodeId};
use super::marks::Marks;
use super::siblings::{BLOCK, Blocks, Families, Siblings};
use crate::layer::{EffectLayer, Layer};
use crate::link::LayerLink;
use crate::track::TrackTime;

mod entries;
mod layers;

/// An entry's position in its boundary's paint-order stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EntryIndex(u32);

impl EntryIndex {
    pub(crate) fn at(position: usize) -> Self {
        Self(u32::try_from(position).expect(
            "BUG: a boundary's entries are indexed by u32; 2^32 entries never fit in memory",
        ))
    }

    /// The position in [`BoundaryContent::entries`].
    #[must_use]
    pub fn get(self) -> usize {
        // u32 to usize widens on every target FLUI builds for.
        self.0 as usize
    }

    /// Where the entry stands once the entries `gone`, in ascending order and it not among them,
    /// are taken out ([`ContentBuilder::remove_slots`]).
    #[must_use]
    pub fn moved_up_past(self, gone: &[Self]) -> Self {
        Self::at(self.get() - gone.partition_point(|&gone| gone < self))
    }
}

impl TryFrom<usize> for EntryIndex {
    type Error = std::num::TryFromIntError;

    /// The entry at `position` of [`BoundaryContent::entries`].
    fn try_from(position: usize) -> Result<Self, Self::Error> {
        u32::try_from(position).map(Self)
    }
}

/// Where a recording or an effect reaches, in its own space.
#[derive(Debug, Clone, Copy, PartialEq)]
#[expect(clippy::exhaustive_enums, reason = "a reach is finite or it is not")]
pub enum ContentExtent {
    /// Inside the rect.
    Finite(Rect<f64>),
    /// Anywhere its clip allows, or not finite.
    Unbounded,
}

/// One render object's sealed paint run (ADR-0304 §2).
///
/// A chunk has one owner, so a render object that repaints changes only its
/// own chunks, and one parent entry, so it never straddles an effect scope.
#[derive(Debug, Clone)]
pub struct Chunk {
    owner: RenderId,
    ordinal: u32,
    version: ContentVersion,
    commands: DisplayList,
    bounds: ContentExtent,
    /// The physical pixels its commands reach past `bounds` once they are mapped to the surface
    /// ([`DisplayList::physical_reach`]).
    physical_reach: f64,
    textures: SmallVec<[TextureId; 1]>,
    native_views: Vec<DrawnNativeView>,
    reads_destination: bool,
}

/// One drawing of a native view in a chunk (`DrawOp::NativeView`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DrawnNativeView {
    pub(crate) view: NativeViewId,
    /// Its box in the space the command was recorded in.
    pub(crate) dst: Rect<f64>,
    /// From that space to the boundary's.
    pub(crate) transform: Matrix4,
}

impl Chunk {
    /// The `ordinal`th run `owner` painted in its boundary, recorded as
    /// `version`. Its bounds and the textures it draws are read from
    /// `commands`.
    #[must_use]
    pub fn new(
        owner: RenderId,
        ordinal: u32,
        version: ContentVersion,
        commands: DisplayList,
    ) -> Self {
        let mut chunk = Self {
            owner,
            ordinal,
            version,
            commands,
            bounds: ContentExtent::Finite(Rect::ZERO),
            physical_reach: 0.0,
            textures: SmallVec::new(),
            native_views: Vec::new(),
            reads_destination: false,
        };
        chunk.measure();
        chunk
    }

    /// Becomes the `ordinal`th run `owner` painted, recorded as `version`,
    /// holding what `commands` did and leaving it empty ([`DisplayList::refill`]):
    /// how a chunk the owner reclaimed is written again
    /// ([`SceneWriter::chunk`](super::SceneWriter::chunk)).
    pub(crate) fn refill(
        &mut self,
        owner: RenderId,
        ordinal: u32,
        version: ContentVersion,
        commands: &mut DisplayList,
    ) {
        self.commands.refill(commands);
        self.owner = owner;
        self.ordinal = ordinal;
        self.version = version;
        self.measure();
    }

    /// Lets go of its commands, keeping their room: what a reclaimed chunk is
    /// kept as. The commands drop last, after the empty state is committed,
    /// so a caller runs this with no borrow held.
    pub(crate) fn empty(&mut self) {
        self.bounds = ContentExtent::Finite(Rect::ZERO);
        self.physical_reach = 0.0;
        self.reads_destination = false;
        self.textures.clear();
        self.native_views.clear();
        self.commands.clear();
    }

    /// The commands' room: what recording into the chunk again saves.
    pub(crate) fn room(&self) -> usize {
        self.commands.room()
    }

    /// Reads its bounds, the textures it draws and whether it reads the
    /// destination from its commands.
    fn measure(&mut self) {
        let commands = &self.commands;
        let extent = commands.damage_extent();
        self.bounds = match extent {
            None => ContentExtent::Finite(Rect::ZERO),
            Some(extent) => match extent.covering_rect() {
                Some(rect) if rect.is_finite() => ContentExtent::Finite(rect),
                _ => ContentExtent::Unbounded,
            },
        };
        self.physical_reach = commands.physical_reach();
        self.textures.clear();
        self.native_views.clear();
        let mut visited_lists = rustc_hash::FxHashSet::default();
        let mut destination = false;
        for command in &self.commands {
            collect_command_textures(&command, &mut self.textures, &mut visited_lists);
            if let DrawOp::NativeView { view, dst } = *command.op {
                self.native_views.push(DrawnNativeView {
                    view,
                    dst,
                    transform: *command.transform,
                });
            }
            destination |= reads_destination(command);
        }
        self.reads_destination = destination;
    }

    /// Whether a command blends by a mode that reads the pixels under it, so
    /// the chunk reads and writes its whole bounds (ADR-0304 §6).
    #[must_use]
    pub fn reads_destination(&self) -> bool {
        self.reads_destination
    }

    /// The render object that painted it.
    #[must_use]
    pub fn owner(&self) -> RenderId {
        self.owner
    }

    /// Which of its owner's runs in the boundary it is.
    #[must_use]
    pub fn ordinal(&self) -> u32 {
        self.ordinal
    }

    /// Which recording it is.
    #[must_use]
    pub fn version(&self) -> ContentVersion {
        self.version
    }

    /// The recorded commands.
    #[must_use]
    pub fn commands(&self) -> &DisplayList {
        &self.commands
    }

    /// Every pixel replaying it can change, in the boundary's space, but those that a width of the
    /// screen takes past it ([`DisplayList::physical_reach`]).
    #[must_use]
    pub fn bounds(&self) -> ContentExtent {
        self.bounds
    }

    /// Whether replaying it changes no pixel, wherever it lands.
    #[must_use]
    pub fn draws_nothing(&self) -> bool {
        self.scope().local == Reach::Nothing
    }

    /// What replaying it draws, in the boundary's space.
    pub(crate) fn scope(&self) -> Scope {
        Scope {
            kernel: self.physical_reach,
            ..Scope::drawn(Reach::of(self.bounds))
        }
    }

    /// Whether the indexes of a content say of it what they say of `other`: it reaches as far, and
    /// draws the same textures and native views.
    fn is_indexed_as(&self, other: &Self) -> bool {
        self.bounds == other.bounds
            && self.physical_reach == other.physical_reach
            && self.reads_destination == other.reads_destination
            && self.textures == other.textures
            && self.native_views == other.native_views
    }

    /// The native views it draws, in paint order. One inside a picture on a mesh is not among
    /// them: no view of a system lies on a mesh.
    pub(crate) fn native_views(&self) -> &[DrawnNativeView] {
        &self.native_views
    }

    /// Whether it draws a native view: a recording of it then holds for one frame, since the
    /// surface may cease to show the view.
    #[must_use]
    pub fn draws_a_native_view(&self) -> bool {
        !self.native_views.is_empty()
    }

    /// The external textures it draws, each once.
    #[must_use]
    pub fn textures(&self) -> &[TextureId] {
        &self.textures
    }
}

fn collect_command_textures(
    command: &flui_painting::DrawCommand<'_>,
    textures: &mut SmallVec<[TextureId; 1]>,
    visited_lists: &mut rustc_hash::FxHashSet<usize>,
) {
    match command.op {
        DrawOp::Texture { texture_id, .. } => {
            if !textures.contains(texture_id) {
                textures.push(*texture_id);
            }
        }
        DrawOp::Spatial { spatial, .. } => match command.payload(*spatial) {
            flui_painting::SpatialPlacement::Scene3d(scene) => {
                for inst in scene.instances() {
                    if let Some(flui_painting::scene3d::SurfaceContent::Picture { list, .. }) =
                        &inst.material.base_color_texture
                        && visited_lists.insert(Arc::as_ptr(list.as_arc()) as usize)
                    {
                        for sub_cmd in &**list {
                            collect_command_textures(&sub_cmd, textures, visited_lists);
                        }
                    }
                }
            }
            flui_painting::SpatialPlacement::CardScene3d(group) => {
                for card in group.cards() {
                    if let flui_painting::scene3d::SurfaceContent::Picture { list, .. } =
                        &card.content
                        && visited_lists.insert(Arc::as_ptr(list.as_arc()) as usize)
                    {
                        for sub_cmd in &**list {
                            collect_command_textures(&sub_cmd, textures, visited_lists);
                        }
                    }
                }
            }
        },
        _ => {}
    }
}

/// One entry of a boundary's paint-order stream (ADR-0253 §1).
///
/// `parent` is the effect the entry sits under, always an earlier entry of
/// the same content; `None` is the boundary itself. An effect's layer is
/// held beside the stream ([`BoundaryContent::effect_layer`]), so replacing
/// it shares the stream.
#[derive(Debug, Clone)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a walk over a boundary's stream that skipped a new kind of entry would lose its paint"
)]
pub enum Entry {
    /// A layer the boundary's paint pushed, which its children sit under.
    Effect {
        /// The render object that pushed it.
        owner: RenderId,
        /// Which of its owner's effects in the boundary it is.
        ordinal: u32,
        /// The effect it sits under.
        parent: Option<EntryIndex>,
    },
    /// A sealed paint run.
    Chunk {
        /// The run.
        chunk: Arc<Chunk>,
        /// The effect it sits under.
        parent: Option<EntryIndex>,
    },
    /// A child boundary, painted where this entry stands.
    Slot {
        /// The child's node.
        node: SceneNodeId,
        /// The effect it sits under.
        parent: Option<EntryIndex>,
    },
}

impl Entry {
    /// The effect the entry sits under.
    #[must_use]
    pub fn parent(&self) -> Option<EntryIndex> {
        match self {
            Self::Effect { parent, .. }
            | Self::Chunk { parent, .. }
            | Self::Slot { parent, .. } => *parent,
        }
    }
}

/// Whether a link's user publishes the anchor or positions against it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LinkRole {
    Leader,
    Follower,
}

/// The entries directly under one parent, the boundary itself or one effect.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Level {
    /// The union of what its chunks draw.
    pub(crate) chunks: Scope,
    /// How many of its entries are a chunk or an effect: those a block of
    /// siblings can bound, as a child boundary's subtree is its version's to
    /// know.
    bounded: u32,
    holds_effect: bool,
}

impl Level {
    const EMPTY: Self = Self {
        chunks: Scope::EMPTY,
        bounded: 0,
        holds_effect: false,
    };

    /// Whether blocks over its entries are worth keeping.
    fn is_family(&self) -> bool {
        // u32 to usize widens on every target FLUI builds for.
        self.bounded as usize > BLOCK
    }
}

/// One effect of a content and what its scope holds that its layers never
/// change.
#[derive(Debug, Clone, Copy)]
pub(crate) struct EffectScope {
    /// The effect's entry.
    pub(crate) entry: EntryIndex,
    /// The position after its scope, read by [`Self::end`]; `u32`, as
    /// entries are indexed ([`EntryIndex`]).
    end: u32,
    /// Where the effect around it stands among the effects, read by
    /// [`Self::outer`].
    outer: Option<u32>,
    /// Whether a child boundary stands anywhere in its scope.
    holds_slot: bool,
    /// What stands directly under it.
    pub(crate) level: Level,
}

impl EffectScope {
    /// The position after its scope.
    pub(crate) fn end(&self) -> usize {
        // u32 to usize widens on every target FLUI builds for.
        self.end as usize
    }

    /// Whether a child boundary stands anywhere in its scope.
    pub(crate) fn holds_slot(&self) -> bool {
        self.holds_slot
    }

    /// Where the effect around it stands among the effects of its content.
    pub(crate) fn outer(&self) -> Option<usize> {
        self.outer.map(|at| at as usize)
    }
}

/// `position`, one of a content's entries or effects or the one after them,
/// as the content keeps it.
fn kept(position: usize) -> u32 {
    u32::try_from(position)
        .expect("BUG: a boundary's entries are indexed by u32; 2^32 entries never fit in memory")
}

/// What stands directly under the effect at `at` draws, in the space under its
/// own map, from what the effects under it draw; `None` where its content alone
/// cannot say. `blocks` cover the children an effect is among, and those of this
/// effect are up to date.
fn inside(stream: &Stream, layers: &Layers, blocks: &Blocks, at: usize) -> Option<Scope> {
    let scope = &stream.effects[at];
    if scope.holds_slot {
        return None;
    }
    if !scope.level.holds_effect {
        return Some(scope.level.chunks);
    }
    let whole = stream.families.whole(Some(scope.entry), blocks);
    whole.or_else(|| {
        let end = scope.end();
        let mut inside = scope.level.chunks;
        let mut next = at + 1;
        while let Some(child) = stream.effects.get(next)
            && child.entry.get() < end
        {
            inside = inside.join(layers.draws(next)?);
            next = stream.effect_after(next);
        }
        Some(inside)
    })
}

/// Reads what every effect draws. The effects stand in paint order, an effect
/// before those in its scope: backwards, each is read once every effect under it
/// is.
fn read_draws(stream: &Stream, layers: &mut Layers) {
    // The blocks are read off what this reads.
    let none = Blocks::default();
    for at in (0..stream.effects.len()).rev() {
        let draws =
            inside(stream, layers, &none, at).and_then(|inside| inside.out_of(layers.layer(at)));
        layers.set_draws(at, draws);
    }
}

/// The most room, in elements summed over its vectors, an emptied stream a
/// spare content keeps holds: a stream that indexed more lets its vectors go,
/// so one heavy boundary does not pin its memory.
const KEPT_STREAM_ROOM: usize = 1024;

/// The most room, in elements summed over its layers and the lists they fill,
/// an emptied content keeps, counting only the blocks of layers it held alone: a
/// content that held more lets them go, for the same reason. It is that of 256
/// layers in blocks, with the sixteen pointers to them and the vector of sixteen
/// layers they were first pushed to.
const KEPT_LAYER_ROOM: usize = 256 + 16 + 16;

/// The most blocks over its effects and their siblings an emptied content keeps
/// room for: those of some 15 000 children. Their number follows the children
/// and not the layers, so a boundary of thousands of runs beside a few effects
/// is republished with one of them moved at each frame and asks the heap for
/// nothing; one of more layers than fit [`KEPT_LAYER_ROOM`] asks for those
/// again.
const KEPT_BLOCK_ROOM: usize = 1024;

/// As many chunks a content may hold beside its stream whatever its size.
const FEW_REDRAWN: usize = 16;

/// One in as many entries of a larger content may be held beside its stream. Each costs a search at
/// the read of an entry and a copy at the next update, and the chunk the stream holds in its place.
const REDRAWN_SHARE: usize = 8;

/// A content's entries. Most repaint boundaries record one paint run and
/// nothing else, so the first entry sits inline and such a content asks the
/// heap for no entry vector.
type Entries = SmallVec<[Entry; 1]>;

/// The room a content's entries take once they leave the inline one: what a
/// `Vec`'s first push takes for an entry's size.
const FIRST_SPILL: usize = 4;

/// Everything of a content that depends only on its entries, shared by every
/// content an effect update derives from it.
#[derive(Debug)]
struct Stream {
    entries: Entries,
    /// Each effect with its scope, ascending by entry: the effect at
    /// `effects[i]` has the layer `layers[i]` of the content.
    effects: Vec<EffectScope>,
    /// Each effect and slot entry, ascending.
    structural: Vec<EntryIndex>,
    /// What stands directly under the boundary itself.
    top: Level,
    /// Each slot's entry, by its node's key.
    slot_entries: Vec<(SceneNodeId, EntryIndex)>,
    /// Each chunk that draws an external texture, by texture.
    chunk_textures: Vec<(TextureId, EntryIndex)>,
    /// Each chunk that reads the destination, in paint order.
    chunk_closures: Vec<EntryIndex>,
    /// Each chunk that draws a native view, in paint order.
    chunk_native_views: Vec<EntryIndex>,
    /// The parents with children enough to skip in blocks.
    families: Families,
    /// The blocks of each family no effect is a child in.
    blocks: Blocks,
}

/// The entries `entries` holds room for on the heap: none while the one it
/// keeps inline is all it has needed.
fn heap_room(entries: &Entries) -> usize {
    if entries.spilled() {
        entries.capacity()
    } else {
        0
    }
}

impl Stream {
    fn of(entries: Entries) -> Self {
        let mut stream = Self::emptied();
        stream.reindex(entries);
        stream
    }

    /// A stream of no entries whose vectors hold no room.
    fn emptied() -> Self {
        Self {
            entries: SmallVec::new(),
            effects: Vec::new(),
            structural: Vec::new(),
            top: Level::EMPTY,
            slot_entries: Vec::new(),
            chunk_textures: Vec::new(),
            chunk_closures: Vec::new(),
            chunk_native_views: Vec::new(),
            families: Families::default(),
            blocks: Blocks::default(),
        }
    }

    /// Lets go of every entry and index, keeping the vectors' room. The
    /// entries' chunks drop here.
    fn clear(&mut self) {
        self.entries.clear();
        self.effects.clear();
        self.structural.clear();
        self.slot_entries.clear();
        self.chunk_textures.clear();
        self.chunk_closures.clear();
        self.chunk_native_views.clear();
        self.top = Level::EMPTY;
        self.families.clear();
        self.blocks.clear();
    }

    /// The vectors any of this stream's indexes holds room in, summed: what
    /// keeping it emptied pins.
    fn room(&self) -> usize {
        heap_room(&self.entries)
            + self.effects.capacity()
            + self.structural.capacity()
            + self.slot_entries.capacity()
            + self.chunk_textures.capacity()
            + self.chunk_closures.capacity()
            + self.chunk_native_views.capacity()
            + self.families.room()
            + self.blocks.room()
    }

    /// Indexes `entries` in the vectors this stream holds, which
    /// [`Self::clear`] left empty.
    fn reindex(&mut self, entries: Entries) {
        let Self {
            entries: held,
            effects,
            structural,
            top,
            slot_entries,
            chunk_textures,
            chunk_closures,
            chunk_native_views,
            families,
            blocks,
        } = self;
        debug_assert!(
            held.is_empty()
                && effects.is_empty()
                && structural.is_empty()
                && slot_entries.is_empty()
                && chunk_textures.is_empty()
                && chunk_closures.is_empty()
                && chunk_native_views.is_empty()
                && families.is_empty()
                && blocks.is_empty(),
            "BUG: a stream is reindexed only once cleared"
        );
        // The effects the current entry sits under, innermost last, as
        // positions in `effects`.
        let mut open: SmallVec<[usize; 8]> = SmallVec::new();
        let close = |effects: &mut Vec<EffectScope>, at: usize, end: usize| {
            effects[at].end = kept(end);
            if effects[at].holds_slot
                && let Some(outer) = effects[at].outer()
            {
                effects[outer].holds_slot = true;
            }
        };
        for (position, entry) in entries.iter().enumerate() {
            let index = EntryIndex::at(position);
            let parent = entry.parent();
            while let Some(&last) = open.last()
                && Some(effects[last].entry) != parent
            {
                close(effects, last, position);
                open.pop();
            }
            let held = open.last().copied();
            debug_assert_eq!(
                held.map(|last| effects[last].entry),
                parent,
                "BUG: an entry's parent is an open effect"
            );
            let level = match held {
                Some(last) => &mut effects[last].level,
                None => &mut *top,
            };
            match entry {
                Entry::Effect { .. } => {
                    level.bounded += 1;
                    level.holds_effect = true;
                    open.push(effects.len());
                    effects.push(EffectScope {
                        entry: index,
                        end: kept(entries.len()),
                        outer: held.map(kept),
                        holds_slot: false,
                        level: Level::EMPTY,
                    });
                    structural.push(index);
                }
                Entry::Chunk { chunk, .. } => {
                    level.bounded += 1;
                    level.chunks = level.chunks.join(chunk.scope());
                    chunk_textures.extend(chunk.textures().iter().map(|texture| (*texture, index)));
                    if chunk.reads_destination() {
                        chunk_closures.push(index);
                    }
                    if !chunk.native_views().is_empty() {
                        chunk_native_views.push(index);
                    }
                }
                Entry::Slot { node, .. } => {
                    if let Some(last) = held {
                        effects[last].holds_slot = true;
                    }
                    slot_entries.push((*node, index));
                    structural.push(index);
                }
            }
        }
        while let Some(last) = open.pop() {
            close(effects, last, entries.len());
        }
        slot_entries.sort_unstable_by_key(|(node, _)| node.key().table_key());

        let effects = &*effects;
        if top.is_family() {
            Self::add_family(families, effects, &entries, None, *top, 0..entries.len());
        }
        for scope in effects {
            if scope.level.is_family() {
                let within = scope.entry.get() + 1..scope.end();
                Self::add_family(
                    families,
                    effects,
                    &entries,
                    Some(scope.entry),
                    scope.level,
                    within,
                );
            }
        }
        blocks.refill(families, false, |position| match &entries[position] {
            Entry::Chunk { chunk, .. } => chunk.scope(),
            Entry::Slot { .. } | Entry::Effect { .. } => Scope::ANYWHERE,
        });
        *held = entries;
    }

    /// Adds the family of `parent`, whose children stand in `within` as
    /// `level` counted them.
    fn add_family(
        families: &mut Families,
        effects: &[EffectScope],
        entries: &Entries,
        parent: Option<EntryIndex>,
        level: Level,
        within: std::ops::Range<usize>,
    ) {
        if level.holds_effect {
            families.push_listed(parent, children(effects, entries, within));
        } else {
            families.push_run(parent, within.start, within.len());
        }
    }

    /// Where the effect after the one at `position` and everything under it
    /// stands among the effects.
    fn effect_after(&self, position: usize) -> usize {
        let scope = &self.effects[position];
        if !scope.level.holds_effect {
            return position + 1;
        }
        let end = scope.end();
        self.effects
            .partition_point(|effect| effect.entry.get() < end)
    }
}

/// Where the effect at `entry` stands among `effects`.
fn position_of(effects: &[EffectScope], entry: EntryIndex) -> Option<usize> {
    effects
        .binary_search_by_key(&entry, |effect| effect.entry)
        .ok()
}

/// The position after the entry at `position` and everything under it.
fn after(effects: &[EffectScope], entries: &Entries, position: usize) -> usize {
    match entries.get(position) {
        Some(Entry::Effect { .. }) => position_of(effects, EntryIndex::at(position))
            .map_or(position + 1, |at| effects[at].end()),
        _ => position + 1,
    }
}

/// The positions of the entries directly under the parent whose scope is
/// `within`, in paint order: each effect's scope is stepped over, so a walk
/// of every entry's children visits each entry once.
fn children<'s>(
    effects: &'s [EffectScope],
    entries: &'s Entries,
    within: std::ops::Range<usize>,
) -> impl Iterator<Item = usize> + 's {
    let std::ops::Range { start, end } = within;
    std::iter::successors((start < end).then_some(start), move |&position| {
        let next = after(effects, entries, position);
        (next < end).then_some(next)
    })
}

/// What the entry at a position of `stream` draws in the space of its parent,
/// an effect as its layer among `layers` says.
fn drawn_by<'s>(stream: &'s Stream, layers: &'s Layers) -> impl Fn(usize) -> Scope + 's {
    |position| match &stream.entries[position] {
        Entry::Chunk { chunk, .. } => chunk.scope(),
        Entry::Effect { .. } => position_of(&stream.effects, EntryIndex::at(position))
            .and_then(|at| layers.draws(at))
            .unwrap_or(Scope::ANYWHERE),
        Entry::Slot { .. } => Scope::ANYWHERE,
    }
}

/// What one boundary paints: one paint-order stream of effects, chunks and
/// child slots, built by a [`ContentBuilder`] so every entry's parent is an
/// earlier effect.
///
/// The stream and everything that depends only on it are shared; each
/// effect's layer is held beside it, so a composited-layer update
/// ([`SceneWriter::with_effects`](super::SceneWriter::with_effects)) shares
/// the stream and every block of layers it does not write into.
#[derive(Debug)]
pub struct BoundaryContent {
    stream: Arc<Stream>,
    /// The chunks drawn again since the stream was built, ascending by entry, each in place of the
    /// one the stream holds there. What the stream's indexes say of that one holds for it
    /// ([`Chunk::is_indexed_as`]).
    redrawn: Vec<(EntryIndex, Entry)>,
    /// One layer per effect, in paint order.
    layers: Layers,
    /// What the layers put into the indexes, `None` where they put nothing.
    lists: Option<Arc<LayerLists>>,
    /// The blocks of each family of the stream an effect is a child in,
    /// `None` where there are none; shared across updates that change no
    /// effect's drawn scope.
    blocks: Option<Arc<Blocks>>,
}

impl BoundaryContent {
    /// Starts an empty stream.
    #[must_use]
    pub fn builder() -> ContentBuilder {
        ContentBuilder::default()
    }

    fn of(stream: Arc<Stream>, layers: Layers) -> Self {
        let mut content = Self {
            stream,
            redrawn: Vec::new(),
            layers,
            lists: None,
            blocks: None,
        };
        content.read_layers();
        content
    }

    /// Reads what each layer draws and lists, with the blocks over them, in the
    /// room the content holds.
    fn read_layers(&mut self) {
        read_draws(&self.stream, &mut self.layers);
        self.lists = LayerLists::of(self.lists.take(), &self.stream.effects, &self.layers);
        if self.stream.families.blocks(true) == 0 {
            self.blocks = None;
            return;
        }
        let mut blocks = self
            .blocks
            .take()
            .filter(|blocks| Arc::strong_count(blocks) == 1)
            .unwrap_or_else(|| Arc::new(Blocks::default()));
        Arc::get_mut(&mut blocks)
            .expect("BUG: blocks just filtered or created are held alone")
            .refill(
                &self.stream.families,
                true,
                drawn_by(&self.stream, &self.layers),
            );
        self.blocks = Some(blocks);
    }

    /// The blocks of each family an effect is a child in.
    fn blocks(&self) -> &Blocks {
        const EMPTY: &Blocks = &Blocks::EMPTY;
        self.blocks.as_deref().unwrap_or(EMPTY)
    }

    /// What the layers put into the indexes.
    fn lists(&self) -> &LayerLists {
        const NONE: &LayerLists = &LayerLists::NONE;
        self.lists.as_deref().unwrap_or(NONE)
    }

    /// The stream in paint order.
    #[must_use]
    #[inline]
    pub fn entries(&self) -> ContentEntries<'_> {
        ContentEntries::new(&self.stream.entries, &self.redrawn)
    }

    /// The layer of the effect at `entry`, `None` when it names no effect.
    #[must_use]
    pub fn effect_layer(&self, entry: EntryIndex) -> Option<&Layer> {
        let at = self.effect_position(entry)?;
        (at < self.layers.len()).then(|| self.layers.layer(at))
    }

    /// Each effect's entry and layer, in paint order.
    pub fn effect_layers(&self) -> impl ExactSizeIterator<Item = (EntryIndex, &Layer)> + '_ {
        self.stream
            .effects
            .iter()
            .enumerate()
            .map(|(at, effect)| (effect.entry, self.layers.layer(at)))
    }

    /// The child boundaries the stream names, in paint order.
    pub fn slots(&self) -> impl Iterator<Item = SceneNodeId> + '_ {
        self.stream
            .structural
            .iter()
            .filter_map(|index| match &self.stream.entries[index.get()] {
                Entry::Slot { node, .. } => Some(*node),
                Entry::Effect { .. } | Entry::Chunk { .. } => None,
            })
    }

    /// Where the effect at `entry` stands among the content's effects.
    pub(crate) fn effect_position(&self, entry: EntryIndex) -> Option<usize> {
        position_of(&self.stream.effects, entry)
    }

    /// The position after the entry at `position` and everything under it:
    /// where a walk that skips the entry goes on from.
    #[must_use]
    pub fn scope_end(&self, position: usize) -> usize {
        after(&self.stream.effects, &self.stream.entries, position)
    }

    /// The layer of the effect at `position` among the effects.
    pub(crate) fn layer_at(&self, position: usize) -> &Layer {
        self.layers.layer(position)
    }

    /// What the effect at `position` among the effects and everything under
    /// it draw, in the space that holds it; `None` where only a version can
    /// say.
    pub(crate) fn effect_draws(&self, position: usize) -> Option<Scope> {
        self.layers.draws(position)
    }

    /// The scope of the effect at `position` among the effects.
    pub(crate) fn effect_scope(&self, position: usize) -> EffectScope {
        self.stream.effects[position]
    }

    /// The positions of the entries directly under `parent`, or of the
    /// top-level entries for `None`, in paint order. Each effect's scope is
    /// stepped over, so a walk of every entry's children visits each entry
    /// once.
    pub(crate) fn children_of(
        &self,
        parent: Option<EntryIndex>,
    ) -> impl Iterator<Item = usize> + '_ {
        let within = match parent {
            None => 0..self.stream.entries.len(),
            Some(entry) => self
                .effect_position(entry)
                // An index that names no effect holds nothing.
                .map_or(0..0, |at| entry.get() + 1..self.stream.effects[at].end()),
        };
        children(&self.stream.effects, &self.stream.entries, within)
    }

    /// The children of `parent` with the blocks a partial frame's walk skips
    /// runs of them by, `None` where they are too few to keep any.
    pub(crate) fn siblings(&self, parent: Option<EntryIndex>) -> Option<Siblings<'_>> {
        self.stream
            .families
            .of(parent, &self.stream.blocks, self.blocks())
    }

    /// Whether every entry is a chunk: it has no effect and holds no child boundary.
    #[must_use]
    pub fn is_chunks_alone(&self) -> bool {
        self.stream.structural.is_empty()
    }

    /// Each effect and slot entry, ascending.
    pub(crate) fn structural(&self) -> &[EntryIndex] {
        &self.stream.structural
    }

    /// What the top-level chunks draw, in the boundary's space.
    pub(crate) fn top_chunks(&self) -> Scope {
        self.stream.top.chunks
    }

    /// Whether `other` holds this very stream: the same effects and slots at the same entries, and
    /// at every other entry a chunk of the same render object that reaches as far. Their layers
    /// may differ ([`Self::changed_effects`]), and so may their chunks ([`Self::changed_chunks`]).
    pub(crate) fn shares_stream(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.stream, &other.stream)
    }

    /// Whether `effect`, one of the content's, or any in its scope, is a leader or a follower.
    pub(crate) fn holds_link(&self, effect: EffectScope) -> bool {
        let links = &self.lists().links;
        let from = links.partition_point(|&(.., entry)| entry < effect.entry);
        (links.get(from)).is_some_and(|(.., entry)| entry.get() < effect.end())
    }

    pub(crate) fn popups(&self) -> &[(PopupId, EntryIndex)] {
        &self.lists().popups
    }

    pub(crate) fn over_popups(&self) -> &[EntryIndex] {
        &self.lists().over_popups
    }

    pub(crate) fn links(&self) -> &[(LayerLink, LinkRole, EntryIndex)] {
        &self.lists().links
    }

    /// Each chunk that draws an external texture, by texture, in paint order.
    pub(crate) fn textures(&self) -> impl Iterator<Item = (TextureId, EntryIndex)> + '_ {
        self.stream.chunk_textures.iter().copied()
    }

    /// Each drawing of a native view, with the chunk that holds it, in paint order.
    pub(crate) fn native_views(&self) -> impl Iterator<Item = (EntryIndex, &DrawnNativeView)> + '_ {
        (self.stream.chunk_native_views.iter()).flat_map(|&at| {
            let drawn = match &self.stream.entries[at.get()] {
                Entry::Chunk { chunk, .. } => chunk.native_views(),
                Entry::Effect { .. } | Entry::Slot { .. } => &[],
            };
            drawn.iter().map(move |drawn| (at, drawn))
        })
    }

    /// The slot that names `child`, if one does.
    pub(crate) fn slot_entry(&self, child: NodeKey) -> Option<EntryIndex> {
        let slots = &self.stream.slot_entries;
        let at = slots
            .binary_search_by_key(&child.table_key(), |(node, _)| node.key().table_key())
            .ok()?;
        let (node, entry) = slots[at];
        (node.key() == child).then_some(entry)
    }

    /// Each entry that reads pixels other than those it draws, in paint
    /// order: a backdrop filter, an image filter with a stage that reads
    /// around a pixel, a chunk that reads the destination. A node with
    /// one is filtered, and closing damage visits only these entries.
    pub(crate) fn closure_entries(&self) -> impl Iterator<Item = EntryIndex> + '_ {
        merged(&self.stream.chunk_closures, &self.lists().closures)
    }

    /// The last time a track of the content settles at, `None` when the content states no
    /// track: until then the raster side samples it at each tick (ADR-0439 §4).
    #[must_use]
    pub fn tracks_settle_at(&self) -> Option<TrackTime> {
        self.lists().tracks_settle
    }

    /// Each effect that follows a track, with the render object that pushed it, in paint order.
    pub fn tracked_layers(&self) -> impl Iterator<Item = (RenderId, &Layer)> + '_ {
        self.tracked_effects()
            .filter_map(|(at, layer)| match self.entries()[at.get()] {
                Entry::Effect { owner, .. } => Some((owner, layer)),
                Entry::Chunk { .. } | Entry::Slot { .. } => None,
            })
    }

    /// Each effect that follows a track with its layer, in paint order.
    pub(crate) fn tracked_effects(&self) -> impl Iterator<Item = (EntryIndex, &Layer)> + '_ {
        self.lists()
            .tracked
            .iter()
            .filter_map(|&entry| Some((entry, self.effect_layer(entry)?)))
    }

    /// Each annotated region, in paint order.
    pub(crate) fn annotated(&self) -> &[EntryIndex] {
        &self.lists().annotated
    }

    /// Each follower with its link, in paint order.
    pub(crate) fn followers(&self) -> impl Iterator<Item = (LayerLink, EntryIndex)> + '_ {
        (self.links().iter())
            .filter(|(_, role, _)| *role == LinkRole::Follower)
            .map(|&(link, _, entry)| (link, entry))
    }

    pub(crate) fn holds(&self, feature: Feature) -> bool {
        match feature {
            Feature::Closure => {
                !self.stream.chunk_closures.is_empty() || !self.lists().closures.is_empty()
            }
            Feature::Track => self.tracks_settle_at().is_some(),
            Feature::Follower => self.followers().next().is_some(),
            Feature::Annotation => !self.lists().annotated.is_empty(),
            Feature::NativeView => !self.stream.chunk_native_views.is_empty(),
        }
    }

    /// Writes into `target` the same stream with the effects at the given
    /// entries replaced by new layers: how a composited-layer update
    /// republishes a boundary without repainting it
    /// ([`SceneWriter::with_effects`](super::SceneWriter::with_effects)). It
    /// costs the blocks of layers it writes into, the effects over a replaced one
    /// that now draw otherwise, and the siblings in a block with each of them;
    /// every other block of layers is shared, and so are the lists while no
    /// replaced layer is listed otherwise. It reuses the room `target` holds.
    ///
    /// # Errors
    ///
    /// The first index that names no effect, or names one a second time;
    /// `target` then holds every layer it was handed, placed or not,
    /// for the caller to drop where no borrow is held.
    pub(crate) fn effects_into(
        &self,
        target: &mut Self,
        replaced: impl IntoIterator<Item = (EntryIndex, EffectLayer)>,
    ) -> Result<(), EntryIndex> {
        target.stream = Arc::clone(&self.stream);
        target.redrawn.clone_from(&self.redrawn);
        target.layers.copy_from(&self.layers);
        // Which positions this update wrote, so a repeated index is refused
        // instead of dropping the layer it would replace.
        let mut stale = Marks::over(self.layers.len());
        let mut listed_alike = true;
        let mut refused = None;
        for (index, effect) in replaced {
            let position = self.effect_position(index).filter(|&at| stale.mark(at));
            match (refused, position) {
                // The layer it replaces is a clone of one `self` still holds,
                // so its drop runs no annotation's destructor.
                (None, Some(at)) => {
                    listed_alike = listed_alike
                        && Listing::of(self.layers.layer(at)) == Listing::of(effect.as_layer());
                    target.layers.replace(at, effect);
                }
                // A refused update keeps every layer it was handed, so their
                // destructors run where the caller drops `target`.
                (None, None) => {
                    refused = Some(index);
                    target.layers.push(effect);
                }
                (Some(_), _) => target.layers.push(effect),
            }
        }
        if let Some(index) = refused {
            return Err(index);
        }
        target.lists = if listed_alike {
            self.lists.clone()
        } else {
            LayerLists::of(target.lists.take(), &self.stream.effects, &target.layers)
        };
        target.redraw(self, stale);
        Ok(())
    }

    /// Writes into `target` the same stream with the chunks at the given entries replaced: how a
    /// repaint that changed a few render objects and moved nothing republishes a boundary
    /// ([`SceneWriter::with_chunks`](super::SceneWriter::with_chunks)). It costs the chunks drawn
    /// again since the stream was built, and shares everything else. Where a fresh chunk reaches
    /// elsewhere than the one before it, or is listed otherwise, or many were drawn again, it
    /// builds a stream anew out of the entries instead. It reuses the room `target` holds.
    ///
    /// # Errors
    ///
    /// The first index that names no chunk; `target` then holds the chunks it was handed, for the caller
    /// to drop.
    pub(crate) fn chunks_into(
        &self,
        target: &mut Self,
        replaced: impl IntoIterator<Item = (EntryIndex, Arc<Chunk>)>,
    ) -> Result<(), EntryIndex> {
        let mut redrawn = std::mem::take(&mut target.redrawn);
        redrawn.clone_from(&self.redrawn);
        let mut indexed_alike = true;
        for (index, chunk) in replaced {
            let Some(Entry::Chunk {
                chunk: before,
                parent,
            }) = self.entries().get(index.get())
            else {
                // A chunk it was handed may hold a caller's value: it drops where `target` does.
                target.redrawn = redrawn;
                return Err(index);
            };
            indexed_alike = indexed_alike && chunk.is_indexed_as(before);
            let entry = Entry::Chunk {
                chunk,
                parent: *parent,
            };
            match redrawn.binary_search_by_key(&index, |(at, _)| *at) {
                Ok(at) => redrawn[at].1 = entry,
                Err(at) => redrawn.insert(at, (index, entry)),
            }
        }
        let entries = self.stream.entries.len();
        target.layers.copy_from(&self.layers);
        if indexed_alike && redrawn.len() <= FEW_REDRAWN.max(entries / REDRAWN_SHARE) {
            target.stream = Arc::clone(&self.stream);
            target.redrawn = redrawn;
            target.lists.clone_from(&self.lists);
            target.blocks.clone_from(&self.blocks);
            return Ok(());
        }
        let drawn = ContentEntries::new(&self.stream.entries, &redrawn);
        match Arc::get_mut(&mut target.stream) {
            Some(stream) => {
                let mut fresh = std::mem::take(&mut stream.entries);
                fresh.clear();
                fresh.extend(drawn.iter().cloned());
                stream.clear();
                stream.reindex(fresh);
            }
            None => target.stream = Arc::new(Stream::of(drawn.iter().cloned().collect())),
        }
        redrawn.clear();
        target.redrawn = redrawn;
        target.read_layers();
        Ok(())
    }

    /// Reads what the effects at the `stale` positions draw, and what those
    /// around one that draws otherwise do, over `base`'s blocks: the layers are
    /// `base`'s but there.
    fn redraw(&mut self, base: &Self, mut stale: Marks) {
        let Self {
            stream,
            layers,
            blocks: target_blocks,
            ..
        } = self;
        let (stream, families) = (&**stream, &stream.families);
        let base_blocks = base.blocks();
        let mut stale_blocks = Marks::over(base_blocks.len());
        let mut owned: Option<Arc<Blocks>> = None;
        let mut spare = target_blocks
            .take()
            .filter(|blocks| Arc::strong_count(blocks) == 1);
        // An effect stands after the one around it: backwards, each is read once
        // every effect under it is, and marks the one around it.
        while let Some(at) = stale.take_last() {
            let scope = stream.effects[at];
            let under = Some(scope.entry);
            if let Some(owned_blocks) = owned.as_mut().and_then(Arc::get_mut) {
                owned_blocks.refresh(families, under, &mut stale_blocks, drawn_by(stream, layers));
            }
            let current_blocks = owned.as_deref().unwrap_or(base_blocks);
            let draws = inside(stream, layers, current_blocks, at)
                .and_then(|inside| inside.out_of(layers.layer(at)));
            if draws == base.layers.draws(at) {
                continue;
            }
            layers.set_draws(at, draws);
            let around = scope.outer();
            let parent = around.map(|outer| stream.effects[outer].entry);
            if let Some(block) = families.finest_block(parent, scope.entry.get()) {
                if owned.is_none() {
                    let mut copy = spare.take().unwrap_or_else(|| Arc::new(Blocks::default()));
                    Arc::get_mut(&mut copy)
                        .expect("BUG: spare or fresh blocks are held alone")
                        .copy_from(base_blocks);
                    owned = Some(copy);
                }
                stale_blocks.mark(block);
            }
            if let Some(outer) = around {
                stale.mark(outer);
            }
        }
        if let Some(mut owned_blocks) = owned {
            Arc::get_mut(&mut owned_blocks)
                .expect("BUG: owned blocks are held alone")
                .refresh(families, None, &mut stale_blocks, drawn_by(stream, layers));
            *target_blocks = Some(owned_blocks);
        } else {
            target_blocks.clone_from(&base.blocks);
        }
    }

    /// The positions, among the effects, of those whose layer is another in
    /// `other`, a content of the same stream, ascending.
    pub(crate) fn changed_effects<'c>(
        &'c self,
        other: &'c Self,
    ) -> impl Iterator<Item = usize> + 'c {
        debug_assert!(
            self.shares_stream(other),
            "BUG: the effects of two streams do not pair by position"
        );
        self.layers.changed(&other.layers)
    }

    /// The entries at which `other`, a content of the same stream, holds another chunk, ascending.
    pub(crate) fn changed_chunks<'c>(
        &'c self,
        other: &'c Self,
    ) -> impl Iterator<Item = EntryIndex> + 'c {
        debug_assert!(
            self.shares_stream(other),
            "BUG: the chunks of two streams do not pair by position"
        );
        let (mut ours, mut theirs) = (
            self.redrawn.iter().map(|(at, _)| *at).peekable(),
            other.redrawn.iter().map(|(at, _)| *at).peekable(),
        );
        std::iter::from_fn(move || {
            loop {
                let at = match (ours.peek(), theirs.peek()) {
                    (Some(one), Some(two)) => *one.min(two),
                    (Some(at), None) | (None, Some(at)) => *at,
                    (None, None) => return None,
                };
                ours.next_if_eq(&at);
                theirs.next_if_eq(&at);
                let is_same = match (&self.entries()[at.get()], &other.entries()[at.get()]) {
                    (Entry::Chunk { chunk: one, .. }, Entry::Chunk { chunk: two, .. }) => {
                        Arc::ptr_eq(one, two)
                    }
                    _ => false,
                };
                if !is_same {
                    return Some(at);
                }
            }
        })
    }

    /// What stands directly under the effect at `position`, or under the
    /// boundary itself for `None`, draws in the space under it; `None` where the
    /// content alone cannot say, or only by reading every child of the boundary.
    pub(crate) fn drawn_inside(&self, position: Option<usize>) -> Option<Scope> {
        match position {
            Some(at) => inside(&self.stream, &self.layers, self.blocks(), at),
            None if !self.stream.slot_entries.is_empty() => None,
            None if !self.stream.top.holds_effect => Some(self.stream.top.chunks),
            None => self.stream.families.whole(None, self.blocks()),
        }
    }

    /// Where the effect after the one at `position` and everything under it
    /// stands among the effects.
    pub(crate) fn effect_after(&self, position: usize) -> usize {
        self.stream.effect_after(position)
    }

    /// Whether `other`, a content of the same stream, lists the effects this
    /// one does in the very lists it does.
    pub(crate) fn shares_lists(&self, other: &Self) -> bool {
        self.shares_stream(other)
            && match (&self.lists, &other.lists) {
                (Some(one), Some(two)) => Arc::ptr_eq(one, two),
                (None, None) => true,
                _ => false,
            }
    }

    /// Layers the content holds room for without allocating, once emptied.
    pub(crate) fn layer_room(&self) -> usize {
        self.layers.room()
    }

    /// The room left over once [`Self::effects_into`] writes `other` with one new
    /// layer into this emptied content; `None` where the layers, or the blocks
    /// over them, would ask the heap for more.
    pub(crate) fn room_beyond(&self, other: &Self) -> Option<usize> {
        let layers = self.layers.room_beyond(&other.layers)?;
        let room = self
            .blocks
            .as_ref()
            .filter(|blocks| Arc::strong_count(blocks) == 1)
            .map_or(0, |blocks| blocks.room());
        Some(layers + room.checked_sub(other.blocks().len())?)
    }

    /// The elements the content's stream holds room for on the heap, summed
    /// over its vectors: what keeping the stream emptied pins.
    #[cfg(feature = "testing")]
    pub(crate) fn stream_room(&self) -> usize {
        self.stream.room()
    }

    /// A content to write [`Self::effects_into`] into when no reclaimed one
    /// is held: `self`'s stream, room for its layers, none written yet.
    pub(crate) fn blank(&self) -> Self {
        Self {
            stream: Arc::clone(&self.stream),
            redrawn: Vec::new(),
            layers: self.layers.blank(),
            lists: None,
            blocks: None,
        }
    }

    /// Moves into `into`, emptied, the chunks of a stream nothing else holds
    /// that nothing else holds either and hold room for at most
    /// `kept_room` commands, while `into` holds fewer than `cap`. It takes the
    /// stream's entries apart, so it runs just before [`Self::scrub`] or the
    /// content's drop, with no borrow held: the commands drop here.
    pub(crate) fn harvest_chunks(
        &mut self,
        into: &mut Vec<Arc<Chunk>>,
        cap: usize,
        kept_room: usize,
    ) {
        let redrawn = self.redrawn.drain(..).map(|(_, entry)| entry);
        // Another content may hold the stream still, and this one has drawn some of its chunks again.
        let stream = (Arc::get_mut(&mut self.stream).into_iter())
            .flat_map(|stream| stream.entries.drain(..));
        for entry in redrawn.chain(stream) {
            let Entry::Chunk { mut chunk, .. } = entry else {
                continue;
            };
            if into.len() >= cap {
                continue;
            }
            if let Some(held) = Arc::get_mut(&mut chunk)
                && held.room() <= kept_room
            {
                held.empty();
                into.push(chunk);
            }
        }
    }

    /// Lets go of everything the content holds: what is left holds no value
    /// of the scene. A stream nothing else holds is emptied in place while its
    /// room is at most [`KEPT_STREAM_ROOM`], for the next content built into
    /// this one ([`ContentBuilder::over_spare`]); any other is replaced by
    /// `empty`'s. The layers and the lists they fill are emptied while the
    /// room it alone holds for them is at most [`KEPT_LAYER_ROOM`], the blocks over
    /// siblings while theirs is at most [`KEPT_BLOCK_ROOM`], and let go otherwise. The
    /// layers and stream it held drop here, an annotation's value among them,
    /// so a caller runs this with no borrow held.
    pub(crate) fn scrub(&mut self, empty: &Self) {
        self.redrawn.clear();
        if self.redrawn.capacity() > KEPT_BLOCK_ROOM {
            self.redrawn = Vec::new();
        }
        match Arc::get_mut(&mut self.stream) {
            Some(stream) if stream.room() <= KEPT_STREAM_ROOM => stream.clear(),
            _ => self.stream = Arc::clone(&empty.stream),
        }
        let mut blocks = self
            .blocks
            .take()
            .filter(|blocks| Arc::strong_count(blocks) == 1);
        let mut lists = (self.lists.take()).filter(|lists| Arc::strong_count(lists) == 1);
        let listed = lists.as_ref().map_or(0, |lists| lists.room());
        if self.layers.room_once_clear() + listed <= KEPT_LAYER_ROOM {
            self.layers.clear(KEPT_LAYER_ROOM - listed);
            if let Some(lists) = lists.as_mut().and_then(Arc::get_mut) {
                lists.clear();
            }
            self.lists = lists;
        } else {
            self.layers = Layers::default();
        }
        if let Some(held) = blocks.as_mut().and_then(Arc::get_mut)
            && held.room() <= KEPT_BLOCK_ROOM
        {
            held.clear();
            self.blocks = blocks;
        }
    }

    /// Whether this emptied content holds a stream of its own, which a
    /// builder writes into and a composited-layer update would let go.
    pub(crate) fn holds_stream(&self) -> bool {
        Arc::strong_count(&self.stream) == 1
    }

    /// Whether this emptied content holds room a builder, a repaint in place or a
    /// composited-layer update would otherwise allocate.
    pub(crate) fn holds_room(&self) -> bool {
        self.layer_room() > 0
            || self
                .blocks
                .as_ref()
                .is_some_and(|blocks| Arc::strong_count(blocks) == 1 && blocks.room() > 0)
            || self.redrawn.capacity() > 0
            || self.holds_stream()
    }

    /// Whether `other` puts the same entries into the indexes.
    pub(crate) fn same_indexes(&self, other: &Self) -> bool {
        if self.shares_lists(other) {
            return true;
        }
        let (one, two) = (self.lists(), other.lists());
        (self.shares_stream(other) || self.stream.chunk_textures == other.stream.chunk_textures)
            && one.links == two.links
            && one.popups == two.popups
            && one.over_popups == two.over_popups
            && Feature::ALL
                .iter()
                .all(|&feature| self.holds(feature) == other.holds(feature))
    }
}

/// Two ascending lists of entries as one: no entry is in both.
fn merged(first: &[EntryIndex], second: &[EntryIndex]) -> impl Iterator<Item = EntryIndex> {
    let (mut first, mut second) = (
        first.iter().copied().peekable(),
        second.iter().copied().peekable(),
    );
    std::iter::from_fn(move || match (first.peek(), second.peek()) {
        (Some(one), Some(two)) if two < one => second.next(),
        (Some(_), _) => first.next(),
        (None, _) => second.next(),
    })
}

impl Default for BoundaryContent {
    fn default() -> Self {
        ContentBuilder::default().finish()
    }
}

/// Whether `layer` is an opacity group that shows none of its children.
fn is_faded_out_layer(layer: &Layer) -> bool {
    if let Layer::Opacity(opacity) = layer
        && opacity.composite().shown_alpha() == 0.0
    {
        return true;
    }
    false
}

/// An entry payload dropped by [`ContentBuilder::truncate_handing`].
pub(crate) enum Truncated {
    Chunk(Arc<Chunk>),
    Effect(EffectLayer),
}

/// A place in a content being built, taken by [`ContentBuilder::mark`] and spent by
/// [`ContentBuilder::truncate`]: it is not `Copy`, so a content is not returned twice to one
/// place.
#[derive(Debug, PartialEq, Eq)]
pub struct ContentMark {
    entries: usize,
    layers: usize,
    open: usize,
}

/// Builds a [`BoundaryContent`] in paint order: an effect opens a scope the
/// entries after it sit in until it is closed.
#[derive(Debug, Default)]
pub struct ContentBuilder {
    entries: Entries,
    layers: Layers,
    /// Ascending entry index of each faded-out opacity effect in `entries`.
    faded_effects: SmallVec<[EntryIndex; 4]>,
    open: SmallVec<[EntryIndex; 8]>,
    /// The emptied content [`Self::finish_shared`] writes into, when the
    /// builder was started over one.
    spare: Option<Arc<BoundaryContent>>,
}

impl ContentBuilder {
    /// A builder over `spare`, an emptied content nothing else holds
    /// ([`BoundaryContent::scrub`]): its entry vector and layers take what is
    /// pushed, and [`Self::finish_shared`] writes the content into it.
    pub(crate) fn over_spare(mut spare: Arc<BoundaryContent>) -> Self {
        let held =
            Arc::get_mut(&mut spare).expect("BUG: a spare content is held by its pool alone");
        let entries = Arc::get_mut(&mut held.stream)
            .map_or_else(SmallVec::new, |stream| std::mem::take(&mut stream.entries));
        let layers = std::mem::take(&mut held.layers);
        Self {
            entries,
            layers,
            faded_effects: SmallVec::new(),
            open: SmallVec::new(),
            spare: Some(spare),
        }
    }

    /// Pushes `effect` under the open effect and opens it.
    pub fn push_effect(
        &mut self,
        effect: impl Into<EffectLayer>,
        owner: RenderId,
        ordinal: u32,
    ) -> EntryIndex {
        let effect = effect.into();
        let index = self.push(|parent| Entry::Effect {
            owner,
            ordinal,
            parent,
        });
        if is_faded_out_layer(effect.as_layer()) {
            self.faded_effects.push(index);
        }
        self.layers.push(effect);
        self.open.push(index);
        index
    }

    /// Closes the innermost open effect, `None` when none is open.
    pub fn pop_effect(&mut self) -> Option<EntryIndex> {
        self.open.pop()
    }

    /// Adds `chunk` under the open effect.
    pub fn chunk(&mut self, chunk: Arc<Chunk>) -> EntryIndex {
        self.push(|parent| Entry::Chunk { chunk, parent })
    }

    /// Adds a slot for the child boundary `node` under the open effect.
    pub fn slot(&mut self, node: SceneNodeId) -> EntryIndex {
        self.push(|parent| Entry::Slot { node, parent })
    }

    /// Whether a group around the entry `at` shows none of it: one at an opacity of 0, or one in a
    /// mode that shows no colour of its source ([`GroupComposite::shown_alpha`](crate::GroupComposite::shown_alpha)).
    #[must_use]
    pub fn is_faded_out(&self, at: EntryIndex) -> bool {
        if self.faded_effects.is_empty() {
            return false;
        }
        let mut around = self.entries.get(at.get()).and_then(Entry::parent);
        while let Some(effect) = around {
            if self.faded_effects.binary_search(&effect).is_ok() {
                return true;
            }
            around = self.entries[effect.get()].parent();
        }
        false
    }

    /// Takes the slots `gone`, in ascending order, out of the content: every entry after one
    /// moves up by as many as go before it.
    ///
    /// # Panics
    ///
    /// When one of them is not a slot of this content.
    pub fn remove_slots(&mut self, gone: &[EntryIndex]) {
        debug_assert!(gone.is_sorted(), "BUG: the slots to remove ascend");
        let moved = |at: EntryIndex| at.moved_up_past(gone);
        let mut kept = 0;
        for at in 0..self.entries.len() {
            if gone.binary_search(&EntryIndex::at(at)).is_ok() {
                assert!(
                    matches!(self.entries[at], Entry::Slot { .. }),
                    "BUG: only a slot is taken out of a content"
                );
                continue;
            }
            match &mut self.entries[at] {
                Entry::Effect { parent, .. }
                | Entry::Chunk { parent, .. }
                | Entry::Slot { parent, .. } => *parent = parent.map(moved),
            }
            self.entries.swap(kept, at);
            kept += 1;
        }
        self.entries.truncate(kept);
        for effect in &mut self.faded_effects {
            *effect = moved(*effect);
        }
        for open in &mut self.open {
            *open = moved(*open);
        }
    }

    /// Adds the entries `range` of `from` under the open effect, as they stand there: what a
    /// painter records again where nothing changed since it recorded them. The chunks are
    /// shared, and each effect takes a copy of the layer `from` holds for it.
    ///
    /// The range is a run of whole siblings with everything under them.
    ///
    /// # Panics
    ///
    /// When the range is not one of `from`. In debug builds also when it cuts the scope of an
    /// effect, or holds entries of more than one parent.
    pub fn splice(&mut self, from: &BoundaryContent, range: std::ops::Range<usize>) {
        let base = self.entries.len();
        let under = self.open.last().copied();
        let entries = from.entries().range(range.clone());
        debug_assert!(
            range.end == from.stream.entries.len()
                || (from.stream.entries[range.end].parent())
                    .is_none_or(|parent| parent.get() < range.start),
            "BUG: a splice takes whole scopes"
        );
        let outside = |parent: Option<EntryIndex>| parent.is_none_or(|at| at.get() < range.start);
        debug_assert!(
            entries.clone().next().is_none_or(|first| {
                (entries.clone().map(Entry::parent).filter(|&at| outside(at)))
                    .all(|parent| parent == first.parent())
            }),
            "BUG: a splice takes the children of one parent"
        );
        let moved = |parent: Option<EntryIndex>| match parent {
            Some(at) if at.get() >= range.start => {
                Some(EntryIndex::at(at.get() - range.start + base))
            }
            _ => under,
        };
        // The effects of a stream ascend by entry, so those of the range stand side by side.
        let effects = &from.stream.effects;
        let mut effect = effects.partition_point(|effect| effect.entry.get() < range.start);
        self.entries.reserve(entries.len());
        for entry in entries {
            self.entries.push(match entry {
                Entry::Effect {
                    owner,
                    ordinal,
                    parent,
                } => {
                    let layer = from.layers.effect(effect);
                    if is_faded_out_layer(layer.as_layer()) {
                        self.faded_effects.push(EntryIndex::at(self.entries.len()));
                    }
                    self.layers.push(layer.clone());
                    effect += 1;
                    Entry::Effect {
                        owner: *owner,
                        ordinal: *ordinal,
                        parent: moved(*parent),
                    }
                }
                Entry::Chunk { chunk, parent } => Entry::Chunk {
                    chunk: Arc::clone(chunk),
                    parent: moved(*parent),
                },
                Entry::Slot { node, parent } => Entry::Slot {
                    node: *node,
                    parent: moved(*parent),
                },
            });
        }
    }

    /// Whether what the builder holds stands where `before` holds the run of entries from `at`
    /// on with other chunks: the same render objects' chunks, effects and slots in the same scopes, each
    /// effect with an equal layer. Adds to `replaced` each chunk that is not the one `before` holds
    /// there, for [`SceneWriter::with_chunks`](super::SceneWriter::with_chunks).
    ///
    /// An annotated region is equal to none: its value cannot be compared.
    pub fn redraws_run(
        &self,
        before: &BoundaryContent,
        at: usize,
        replaced: &mut Vec<(EntryIndex, Arc<Chunk>)>,
    ) -> bool {
        let Some(end) = at
            .checked_add(self.entries.len())
            .filter(|&end| end <= before.entries().len())
        else {
            return false;
        };
        // The scope around the run is not in the builder.
        let under =
            |parent: Option<EntryIndex>| parent.and_then(|parent| parent.get().checked_sub(at));
        let first_effect =
            (before.stream.effects).partition_point(|effect| effect.entry.get() < at);
        let mut effect = 0;
        for (position, (fresh, kept)) in
            (at..end).zip(self.entries.iter().zip(before.entries().range(at..end)))
        {
            if fresh.parent().map(EntryIndex::get) != under(kept.parent()) {
                return false;
            }
            match (fresh, kept) {
                (Entry::Chunk { chunk, .. }, Entry::Chunk { chunk: held, .. }) => {
                    if (chunk.owner, chunk.ordinal) != (held.owner, held.ordinal) {
                        return false;
                    }
                    if !Arc::ptr_eq(chunk, held) {
                        replaced.push((EntryIndex::at(position), Arc::clone(chunk)));
                    }
                }
                (
                    Entry::Effect { owner, ordinal, .. },
                    Entry::Effect {
                        owner: held_owner,
                        ordinal: held_ordinal,
                        ..
                    },
                ) => {
                    let layer = self.layers.layer(effect);
                    let held = before.layers.layer(first_effect + effect);
                    effect += 1;
                    if (owner, ordinal) != (held_owner, held_ordinal)
                        || matches!(layer, Layer::AnnotatedRegion(_))
                        || !layer.same_effect(held)
                    {
                        return false;
                    }
                }
                (Entry::Slot { node, .. }, Entry::Slot { node: held, .. }) if node == held => {}
                _ => return false,
            }
        }
        true
    }

    /// The entries added so far.
    #[must_use]
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Where the content stands, for [`Self::truncate`] to return to.
    #[must_use]
    pub fn mark(&self) -> ContentMark {
        ContentMark {
            entries: self.entries.len(),
            layers: self.layers.len(),
            open: self.open.len(),
        }
    }

    /// The entries added since `mark` was taken: what [`Self::truncate`] would drop. None where
    /// the mark is past the end of the content, which `truncate` refuses.
    #[must_use]
    pub fn entries_since(&self, mark: &ContentMark) -> &[Entry] {
        self.entries.get(mark.entries..).unwrap_or_default()
    }

    /// Drops every entry added since `mark` was taken, which leaves the content as it stood
    /// there: what a paint added before it learned that a clip hides all of it (ADR-0490).
    ///
    /// # Panics
    ///
    /// When the effects open differ from those open at the mark: the entries after it would
    /// name a parent that is no longer theirs. And when the mark is not a place of this
    /// content, as one taken from another builder is not: every effect kept holds its layer,
    /// so a mark whose layers are not those of the entries before it is refused.
    pub fn truncate(&mut self, mark: ContentMark) {
        self.truncate_handing(mark, drop);
    }

    /// [`Self::truncate`], handing `dropped` each chunk and effect it drops.
    pub(crate) fn truncate_handing(
        &mut self,
        mark: ContentMark,
        mut dropped: impl FnMut(Truncated),
    ) {
        assert!(
            self.open.len() == mark.open
                && self
                    .open
                    .last()
                    .is_none_or(|open| open.get() < mark.entries),
            "BUG: a content is truncated to a mark with an effect opened after it still open"
        );
        // Counted over the entries that go, so the check costs what dropping them does.
        let dropped_effects = self.entries.get(mark.entries..).map(|dropped| {
            dropped
                .iter()
                .filter(|entry| matches!(entry, Entry::Effect { .. }))
                .count()
        });
        assert!(
            dropped_effects.and_then(|dropped| self.layers.len().checked_sub(dropped))
                == Some(mark.layers),
            "BUG: a content is truncated to a mark that is not a place of it"
        );
        for entry in self.entries.drain(mark.entries..) {
            if let Entry::Chunk { chunk, .. } = entry {
                dropped(Truncated::Chunk(chunk));
            }
        }
        let keep = self
            .faded_effects
            .partition_point(|entry| entry.get() < mark.entries);
        self.faded_effects.truncate(keep);
        self.layers.truncate_handing(mark.layers, |effect| {
            dropped(Truncated::Effect(effect));
        });
    }

    /// The content, with every open effect closed.
    #[must_use]
    pub fn finish(self) -> BoundaryContent {
        if self.spare.is_some() {
            return Arc::into_inner(self.finish_shared())
                .expect("BUG: a content just built is held by nothing else");
        }
        BoundaryContent::of(Arc::new(Stream::of(self.entries)), self.layers)
    }

    /// [`Self::finish`] behind the `Arc` a scene holds contents by, written
    /// into the emptied content the builder was started over
    /// ([`SceneWriter::content_builder`](super::SceneWriter::content_builder))
    /// when there is one: its `Arc` and the room of its layers are reused, and so is
    /// its stream, `Arc` and vectors, when `BoundaryContent::scrub` kept
    /// one of its own.
    #[must_use]
    pub fn finish_shared(self) -> Arc<BoundaryContent> {
        let Self {
            entries,
            layers,
            spare,
            ..
        } = self;
        let Some(mut spare) = spare else {
            return Arc::new(BoundaryContent::of(Arc::new(Stream::of(entries)), layers));
        };
        let held =
            Arc::get_mut(&mut spare).expect("BUG: a spare content is held by its builder alone");
        match Arc::get_mut(&mut held.stream) {
            Some(stream) => stream.reindex(entries),
            None => held.stream = Arc::new(Stream::of(entries)),
        }
        held.layers = layers;
        held.read_layers();
        spare
    }

    fn push(&mut self, entry: impl FnOnce(Option<EntryIndex>) -> Entry) -> EntryIndex {
        let index = EntryIndex::at(self.entries.len());
        if self.entries.len() == self.entries.inline_size() && !self.entries.spilled() {
            // Leaving the inline entry, take room for `FIRST_SPILL` entries,
            // the room a `Vec`'s first push takes, so past that entry the
            // entries grow to 4, 8, 16 and on as a `Vec`'s do.
            self.entries.reserve_exact(FIRST_SPILL - self.entries.len());
        }
        self.entries.push(entry(self.open.last().copied()));
        index
    }
}

/// Whether `op` blends with what is under it by a mode that reads the
/// destination beyond the source's own coverage (ADR-0304 §6).
fn reads_destination(command: flui_painting::DrawCommand<'_>) -> bool {
    let paint = |paint: &Paint| paint.blend_mode.is_advanced();
    match command.op {
        DrawOp::Line { paint: p, .. }
        | DrawOp::Rect { paint: p, .. }
        | DrawOp::RRect { paint: p, .. }
        | DrawOp::RSuperellipse { paint: p, .. }
        | DrawOp::Circle { paint: p, .. }
        | DrawOp::Oval { paint: p, .. }
        | DrawOp::Path { paint: p, .. }
        | DrawOp::Arc { paint: p, .. }
        | DrawOp::DRRect { paint: p, .. }
        | DrawOp::Points { paint: p, .. }
        | DrawOp::Vertices { paint: p, .. }
        | DrawOp::MeshGradient { paint: p, .. }
        | DrawOp::Paint { paint: p }
        | DrawOp::SaveLayer { paint: p, .. } => paint(p),
        DrawOp::Image { paint: p, .. }
        | DrawOp::ImageRegion { paint: p, .. }
        | DrawOp::ImageRepeat { paint: p, .. }
        | DrawOp::ImageNineSlice { paint: p, .. }
        | DrawOp::ImageFiltered { paint: p, .. } => p.as_deref().is_some_and(paint),
        DrawOp::Color { blend_mode, .. } => blend_mode.is_advanced(),
        DrawOp::Atlas {
            atlas, paint: p, ..
        } => command.payload(*atlas).blend_mode.is_advanced() || p.as_deref().is_some_and(paint),
        DrawOp::ClipRect { .. }
        | DrawOp::ClipRRect { .. }
        | DrawOp::ClipRSuperellipse { .. }
        | DrawOp::ClipPath { .. }
        | DrawOp::Paragraph { .. }
        | DrawOp::ParagraphShadow { .. }
        | DrawOp::Texture { .. }
        | DrawOp::NativeView { .. }
        | DrawOp::Spatial { .. }
        | DrawOp::Shadow { .. }
        | DrawOp::BoxShadow { .. }
        | DrawOp::Border { .. }
        | DrawOp::LineMesh { .. }
        | DrawOp::AreaMesh { .. }
        | DrawOp::RestoreLayer
        | DrawOp::Save
        | DrawOp::Restore => false,
    }
}
