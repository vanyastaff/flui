//! What one boundary paints (ADR-0304 §2).

use std::sync::Arc;

use flui_foundation::geometry::Rect;
use flui_foundation::{PopupId, RenderId};
use flui_painting::paint::Paint;
use flui_painting::paint::TextureId;
use flui_painting::{DisplayList, DrawOp};
use smallvec::SmallVec;

use super::geometry::{Reach, Scope};
use super::holders::Feature;
use super::id::{ContentVersion, NodeKey, SceneNodeId};
use super::marks::Marks;
use super::siblings::{BLOCK, Blocks, Families, Siblings};
use crate::damage::closure::FilterReads;
use crate::layer::{Effect, Layer};
use crate::link::LayerLink;
use crate::track::TrackTime;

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
pub enum Bounds {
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
    bounds: Bounds,
    textures: SmallVec<[TextureId; 1]>,
    reads_destination: bool,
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
            bounds: Bounds::Finite(Rect::ZERO),
            textures: SmallVec::new(),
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
        self.bounds = Bounds::Finite(Rect::ZERO);
        self.reads_destination = false;
        self.textures.clear();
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
            None => Bounds::Finite(Rect::ZERO),
            Some(extent) => match extent.covering_rect() {
                Some(rect) if rect.is_finite() => Bounds::Finite(rect),
                _ => Bounds::Unbounded,
            },
        };
        self.textures.clear();
        let mut visited_lists = rustc_hash::FxHashSet::default();
        let mut destination = false;
        for command in &self.commands {
            collect_command_textures(&command, &mut self.textures, &mut visited_lists);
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

    /// Every pixel replaying it can change, in the boundary's space.
    #[must_use]
    pub fn bounds(&self) -> Bounds {
        self.bounds
    }

    /// What replaying it draws, in the boundary's space.
    pub(crate) fn scope(&self) -> Scope {
        Scope::drawn(Reach::of(self.bounds))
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

/// An effect's layer with what the effect and everything under it draw.
#[derive(Debug, Clone)]
struct DrawnEffect {
    effect: Effect,
    /// In the space that holds the effect ([`Scope::out_of`]). `None` where
    /// its content alone cannot say: a child boundary or a follower in its
    /// scope draws what its version makes of it.
    draws: Option<Scope>,
}

impl From<Effect> for DrawnEffect {
    /// One whose drawing no one read yet.
    fn from(effect: Effect) -> Self {
        Self {
            effect,
            draws: None,
        }
    }
}

/// Reads what each effect `stale` names draws, by its position. An effect
/// that draws otherwise makes those around it stale: the caller names them
/// too.
fn read_draws(effects: &[EffectScope], layers: &mut [DrawnEffect], stale: impl Fn(usize) -> bool) {
    for (at, (scope, layer)) in effects.iter().zip(&mut *layers).enumerate() {
        if stale(at) {
            layer.draws = (!scope.holds_slot).then_some(scope.level.chunks);
        }
    }
    // The effects stand in paint order, an effect before those in its scope:
    // backwards, each is read once it holds what every effect under it draws.
    for (at, scope) in effects.iter().enumerate().rev() {
        if stale(at) {
            let layer = &mut layers[at];
            layer.draws = layer
                .draws
                .and_then(|inside| inside.out_of(layer.effect.as_layer()));
        }
        if let Some(outer) = scope.outer()
            && stale(outer)
        {
            let own = layers[at].draws;
            let around = &mut layers[outer].draws;
            *around = around.zip(own).map(|(around, own)| around.join(own));
        }
    }
}

/// The most room, in elements summed over its vectors, an emptied stream a
/// spare content keeps holds: a stream that indexed more lets its vectors go,
/// so one heavy boundary does not pin its memory.
const KEPT_STREAM_ROOM: usize = 1024;

/// The most room, in elements summed over its layer vector and the indexes of
/// its layers but their blocks, an emptied content keeps: a content that held
/// more lets them go, for the same reason.
const KEPT_LAYER_ROOM: usize = 256;

/// The most blocks over its effects and their siblings an emptied content keeps
/// room for: those of some 15 000 children. Their number follows the children
/// and not the layers, so a boundary of thousands of runs beside a few effects
/// is republished with one of them moved at each frame and asks the heap for
/// nothing; one of more layers than fit [`KEPT_LAYER_ROOM`] asks for those
/// again.
const KEPT_BLOCK_ROOM: usize = 1024;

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

/// What the layers of a content put into its indexes.
#[derive(Debug, Default)]
struct LayerIndexes {
    /// Each link layer, in paint order.
    links: Vec<(LayerLink, LinkRole, EntryIndex)>,
    /// Each popup layer, by popup, in paint order.
    popups: Vec<(PopupId, EntryIndex)>,
    /// Each layer drawn over the popups too, in paint order.
    over_popups: Vec<EntryIndex>,
    /// Each texture layer, by texture, in paint order.
    textures: Vec<(TextureId, EntryIndex)>,
    /// Each effect that reads pixels other than those it draws, in paint
    /// order.
    closures: Vec<EntryIndex>,
    /// The blocks of each family of the stream an effect is a child in.
    blocks: Blocks,
    /// Each effect that follows a track, in paint order.
    tracked: Vec<EntryIndex>,
    /// Each annotated region, in paint order.
    annotated: Vec<EntryIndex>,
    /// The last time a track of the content settles at, `None` when it states none
    /// (ADR-0439 §4).
    tracks_settle: Option<TrackTime>,
}

impl LayerIndexes {
    fn of(stream: &Stream, layers: &[DrawnEffect]) -> Self {
        let mut indexes = Self::default();
        indexes.refill(stream, layers);
        indexes
    }

    /// Rebuilds the indexes for `layers`, what each draws read, in the
    /// vectors already held.
    fn refill(&mut self, stream: &Stream, layers: &[DrawnEffect]) {
        self.index(stream, layers);
        self.blocks
            .refill(&stream.families, true, drawn_by(stream, layers));
    }

    /// Rebuilds the indexes for `layers`, which draw as those `base` indexes
    /// do but for the effects at `changed`, by their positions among the
    /// effects of `stream`.
    fn refill_from(
        &mut self,
        base: &Self,
        stream: &Stream,
        layers: &[DrawnEffect],
        changed: impl Iterator<Item = usize>,
    ) {
        self.index(stream, layers);
        let effects = &stream.effects;
        let children = changed.map(|at| {
            let parent = effects[at].outer().map(|outer| effects[outer].entry);
            (parent, effects[at].entry.get())
        });
        self.blocks.refill_from(
            &base.blocks,
            &stream.families,
            children,
            drawn_by(stream, layers),
        );
    }

    /// Rebuilds every index of `layers` but the blocks.
    fn index(&mut self, stream: &Stream, layers: &[DrawnEffect]) {
        self.clear();
        for (scope, layer) in stream.effects.iter().zip(layers) {
            let (index, layer) = (scope.entry, layer.effect.as_layer());
            match layer {
                Layer::Leader(leader) => {
                    self.links.push((leader.link(), LinkRole::Leader, index));
                }
                Layer::Popup(popup) => self.popups.push((popup.id(), index)),
                Layer::OverPopups(_) => self.over_popups.push(index),
                Layer::AnnotatedRegion(_) => self.annotated.push(index),
                Layer::Follower(follower) => {
                    self.links
                        .push((follower.link(), LinkRole::Follower, index));
                }
                _ => {}
            }
            let settles = layer.track_settles_at();
            if settles.is_some() {
                self.tracked.push(index);
            }
            self.tracks_settle = self.tracks_settle.max(settles);
            if layer_has_closure(layer) {
                self.closures.push(index);
            }
        }
    }

    fn clear(&mut self) {
        self.links.clear();
        self.popups.clear();
        self.over_popups.clear();
        self.textures.clear();
        self.closures.clear();
        self.tracked.clear();
        self.annotated.clear();
        self.blocks.clear();
        self.tracks_settle = None;
    }

    /// The room its vectors hold but for the blocks, summed.
    fn room(&self) -> usize {
        self.links.capacity()
            + self.popups.capacity()
            + self.over_popups.capacity()
            + self.textures.capacity()
            + self.closures.capacity()
            + self.tracked.capacity()
            + self.annotated.capacity()
    }
}

/// What the entry at a position of `stream` draws in the space of its parent,
/// an effect as its layer among `layers` says.
fn drawn_by<'s>(stream: &'s Stream, layers: &'s [DrawnEffect]) -> impl Fn(usize) -> Scope + 's {
    |position| match &stream.entries[position] {
        Entry::Chunk { chunk, .. } => chunk.scope(),
        Entry::Effect { .. } => position_of(&stream.effects, EntryIndex::at(position))
            .and_then(|at| layers[at].draws)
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
/// ([`SceneWriter::with_effects`](super::SceneWriter::with_effects)) copies
/// the layers and shares the stream.
#[derive(Debug)]
pub struct BoundaryContent {
    stream: Arc<Stream>,
    /// One layer per effect, in paint order.
    layers: Vec<DrawnEffect>,
    indexes: LayerIndexes,
}

impl BoundaryContent {
    /// Starts an empty stream.
    #[must_use]
    pub fn builder() -> ContentBuilder {
        ContentBuilder::default()
    }

    fn of(stream: Arc<Stream>, mut layers: Vec<DrawnEffect>) -> Self {
        read_draws(&stream.effects, &mut layers, |_| true);
        let indexes = LayerIndexes::of(&stream, &layers);
        Self {
            stream,
            layers,
            indexes,
        }
    }

    /// The stream in paint order.
    #[must_use]
    pub fn entries(&self) -> &[Entry] {
        &self.stream.entries
    }

    /// The layer of the effect at `entry`, `None` when it names no effect.
    #[must_use]
    pub fn effect_layer(&self, entry: EntryIndex) -> Option<&Layer> {
        let at = self.effect_position(entry)?;
        self.layers.get(at).map(|layer| layer.effect.as_layer())
    }

    /// Each effect's entry and layer, in paint order.
    pub fn effect_layers(&self) -> impl ExactSizeIterator<Item = (EntryIndex, &Layer)> + '_ {
        self.stream
            .effects
            .iter()
            .map(|effect| effect.entry)
            .zip(self.layers.iter().map(|layer| layer.effect.as_layer()))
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

    /// Each effect with its scope, ascending by entry.
    pub(crate) fn effects(&self) -> &[EffectScope] {
        &self.stream.effects
    }

    /// The layer of the effect at `position` among the effects.
    pub(crate) fn layer_at(&self, position: usize) -> &Layer {
        self.layers[position].effect.as_layer()
    }

    /// What the effect at `position` among the effects and everything under
    /// it draw, in the space that holds it; `None` where only a version can
    /// say.
    pub(crate) fn effect_draws(&self, position: usize) -> Option<Scope> {
        self.layers[position].draws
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
            .of(parent, &self.stream.blocks, &self.indexes.blocks)
    }

    /// Each effect and slot entry, ascending.
    pub(crate) fn structural(&self) -> &[EntryIndex] {
        &self.stream.structural
    }

    /// What the top-level chunks draw, in the boundary's space.
    pub(crate) fn top_chunks(&self) -> Scope {
        self.stream.top.chunks
    }

    /// Whether `other` holds this very stream, its layers aside.
    pub(crate) fn shares_stream(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.stream, &other.stream)
    }

    pub(crate) fn popups(&self) -> &[(PopupId, EntryIndex)] {
        &self.indexes.popups
    }

    pub(crate) fn over_popups(&self) -> &[EntryIndex] {
        &self.indexes.over_popups
    }

    pub(crate) fn links(&self) -> &[(LayerLink, LinkRole, EntryIndex)] {
        &self.indexes.links
    }

    /// Each entry that draws an external texture, by texture, in paint
    /// order.
    pub(crate) fn textures(&self) -> impl Iterator<Item = (TextureId, EntryIndex)> + '_ {
        merged(
            &self.stream.chunk_textures,
            &self.indexes.textures,
            |(_, entry)| *entry,
        )
        .copied()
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
        merged(
            &self.stream.chunk_closures,
            &self.indexes.closures,
            |entry| *entry,
        )
        .copied()
    }

    /// The last time a track of the content settles at, `None` when the content states no
    /// track: until then the raster side samples it at each tick (ADR-0439 §4).
    #[must_use]
    pub fn tracks_settle_at(&self) -> Option<TrackTime> {
        self.indexes.tracks_settle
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
        self.indexes
            .tracked
            .iter()
            .filter_map(|&entry| Some((entry, self.effect_layer(entry)?)))
    }

    /// Each annotated region, in paint order.
    pub(crate) fn annotated(&self) -> &[EntryIndex] {
        &self.indexes.annotated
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
                !self.stream.chunk_closures.is_empty() || !self.indexes.closures.is_empty()
            }
            Feature::Track => self.tracks_settle_at().is_some(),
            Feature::Follower => self.followers().next().is_some(),
            Feature::Annotation => !self.indexes.annotated.is_empty(),
        }
    }

    /// Writes into `target` the same stream with the effects at the given
    /// entries replaced by new layers, the stream shared: how a
    /// composited-layer update republishes a boundary without repainting it
    /// ([`SceneWriter::with_effects`](super::SceneWriter::with_effects)). It
    /// costs the content's effects and the siblings in a block with one that now
    /// draws otherwise; the blocks over the rest are copied, and no other chunk is
    /// read. It reuses the vectors `target` holds.
    ///
    /// # Errors
    ///
    /// The first index that names no effect, or names one a second time;
    /// `target` then holds every layer it was handed, placed or not,
    /// for the caller to drop where no borrow is held.
    pub(crate) fn effects_into(
        &self,
        target: &mut Self,
        replaced: impl IntoIterator<Item = (EntryIndex, Effect)>,
    ) -> Result<(), EntryIndex> {
        target.stream = Arc::clone(&self.stream);
        target.layers.clone_from(&self.layers);
        // Which positions this update wrote, so a repeated index is refused
        // instead of dropping the layer it would replace.
        let mut written = Marks::over(self.layers.len());
        let mut refused = None;
        for (index, layer) in replaced {
            let position = self.effect_position(index).filter(|&at| written.mark(at));
            match (refused, position) {
                // The layer it replaces is a clone of one `self` still holds,
                // so its drop runs no annotation's destructor.
                (None, Some(at)) => target.layers[at].effect = layer,
                // A refused update keeps every layer it was handed, so their
                // destructors run where the caller drops `target`.
                (None, None) => {
                    refused = Some(index);
                    target.layers.push(layer.into());
                }
                (Some(_), _) => target.layers.push(layer.into()),
            }
        }
        if let Some(index) = refused {
            return Err(index);
        }
        // An effect that draws otherwise makes those around it draw
        // otherwise; what the others draw came with their layers.
        let effects = &self.stream.effects;
        for (at, scope) in effects.iter().enumerate().rev() {
            if written.holds(at)
                && let Some(outer) = scope.outer()
            {
                written.mark(outer);
            }
        }
        read_draws(effects, &mut target.layers, |at| written.holds(at));
        let changed = (0..effects.len())
            .filter(|&at| written.holds(at) && target.layers[at].draws != self.layers[at].draws);
        target
            .indexes
            .refill_from(&self.indexes, &self.stream, &target.layers, changed);
        Ok(())
    }

    /// Layers the content's vector holds room for without allocating.
    pub(crate) fn layer_room(&self) -> usize {
        self.layers.capacity()
    }

    /// The room left over once [`Self::effects_into`] writes `other` with new
    /// layers into this emptied content; `None` where the layers, or the blocks
    /// over them, would ask the heap for more.
    pub(crate) fn room_beyond(&self, other: &Self) -> Option<usize> {
        let layers = self.layers.capacity().checked_sub(other.layers.len())?;
        let blocks = &self.indexes.blocks;
        Some(layers + blocks.room().checked_sub(other.indexes.blocks.len())?)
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
            layers: Vec::with_capacity(self.layers.len()),
            indexes: LayerIndexes::default(),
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
        let Some(stream) = Arc::get_mut(&mut self.stream) else {
            return;
        };
        for entry in stream.entries.drain(..) {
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
    /// `empty`'s. The layer vector and the layers' indexes are emptied while
    /// their room is at most [`KEPT_LAYER_ROOM`], the blocks among them while
    /// theirs is at most [`KEPT_BLOCK_ROOM`], and let go otherwise. The
    /// layers and stream it held drop here, an annotation's value among them,
    /// so a caller runs this with no borrow held.
    pub(crate) fn scrub(&mut self, empty: &Self) {
        match Arc::get_mut(&mut self.stream) {
            Some(stream) if stream.room() <= KEPT_STREAM_ROOM => stream.clear(),
            _ => self.stream = Arc::clone(&empty.stream),
        }
        let mut blocks = std::mem::take(&mut self.indexes.blocks);
        if self.layers.capacity() + self.indexes.room() <= KEPT_LAYER_ROOM {
            self.layers.clear();
            self.indexes.clear();
        } else {
            self.layers = Vec::new();
            self.indexes = LayerIndexes::default();
        }
        if blocks.room() <= KEPT_BLOCK_ROOM {
            blocks.clear();
            self.indexes.blocks = blocks;
        }
    }

    /// Whether this emptied content holds a stream of its own, which a
    /// builder writes into and a composited-layer update would let go.
    pub(crate) fn holds_stream(&self) -> bool {
        Arc::strong_count(&self.stream) == 1
    }

    /// Whether this emptied content holds room a builder or a
    /// composited-layer update would otherwise allocate.
    pub(crate) fn holds_room(&self) -> bool {
        self.layer_room() > 0 || self.holds_stream()
    }

    /// Whether `other` puts the same entries into the indexes.
    pub(crate) fn same_indexes(&self, other: &Self) -> bool {
        // Chunk and effect textures are compared apart: equal halves are
        // equal lists, and halves that differ only reindex.
        (self.shares_stream(other) || self.stream.chunk_textures == other.stream.chunk_textures)
            && self.indexes.links == other.indexes.links
            && self.indexes.popups == other.indexes.popups
            && self.indexes.over_popups == other.indexes.over_popups
            && self.indexes.textures == other.indexes.textures
            && Feature::ALL
                .iter()
                .all(|&feature| self.holds(feature) == other.holds(feature))
    }
}

/// Two lists, each ascending by `key`, as one: no key is in both.
fn merged<'a, T>(
    first: &'a [T],
    second: &'a [T],
    key: impl Fn(&T) -> EntryIndex,
) -> impl Iterator<Item = &'a T> {
    let (mut a, mut b) = (first.iter().peekable(), second.iter().peekable());
    std::iter::from_fn(move || match (a.peek(), b.peek()) {
        (Some(x), Some(y)) => {
            if key(x) <= key(y) {
                a.next()
            } else {
                b.next()
            }
        }
        (Some(_), None) => a.next(),
        (None, _) => b.next(),
    })
}

impl Default for BoundaryContent {
    fn default() -> Self {
        ContentBuilder::default().finish()
    }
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
    layers: Vec<DrawnEffect>,
    open: SmallVec<[EntryIndex; 8]>,
    /// The emptied content [`Self::finish_shared`] writes into, when the
    /// builder was started over one.
    spare: Option<Arc<BoundaryContent>>,
}

impl ContentBuilder {
    /// A builder over `spare`, an emptied content nothing else holds
    /// ([`BoundaryContent::scrub`]): its entry and layer vectors take what is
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
            open: SmallVec::new(),
            spare: Some(spare),
        }
    }

    /// Pushes `effect` under the open effect and opens it.
    pub fn push_effect(
        &mut self,
        effect: impl Into<Effect>,
        owner: RenderId,
        ordinal: u32,
    ) -> EntryIndex {
        let index = self.push(|parent| Entry::Effect {
            owner,
            ordinal,
            parent,
        });
        self.layers.push(DrawnEffect::from(effect.into()));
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

    /// [`Self::truncate`], handing `dropped` each chunk it drops.
    pub(crate) fn truncate_handing(
        &mut self,
        mark: ContentMark,
        mut dropped: impl FnMut(Arc<Chunk>),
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
                dropped(chunk);
            }
        }
        self.layers.truncate(mark.layers);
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
    /// when there is one: its `Arc` and its layer vector are reused, and so is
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
        read_draws(&held.stream.effects, &mut held.layers, |_| true);
        held.indexes.refill(&held.stream, &held.layers);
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
        | DrawOp::Spatial { .. }
        | DrawOp::Shadow { .. }
        | DrawOp::BoxShadow { .. }
        | DrawOp::Border { .. }
        | DrawOp::RestoreLayer
        | DrawOp::Save
        | DrawOp::Restore => false,
    }
}

/// Whether an effect of `layer` reads pixels other than those it draws, so
/// damage that meets it takes its read closure (ADR-0304 §6). A colour filter
/// and an image filter of colour stages make each pixel from the one under it.
fn layer_has_closure(layer: &Layer) -> bool {
    match layer {
        Layer::BackdropFilter(_) => true,
        Layer::ImageFilter(filter) => FilterReads::of(filter.filter()) != FilterReads::ItsOwn,
        _ => false,
    }
}
