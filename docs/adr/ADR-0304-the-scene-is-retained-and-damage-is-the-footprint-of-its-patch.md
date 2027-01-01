# ADR-0304: The scene is retained, and damage is its patch's footprint

- **Status:** Accepted (2026-11-03)
- **Date:** 2026-11-03
- **Supersedes:** [ADR-0061](ADR-0061-damage-needs-layer-identity.md) for its Decision and its
  2026-09-29 amendment only (damage from comparing consecutive layer trees through boundary
  stamps); [ADR-0087](ADR-0087-raster-contract-and-cpu-backend.md) §3 only (the whole-scene
  differ as the producer, `ContentToken`, the one-rectangle `Partial`, the off switch that retains
  nothing, and the amended sentence that `run_paint` always descends from the root);
  [ADR-0253](ADR-0253-retained-paint-captures-hold-slots-for-nested-boundaries.md) §2 and §6 only
  (a replay that mints every clean boundary's nodes into a new tree each frame, and that per-frame
  tree with its eviction of boundaries holding a follower);
  [ADR-0068](ADR-0068-frame-disposition-replaces-the-presented-bit.md) §3's repaint half only
  (`mark_needs_full_repaint_for` as a `NotShown` retry's work; the wake half stands);
  [ADR-0233](ADR-0233-external-texture-registry.md) for the path of a frame to the screen only (a
  listener that rebuilds the `Texture` widget with a new revision for `RenderTexture` to repaint);
  the registry, its ids, its updates and the slot's uploads stand
- **Superseded-by:** [ADR-0371](ADR-0371-before-the-first-release-no-xtask-gate-holds-a-rule-about-the-sources.md)
  for the `xtask globals` and `xtask send-impls` gates only (Confirmation): the rule stands and its
  reader confirms it.
  [ADR-0375](ADR-0375-before-the-first-release-a-pull-request-runs-a-fixed-gate-and-no-api-contract-gate.md)
  for the `xtask send-positions` gate only (Confirmation): the rule stands and its reader confirms it.
  [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md) for §4's kernel (one device pixel added
  for each moving translation on a chain) and its stored bound under a scale below 1, and §9's
  bits of `RasterKey` only.
  [ADR-0511](ADR-0511-a-glyph-page-is-made-of-tiles-that-fill-once-and-empty-whole.md) for §9's clause
  that a font-source switch advances `ResourceEpoch` only: each source has an epoch, which a reset of
  its fonts advances.
  [ADR-0447](ADR-0447-a-subtrees-filter-and-its-group-blend-are-paint-effects.md) §5 and §6 for the
  kernel a filter adds (§4) and the closures of a filter (§6) only.
- **Amends:** [ADR-0006](ADR-0006-c-ir-record-replay-seam.md) §1 and §6 (a chunk's IR outlives the
  frame under a recording key; replay determinism becomes load-bearing and gains its test);
  [ADR-0276](ADR-0276-a-follower-takes-its-leaders-full-transform-and-may-hide-with-its-clips.md)
  §1 (resolution reads the retained scene and finds the common ancestor by stored depth; the rule
  is unchanged)
- **Related:**
  [ADR-0642](ADR-0642-a-render-object-that-changed-is-painted-alone-and-its-chunks-are-replaced-in-place.md)
  (the repaint of §2 that walks only what changed);
  [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md) (the
  executor that holds each presentation's rastered version and contains a raster panic);
  [ADR-0306](ADR-0306-display-list-commands-hold-local-geometry-under-interned-transforms.md) (the
  command representation a chunk holds and the recording cache keys);
  [ADR-0045](ADR-0045-raster-lane.md) §1 (one owned value crosses down, `Copy` facts cross up);
  [ADR-0062](ADR-0062-the-paint-queue-is-the-cross-pass-record.md) (a failed paint pass commits
  nothing and the queue survives);
  [ADR-0068](ADR-0068-frame-disposition-replaces-the-presented-bit.md) §2 (an exhaustive outcome
  enum);
  [ADR-0100](ADR-0100-prepared-gpu-work-and-retained-frame-commit.md) (known damage remains owed;
  a candidate is promoted after a successful submission);
  [ADR-0233](ADR-0233-external-texture-registry.md) (texture frames reach the raster side with a
  scene); [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md) (a replaced value
  is released after the owner's state commits); [ADR-0098](ADR-0098-owned-f64-geometry-values.md)
  §4 and §6 (float cache keys by canonical bits; covering bounds round outward);
  [ADR-0517](ADR-0517-a-stored-bound-holds-under-any-upright-scale-above-its-node-and-a-blurs-reach-is-kept-beside-it.md)
  (what §4's stored bound keeps for the chain above its node);
  [ADR-0097](ADR-0097-no-process-global-state-gate.md) (the lineage mint is a granted `counter`)
- **Revised:** 2026-12-30: §6 reads a filter under a camera in the picture it is drawn in and takes both rects to the
  surface, where it damaged the whole window. 2027-01-01: Confirmation names the `flui-layer` test modules (`scene`, `scene_damage`, `region`, `pending_log`, `scene_bounds`) directly.
- **Revised:** 2026-12-07: §2 keeps the chunk of a paint that is not clean when its run draws as
  the previous chunk (`DisplayList::draws_as`), since by flags alone every ancestor a mark walked
  through recorded its background again. 2026-12-23: §4 has a node's stored bounds and kernel follow
  from the version alone; they grew by the maximum and shrank only when the node was published
  again. §8's writer releases what a refused update gave up with the next apply, no longer only
  when a patch opens. §4 has a chain take each transform by what it makes of the plane, as the
  renderer does; it multiplied the matrices with their depth, and a clip under a map that turns
  its sides keeps the pixels beside the corner of what it shows, as does a box a display list cut by
  its own clips, whose extent took no account of them. §9's walk steps over effects with
  what they hold and over blocks of siblings of every kind; it stepped over blocks of chunks alone.
  2026-12-24: §7 reads the watched leaders the patch may have moved, and no longer each of them; §4
  has a stored bound hold under any upright scale above its node, where it took one below 1 as 1,
  and a blur reach as far along the axis a map stretches less as along the other. 2026-12-25: §4 keeps how
  far a turned pixel stands beside what a clip left in device pixels; it grew the box by a pixel's reach,
  which a node took at a scale of 1 for a turn inside it. 2026-12-30: §4 folds a long parent over runs of its slots; it
  read each effect and slot whenever a child drew back from a side it alone held.
  2026-12-30: §2 takes the stretch of a clean child over without a walk of it; a repaint ran the paint of every
  node of the boundary in view. It asks a place within a rounding, and clips by what they show (ADR-0622).
  §4 reads a footprint with no bound in its space by its parts; it took all the clips around it showed.
  2026-12-31: §3 has a boundary painted twice in one content keep its last place; the patch was refused.
- **Revised:** 2027-01-01: the tests are named by the module that holds them.

## Context and problem statement

Paths and lines are at `e5ba8fe8f`. Since ADR-0253 a clean boundary is replayed whatever is nested
in it and the root is retained, so paint already knows which boundaries changed. Everything after
paint still works per frame and per scene:

| Fact | Evidence |
|------|----------|
| Each paint pass builds a new `LayerTree` and pushes a clone of every layer of every clean boundary into it | `crates/flui-rendering/src/pipeline/owner/paint.rs:55-61`, `:197`, `:1128-1131`, `:1469-1471` |
| The tree is append-only, its ids follow insertion order, and it lives for one frame | `crates/flui-layer/src/tree/layer_tree.rs:1-11`, `:218-237`; `crates/flui-layer/ARCHITECTURE.md:46-57` |
| Damage is a walk of the whole frozen scene against the previous one, about 200 µs per 1,000 boundaries | the former `flui-app` `raster_lane.rs:359`; `crates/flui-layer/src/damage/differ.rs:92-108`, `:221`; `crates/flui-layer/ARCHITECTURE.md:172-173` |
| Damage is one rectangle: a caret and a clock in opposite corners repaint everything between them | `crates/flui-layer/src/scene_snapshot.rs:20-29`; `crates/flui-engine/src/frame/damage.rs:11-14`, `:29-33` |
| Content under a follower, textures, canvas layers, platform views and the performance overlay are damaged on every frame they exist | `differ.rs:230-239`, `:326-341`, `:477-478` |
| A boundary that holds a `Leader` or `Follower` is never retained, because its capture does not carry the follower's render object | `paint.rs:1603-1609`, `:1650-1652` |
| One picture run holds the output of several render objects | `paint.rs:1500-1503` |
| The engine records every layer of the scene into its IR every frame, a partial frame included | `crates/flui-engine/src/layers/walk.rs` |
| Two rules say what a filter reads: the differ joins a backdrop's output bounds, the engine joins its input with another radius and treats every other filter as full | `differ.rs:480-507`, `:655-678`, `:738-748`; `crates/flui-engine/src/frame/protocol.rs:258-275`, `:283-299` |
| A non-finite damage rectangle is reported as `Unchanged` | `scene_snapshot.rs:71-76`; `differ.rs:509-511` |
| The content certificate is an allocation because an owner-local counter restarts with each `PipelineOwner` | `crates/flui-layer/src/tree/stamp.rs:23-30` |

ADR-0061 rejected damage taken from paint because inline content repainted from the root on every
frame; since ADR-0253 §3 and §4 that premise no longer holds. What does the owner hand the raster
side each frame, and where does damage come from, so that a frame costs what changed rather than
what exists?

## Decision drivers

- A frame's paint, damage and recording follow what changed: a caret blink in a list of 10,000
  items costs what it costs in a list of 100.
- One footprint rule: the pixels a frame redraws, the damage it reports and what a filter reads
  come from one function.
- The frame path is synchronous and the owner never blocks on the raster side; one owned value
  crosses down and only `Copy` facts cross up (ADR-0045 §1).
- Accepted damage is never lost: a superseded, refused, failed or unshown frame leaves its damage
  owed (ADR-0100), and an older acknowledgement cannot clear a newer obligation.
- Identity is a typed ID with a generation; no counter wraps.
- No non-finite geometry is published; a rectangle that cannot be computed widens damage, never
  narrows it.
- A paint pass that unwinds changes no published state (ADR-0062); a render object's paint panic
  is contained in its node, and the pass commits with its box filled (ADR-0478).
- The full comparison stays available as an oracle for the incremental one.

## Considered options

1. **A new tree each frame, a full diff and a multi-rect region.** Today's pipeline with
   `Partial` widened to several rectangles.
2. **Raster-side subtrees grafted by command.** The raster side keeps each boundary's layers, and
   the owner sends graft, replace and remove commands per boundary.
3. **A retained scene changed by typed operations.** The owner keeps a persistent, versioned
   scene; paint writes a patch of operations; damage is the patch's footprint, computed when it is
   applied.
4. **No retention.** Repaint, re-record and redraw everything each frame, and delete damage.

## Decision

Chosen option: 3, because it is the only one in which paint, damage and recording are each
proportional to the patch, while the raster side reads an immutable value and needs nothing from
the owner but that value and a base.

§1. **The scene is a persistent value.** `flui-layer` holds:

```rust
pub struct SceneVersion(Arc<VersionInner>);                // Clone is one reference-count increment
pub struct SceneVersionId { lineage: Lineage, seq: NonZeroU64 }   // Copy, Eq
pub struct SceneNodeId { lineage: Lineage, key: NodeKey }  // Copy; Eq and Hash on both
struct NodeKey(GenId<SceneNodeMarker>);                    // u32 slot, NonZeroU32 generation
struct NodeRecord {
    key: NodeKey,
    parent: Option<NodeKey>,
    depth: u32,
    placement: Placement,                                  // in the parent's slot space
    content: Arc<BoundaryContent>,
    drawn: Scope,                                          // its box, how far a blur in it reaches, its kernel: §4
}
pub struct SceneNode<'a> { lineage: Lineage, record: &'a NodeRecord }   // read through a version
```

`VersionInner` keeps the nodes in a path-copying table, branches of 32 over leaves of 8 (a leaf
holds its values inline and a write copies the whole leaf, so a narrow leaf keeps one record
change to a few cache lines), written in `flui-layer`
itself: no persistent-collection crate is in the workspace, and the scene needs only lookup,
insert, remove and an ordered walk, which do not justify a dependency and its review. Beside it are
persistent indexes: links (`LayerLink` to the leader and followers that name it), texture users
(`TextureId` to the chunks that draw it) and the holders, the nodes whose content holds what a pass
looks for: an effect with a read footprint (§6, the filtered nodes), a track, a follower or an
annotated region. A pass over one of them costs those nodes and the chain over each, not the scene.
Applying a patch copies the paths it touches; every other node is shared with the version before.
`SceneVersion` is `Send + Sync` by its auto traits: it holds
the layers a `SceneSnapshot` holds today, which is plain `Send + Sync` data
(`scene_snapshot.rs:155-159`; an annotation value is `Any + Send + Sync`,
`crates/flui-layer/src/layer/annotated_region.rs:129`), so no `unsafe impl` is added. A node id
is its owner's lineage and a slot key minted with `new_gen(slot, generation)`
(`crates/flui-foundation/src/id.rs:807-825`), and replaces, for every reader that keeps an id
across frames, the per-frame `LayerId` and its scene number (`layer_tree.rs:185-197`). The
lineage is part of the id because two owners mint the same slot keys (each root is slot 0 of the
first generation) and one `GpuContext` serves every window (ADR-0305), so a cache or an inspector
link keyed by a slot key alone would mix two scenes' nodes. Inside a version every reference (a
node's key and parent, the table keys, the indexes) is the bare `NodeKey`, since one version
has one lineage; the public id is assembled from the version's lineage where the API hands one
out, and `SceneVersion::node` answers `None` for an id of another lineage. A slot entry keeps the
whole `SceneNodeId`, because an `Entry`'s size is set by its `Layer` variant and the id lets
`apply` refuse a slot of another owner.

§2. **Content belongs to one boundary, and a chunk to one render object.**

```rust
pub struct BoundaryContent {
    entries: Box<[Entry]>,
    bounds: Bounds,
    filters: Box<[FilterFootprint]>,                       // §6, in the content's own space
}
pub enum Entry {                                           // one paint-order stream (ADR-0253 §1)
    Effect { layer: Layer, owner: RenderId, ordinal: u32, parent: Option<EntryIndex> },
    Chunk { chunk: Arc<Chunk>, parent: Option<EntryIndex> },
    Slot { node: SceneNodeId, parent: Option<EntryIndex> },
}
pub struct Chunk {
    owner: RenderId,
    ordinal: u32,
    version: ContentVersion,
    commands: DisplayList,                                 // representation: ADR-0306
    bounds: Bounds,
    textures: SmallVec<[TextureId; 1]>,
    reads_destination: bool,
}
pub struct ContentVersion { lineage: Lineage, seq: NonZeroU64 }
pub enum Bounds { Finite(Rect<f64>), Unbounded }
```

A chunk has one parent entry, so it never straddles an effect scope, and one owner, so a render
object that repaints changes only its own chunks: the composer seals the open run whenever the
painting render object changes, which replaces the merge at `paint.rs:1500-1503`. An effect names
the render object that pushed it, which is the follower correlation a capture lacks today
(`paint.rs:1603-1609`), so a boundary holding a link layer is retained like any other. A slot names
its child node, so attaching, detaching or moving a boundary between parents is a new publication
of the parents' content, which their paint already produces. Bounds that are not finite are
`ContentExtent::Unbounded`.

A chunk of a repainted boundary keeps its `ContentVersion` when the paint that seals it records
what the boundary's previous paint recorded there; otherwise it gets the next one. The paint walk
decides that from flags where they answer, and from the commands where they do not; nothing beside
the published content is stored for it. The flags answer for a paint whose render object owes no
paint work (`NEEDS_PAINT`,
`NEEDS_COMPOSITED_LAYER_UPDATE`, `PAINT_CHANGED`, or `LAID_OUT_SINCE_PAINT`, since layout marks
paint only on a dirty root and on a boundary), reads no paint anchor, and is painted where it
was: no ancestor in the boundary laid out or was marked for its own
paint since (`PAINT_CHANGED` is set on the node a mark names, not on the ancestors the mark walks
through), and this is its first paint in the content. Such a paint keeps its chunks unread. Any
other paint keeps a chunk when the run it sealed draws as the previous chunk at that owner and
ordinal does (`DisplayList::draws_as`: the same commands under the same transforms, value for
value, an image or a 3D mesh by the allocation that holds it, which never changes once built). That is every ancestor a descendant's mark walked through: `NEEDS_PAINT` is set on each of
them up to the boundary, and by the flags alone a change at any depth would record every
background above it again and damage their union, in a window without boundaries the whole
surface. The comparison costs the values of the runs that are not clean, up to the first that
differs. A hash of each chunk stored beside it would answer the same question for eight bytes a chunk,
but a hash that matches is not proof the commands match, and a draw that differs only in a value
the hash folds away would keep a stale picture; a flag the render object sets when it paints the
same would make every paint report on itself, and a missed report is the same stale picture. The
comparison stores nothing and reads only the published content. A run of
another paint seals the open
chunk, so a chunk is matched to the previous one by owner and ordinal. A change of the device
pixel ratio drops every record first, and no chunk keeps its version in the pass after one that
failed or unwound, which cleared marks without committing what it painted. A render object that
changes what it paints without marking itself keeps its old recording when its boundary repaints
for another reason and no mark walked through it, so a missing mark shows on screen. A composited-layer update republishes the
boundary's content with the new effect and the same chunks. `seq` comes from the scene owner's
`IdMint<NonZeroU64>` (`crates/flui-foundation/src/sequence.rs:118-186`), which never wraps, and
`SceneVersionId` draws from the same mint. `Lineage(NonZeroU64)` comes from a non-`pub`
`static AtomicIdMint<NonZeroU64>`, because every UI thread builds scene owners; it never wraps,
refuses with `IdExhausted` once spent, and is a `counter` grant in the `globals` of `flui-layer`.
A new scene owner takes a new lineage, so a restarted `seq` never equals an old one, which is what
`ContentToken` was an allocation for (`stamp.rs:23-30`); `ContentToken` and `BoundaryStamp` are
deleted. `renew` keeps the owner's mint running, so within one owner a `seq`, which an inspection
handle names its scene by, is issued once; only a spent mint starts over, under the new lineage.

The paint of a boundary calls only what changed in it. A child that its parent paints beside others
leaves what its paint added side by side in the content, and the owner keeps where that stretch
begins in the one around it, how long it is, what the walk learned of the child's reach, and all the
walk took from outside the child: its origin, the place of its layer space, the paint anchor in
force and the clips open around it. The next paint of the content copies the stretch whole, its
chunks shared, its effects, its slots and its followers with it, and calls no render object of the
subtree, when the child owes no paint work, stands where it stood, and nothing below it may have
changed without a mark that reaches it. A boundary queued below the child and a composited-layer
update are such changes: they set a stretch aside at the points that forget its reach
([ADR-0490](ADR-0490-a-paint-draws-the-subtrees-its-clips-show-and-measures-the-ones-they-hide.md)
§6). Each stretch names the paint that left it and the stretch it is in, and it counts only where
the content published before is that paint's, so a content that was never published or a child its
parent did not paint for a while is walked. The values decide and not the flags of the parent: by
those a list that lays out again to replace one row would paint each of the others, which stand
where they stood. A parent with one child keeps nothing, since its own stretch holds the child's, but where it
paints the child in a space of its own (ADR-0622 §5) and the child stands still while the parent moves.
The record is 168 bytes for each child in the content that has siblings there or such a space, less than a boundary for
each of them would take in a node and a content, and what surrounds the children of one parent is kept
once for all of them. The records no lookup answers with, as those inside a child that left the content,
go at the start of a pass once there may be as many of them as of the rest, so a page scrolled through
keeps those of about what shows.

A boundary in which a few render objects changed and nothing moved is not walked at all: the stretch
over each is painted again into a content of its own and its chunks take the place of the ones before
them, over the same stream
([ADR-0642](ADR-0642-a-render-object-that-changed-is-painted-alone-and-its-chunks-are-replaced-in-place.md)).

A place is the same within 2⁻²⁰ of a pixel of the one the stretch was recorded at. Clips are the same within that
distance, or when they show all the child reached both when it was painted and now: a viewport's clip
moves over the rows it scrolls ([ADR-0622](ADR-0622-a-viewport-paints-what-it-scrolls-in-a-space-that-moves-so-a-scroll-changes-one-layer.md) §4).
The place of the layer space and the paint anchor count where the stretch slots a boundary or an anchor is
in force, since nothing else in it is told of them.

§3. **Paint writes a patch of typed operations, applied all or nothing.**

```rust
pub enum SceneOp {
    Publish { node: SceneNodeId, content: Arc<BoundaryContent> },
    Place { node: SceneNodeId, placement: Placement },
    Retire { node: SceneNodeId },
}
impl Placement {
    pub fn try_new(offset: Offset) -> Result<Placement, NonFinite>;
}
pub enum SceneError {
    ForeignNode(SceneNodeId), UnknownNode(SceneNodeId), StaleNode(SceneNodeId),
    RetiredInUse(SceneNodeId),
    TwoParents(SceneNodeId), OwnAncestor(SceneNodeId), DepthOverflow(SceneNodeId),
    VersionsExhausted,
}
impl SceneOwner {
    pub fn writer(&mut self) -> SceneWriter<'_>;           // clears the reused operation buffer
    pub fn apply(&mut self, surface: SurfaceKey) -> Result<AppliedPatch, SceneError>;
}
pub struct Applied { pub id: SceneVersionId, pub released: ReleasedContents }
impl SceneWriter<'_> {
    pub fn mint_node(&mut self) -> SceneNodeId;
    pub fn next_content_version(&mut self) -> Result<ContentVersion, SceneError>;
    pub fn push(&mut self, op: SceneOp);
    pub fn current(&self) -> &SceneVersion;
    // a boundary's new content, built into one the owner reclaimed when it holds one
    // and finished by `ContentBuilder::finish_shared`
    pub fn content_builder(&mut self) -> ContentBuilder;
    // a run's chunk, written into one the owner reclaimed when it holds one;
    // `commands` is left holding that chunk's emptied list for the next recording
    pub fn chunk(&mut self, owner: RenderId, ordinal: u32, version: ContentVersion,
        commands: &mut DisplayList) -> Arc<Chunk>;
    // a composited-layer update: `content`'s stream shared, the named effects replaced;
    // a refused one leaves its layers with the owner, which drops them with what the next
    // apply or completion releases, or when the next patch opens
    pub fn with_effects(&mut self, content: &BoundaryContent,
        replaced: impl IntoIterator<Item = (EntryIndex, Layer)>)
        -> Result<Arc<BoundaryContent>, EntryIndex>;
    // a repaint of a few render objects: `content`'s stream shared, the chunks there replaced (ADR-0642)
    pub fn with_chunks(&mut self, content: &BoundaryContent,
        replaced: impl IntoIterator<Item = (EntryIndex, Arc<Chunk>)>)
        -> Result<Arc<BoundaryContent>, EntryIndex>;
}
```

`Publish` on an id the owner minted and the version does not hold creates the node, unattached
until a parent's slot names it. `Place` moves a node in its parent's slot space without
republishing either content. `Retire` frees a node no slot names. `mint_node` advances the slot's
generation when it issues the id, so an id from a patch that is never applied is stale forever; a
slot whose generation would overflow is retired, and running out of the 2³² slots panics with
`BUG:`, as `scenes_painted` does for its `u64` (`paint.rs:372-377`). `apply` consumes the
operations the writer buffered. It validates each of them against the version and the rest of
the patch before it builds anything, and refuses an id of another lineage (before its slot key is
read), an unknown or stale id, a retired node a slot still names, a node named by two slots, a
slot that names its own ancestor (found by walking up from the parent, at most as many nodes as
the version holds) and a depth past `u32`. A render object may paint a child at several places of one
content, and the repaint boundaries under that child have one node each: the paint walk leaves such a
node one slot, at the last place, or at the last that shows where a group shows nothing of a later one.
The presented nodes and the input regions are told of the same place, but where a clip hides the last
one whole ([gap](../gaps.md#a-repaint-boundary-painted-twice-is-painted-for-its-first-place)). A second node for
the second place would hold the subtree's recordings twice and make each repaint of the boundary
publish both, for a case no widget of the workspace paints. A content that lost a slot this way keeps
no stretches (§2), so its next repaint walks it whole. `apply` runs no code the scene does not own and hashes
nothing: its working sets are slot-indexed, kept by the owner and cleared per patch. A republished
content reads its old and its new slots and writes only the children it gains or loses, since a child
named before and after keeps its parent; one that keeps its predecessor's stream reads none. On `Ok`
it hands back, beside the new id, the version it replaced and the contents a fold of the pending log
let go of (§7), to drop once the owner is free. On `Err` the version and
the pending log are as they were, and the node ids and content
versions minted for the refused patch stay spent.

A node stores its parent and depth, so the common ancestor of a leader and a follower is found by
depth in O(depth), not by id order (`layer_tree.rs:305-326`). A node attached under a new parent has
the depths below it recomputed, counted as `scene_depth_updates`. The indexes change on a
`Publish` whose entries in them differ from the old content's (the old ones leave,
the new ones enter) and on `Retire`, and on nothing else; an unattached node's links resolve to nothing. Two leaders on one link resolve to the
one indexed last, and a debug build asserts, as `LayerTree::push` does today
(`layer_tree.rs:226-234`). `SceneVersion::follower_transform` takes the follower's address in the version
(node and entry) and keeps ADR-0276's rule; `resolve_follower_transform` over a hand-built tree
is its oracle, behind `flui-layer`'s `testing` feature.

A later operation that writes one effect property without republishing content is a new `SceneOp`
variant: §4 already stores the subtree bounds and §6 the footprints its damage needs.

§4. **Damage is the footprint of the applied patch.** `apply` computes, in device pixels under the
version before and after it:

- Only nodes the root reaches contribute; a change to an unattached node damages nothing.
- `Publish` pairs old and new entries by key: a chunk by its `(owner, ordinal)`, an effect by its
  own `(owner, ordinal)`, a slot by its node. A chunk with a new version, or an effect whose layer
  changed, damages its old and new bounds; an unpaired entry damages its bounds; kept entries whose
  paint order changed damage both positions, by the longest-increasing-subsequence rule the differ
  uses (`differ.rs:532-566`); a slot under a changed effect chain damages its child's subtree
  footprint under the old and the new chain.
- `Place` damages the node's subtree footprint at the old and the new placement.
- `Retire` damages nothing, since only a node no slot names can be retired.
- After the operations the followers the patch may have moved are resolved again (counted as
  `followers_resolved`). A follower is passed over when the patch changes nothing on its chain or its
  leader's (it places no node there, records none anew, and replaces no effect over either), the root reaches both, the link has the one leader it had, and neither stands under
  another follower; the patch climbs from each node over the followers once, and reads for each
  follower the effects over it in its own content. One whose transform changed, or that a leader's clip hides in one
  version alone, its own `LeaderClip::Hide` or that of a follower on its chain, damages its subtree footprint under
  the old and the new transform. None is read where the patch only replaced effects that hold no leader, no follower
  and no child boundary. A follower is no longer damaged every
  frame. The followers of a republished
  boundary pair with its old ones in one pass over each side's links (`follower_pairing_reads`).

A subtree's footprint is its stored bound (`NodeRecord::drawn`) mapped through the chain to the surface, grown by
its kernel and rounded outward (ADR-0098 §6). A node's bound, in its own space, covers
its content's bounds and each child's bound mapped through the child's placement and the
effects above its slot. Its kernel is how far, in device pixels, the filters in the subtree spread
past those bounds once mapped: the renderer takes a blur or morphology kernel in physical pixels
whatever the transform, so a bound in the boundary's space, which a shrinking ancestor shrinks,
cannot hold it; a magnifier scales the kernel it takes, with the source pixel its input covers in
part, which it reads whole, and a transform filter that is not a uniform scale has no kernel bound
inside its boundary. A blur a draw carries, a shadow's or a mask's, is measured in the units of its
space, and the map carries it with the draw, so its reach is in the bound alone (ADR-0545 §3).
A filter adds its own
kernel to the maximum of its children's, so kernels sum along a chain and take the maximum across
siblings; inside a boundary a
filter moves what it takes and leaves its spread to the kernel, and a clip over a scope with a kernel
bounds it by the clip, its kernel spent. Both follow from the version alone, whatever patches led to
it: a boundary that drew far away once, or held a motion track its producer has taken out, weighs on
no later footprint. A track weighs for as long as the content holds it, settled or not;
its node hears that it settled, at the latest once it is in view again (ADR-0439 §6). A patch refits the nodes whose
content, transform or children's bounds it changed, deepest first. Content that changed is folded
over its effects and slots, O(entries). Where the content stands, the change of a child is taken on
its own, O(depth), as long as another part of the parent reaches as far as the child did on each side
the child gave up, and blurs as wide where the child gave that up: the parent's bound lies further out
there, or one of the few entries next to its slot holds it too, as the rows of a list do. Otherwise the
parent is folded, and so it is when the child's kernel changed, when it begins or ends to blur, when
a map that mixes the four sides, one that scales the axes apart where anything blurs, a filter or a
clip that cuts the child away stands above its slot, and when half of the parent's effects and slots changed at once
(`bounds_reads` counts the effects and slots read). A fold on each change would be exact and simple,
and reads a list of 10,000 rows for a row that repaints inside it; bounds that only grow, as this
record had them, read O(depth) and keep every place a boundary ever drew; an extreme kept for each
side over the slots, in a tree in the content, answers any change in O(log entries), and makes
each content carry and copy that tree whether or not a child ever draws back. The refit keeps such a tree
beside the versions instead, for the parents it folded last, eight of them: what runs of 16 slots under
one parent draw, and runs of those runs. The first fold of a parent with 64 effects and slots or more
reads them all, and one after it the 16 slots around each child that changed since and the runs over
them, O(log entries). The tree tells of the last applied version alone, so what a refused or an unwound
patch left is read again. A slot under an effect of its own is in no run and is read each time
([gap](../gaps.md#a-partial-frame-asks-about-each-slot-of-a-long-list-alone)). A footprint is a rect over what
may be scattered or turned, so it can over-report and never under-reports. A clip on the chain from
the surface to a node cuts the node's footprint by the whole
pixels it touches once mapped to the surface, since
an anti-aliased clip's edge can show content in a pixel it covers in part (for a hard clip,
which snaps, that is an over-report). A clip inside a node's own content cuts what it holds in the
space of the clip, and keeps there what a pixel of the surface can show of the two: what they share,
or where they share nothing the strip of the clip nearest to the content. A pixel whose sides the map
keeps upright and that touches the clip and the content touches that box or that strip whatever its
size, since the three meet on each axis. One that a map turns stands beside it by a part of itself,
half a pixel under a turn that scales both axes alike. That distance is kept in device pixels beside the
box, as the kernel is, and grows the footprint once the box is mapped, whatever scale stands above it
(ADR-0517). A display list is cut the same way by the clips it records, in its own space, so its box and
the one a child node stores are read alike. A footprint of an entry of the content knows the whole chain,
but for what an effect a patch only composites again holds, which is folded once for both versions. Under
a chain that is known content too far from the clip for one pixel to touch both is cut away, by a pixel's
reach along each axis of the clip's space; a blur is in the content by then, as far as the renderer takes
it on the surface, and a cut spends it. What is under a perspective is drawn flat, in the pixels of the
space around the layer, and shown through its camera (ADR-0437 §2), so the chain is read in two parts:
maps, clips, kernels and turned pixels inside the camera land in the flat picture, and the box of what they
make, grown by the pixel its own grid can stand off the one around it and by the one a sample reads, is
taken to the box of its projected corners. What stands behind the camera lands nowhere, and what crosses its plane has no bound but the clips outside
the layer. A
node's stored bound, which the cull and the footprint of a placed or slotted node read, keeps the strip
however far the content is, and keeps whole a clip that cuts a blur or that a motion track turns. It has no
bound across a camera, since how far the flat pixels show follows from the maps above the node: a footprint
whose scope has none in its space is the union of its parts, effects and slots read down to those that have
one, each through the whole chain, or the clips around it past 1024 of them. The cull enters such a node. A
follower's map counts as it resolves. A chain takes
each transform as the renderer does, by what it makes of the plane: two turns out of the plane, one
inside the other, flatten one after another and do not add up as their product would (ADR-0437). A
follower and its leader are placed by the same chains, so one stands where the other is drawn. The
engine culls with the
same bounds. A chain, placement or
bound that is not finite makes the frame `Full(NonFinite)`; a singular chain draws nothing and
contributes only its old footprint.

§5. **The damage type.**

```rust
pub enum DamageRegion { Unchanged, Region(Region), Full(FullReason) }      // exhaustive
#[derive(Clone, Copy)]
pub struct Region { rects: [DamageRect; Region::MAX], len: NonZeroU8 }     // MAX = 8
pub enum FullReason {
    FirstFrame, SurfaceChanged, AboveThreshold, Unbounded, NonFinite, DamageOff,
    Resync(ResyncReason),
}
pub enum ResyncReason { BaseMismatch, RasterReset, Rebuilt }
impl DamageRect {
    pub fn try_covering(rect: Rect<f64>, surface: (u32, u32))
        -> Result<Option<DamageRect>, NonFinite>;
}
```

The rects of a region are non-empty and pairwise disjoint. Inserting a rect merges it with every
rect it overlaps, or shares a whole side with, into their bounding box, and merging repeats until
none qualify; a ninth disjoint rect merges the pair whose bounding box adds the least area, under
the same repetition. A region's area is a `u64` that cannot overflow, since
disjoint rects inside a surface cover at most its area;
above `full_above` of the surface (`DamageMode`, one half by default) the region becomes
`Full(AboveThreshold)`. `union` keeps the first `Full` reason. `try_covering` refuses a
non-finite rect with `NonFinite`, which becomes `Full(NonFinite)`; `Ok(None)` means empty or off
the surface, nothing else. `DamageRegion` is exhaustive, as `PresentOutcome` is (ADR-0068 §2):
the wildcard arm of the former raster owner that turned an unknown variant into a full repaint is
deleted, and a new variant is a compile error in every consumer. `Region::MAX` and `full_above`
are hypotheses the perf scenario under Confirmation measures.

With damage off (`FLUI_DAMAGE=off`, `raster_lane.rs:163-183`) every publication is
`Full(DamageOff)` and the raster side records every chunk afresh instead of reading the recording
cache (§9), so the switch stays the field fallback for stale pixels it is today
(`raster_lane.rs:163-166`). The scene stays retained: it is the frame's input, not an optimisation
of it.

Every sink applies the publication's damage, the web's included (it draws through the raster
executor's slots, ADR-0305), and the region policy lives at the seam, so a backend that ignores it
is the defect this section removes, not a platform choice.

§6. **One function says what an effect reads.**

```rust
pub fn read_closure(effect: &Layer, ctm: &Matrix4, content: Rect<f64>) -> Closure;
pub enum Closure { None, Bounded { reads: Rect<f64>, writes: Rect<f64> }, Unbounded }
```

`reads` is what the effect samples (for a blur, the kernel's reach as the renderer implements it,
under the norm of the CTM) and `writes` what it changes; a chunk with `reads_destination` reads and
writes its own bounds. Damage that meets an entry's `reads ∪ writes`, unless one rect of the
region already contains it, joins `reads ∪ writes`; damage that meets one member of a backdrop
group joins the rect over every member's, so the group lies in one rect and captures where a full
frame captures (ADR-0230).
The entries of a frame are a `Closures` set, which `close_over` takes. The joins and the region's merges repeat to a
fixed point, at most 64 rounds (the cap of `frame/protocol.rs`), past which the frame is
`Full(Unbounded)`; damage that meets a `Closure::Unbounded` is `Full(Unbounded)`. A
filter under a camera, or in a motion a track draws, reads and writes in the pixels it is drawn in, and both rects
are taken from there to the surface as §4 takes ink (`EffectSpace::shows`). The picture under a camera is drawn as
far as the box over what is asked of the pixels around it, so a filter near the edge of what shows reads ink seen
nowhere: a rect that reaches past a clip around the camera, or past the surface, takes all that one leaves, one on
a plane drawn in parts (ADR-0591) takes all the parts, and a
partial frame then draws as much of the picture as a full one. A
foreground image filter is read only once the region meets its node's subtree footprint, which holds
all it writes, and then with the node's other filters in one fold of its content; a backdrop or colour
filter and a reading chunk cost their chain. The filtered-node index and each content's list of its
closure entries keep the closure at O(filtered × depth), never a pass over a node's other chunks,
plus one fold of each filtered node the damage reaches. The
scene owner's `apply` and the raster side's texture
damage (§9) call this function; the differ's rule (`differ.rs:480-507`) and the engine's
(`frame/protocol.rs`) are deleted. At the fixed point every footprint the region meets lies
inside one of its rects, so each rect can be redrawn alone (§9).

§7. **The owner publishes a version and a base.**

```rust
pub struct SceneOwner {
    lineage: Lineage,
    mint: IdMint<NonZeroU64>,
    current: SceneVersion,
    acked: Option<SceneVersionId>,
    pending: PendingLog,                                   // at most 16 entries
}
pub struct ScenePublication {
    pub base: Option<SceneVersionId>,
    pub scene: SceneVersion,
    pub damage: DamageRegion,
}
pub struct SurfaceKey { pub size: (u32, u32), pub generation: SurfaceGeneration }
impl SceneOwner {
    pub fn publication(&self) -> ScenePublication;
    pub fn completed(&mut self, rastered: Option<SceneVersionId>) -> ReleasedContents;
    pub fn renew(&mut self, reason: ResyncReason) -> ReleasedContents;
    pub fn restock(&mut self, reclaimed: SpareStorage);   // what `reclaim` kept, emptied
}
impl ReleasedContents {
    pub fn reclaim(self) -> SpareStorage;                 // runs the destructors, keeps the buffers
}
// flui-runtime; `surface_size` is unchanged, and `epoch` is the frame's stamp (ADR-0305 §4)
pub trait FrameSink { fn submit(&mut self, epoch: FrameEpoch, publication: ScenePublication) -> SubmitVerdict; }
// flui-engine
pub struct RasterOutcome { pub address: PresentationAddress, pub epoch: FrameEpoch, pub status: FrameStatus,
                            pub rastered: Option<SceneVersionId> }   // `rastered` is the addition
```

The UI runtime holds one `SceneOwner` per presentation. The pending log keeps, per applied version
not yet acknowledged, its id, its damage and the contents it replaced. A
publication's base is `acked` and its damage is the union of the log: `Full(FirstFrame)` without a
base, `Full(SurfaceChanged)` when the log spans two surface keys, since a version applied for another
key than the one before carries that damage itself. A seventeenth entry folds the two
oldest into one (the union of their damage, the newer id, the newer contents; the older contents
go back with the apply's `AppliedPatch::released`), counted as `pending_log_folds`: the
damage stays relative to the same base and only over-reports, so a long raster stall costs a larger
region, never a lost one, and never more than sixteen entries of buffers. `renew` takes a new
lineage and empties the version, the slots and the
log; every node id of the old lineage is refused as `ForeignNode`, and `renew` makes
the next publication `Full(Resync(reason))`. Raster-side state and inspector links keyed by a
node are keyed by its `SceneNodeId` (with the `ContentVersion` where a recording matters), which
carries the lineage, so no separate lineage pair is kept.

`SceneSnapshot` carries `base` and `scene: SceneVersion` (`scene_snapshot.rs:172-180`). It still
moves by value; what it shares with the owner is immutable, and its doc's "ownership transfer, not
reference counting" (`scene_snapshot.rs:155-159`) now means that the snapshot is moved and its
nodes are shared. A slot's inbox stays latest-wins; a superseded frame's damage folds into the
survivor (`executor/sender.rs`). The executor reads no `base`: the owner planned the damage against `DamageBaseline` before the send, so the fold unions the damage and the texture updates and keeps the survivor's other fields.

The raster side holds, per presentation, the version whose image it last committed and the
`SurfaceKey` that image is on (`DamageBaseline`). A publication for another key, a surface recreated at
the same size included, is `Full(SurfaceChanged)`, and a lost device or lost GPU resources forget
both, since the image went with them. It accepts a
publication's damage when that version and the base share a lineage and `base.seq <= held.seq`,
because damage from an older base covers every change since a newer one; otherwise the frame is
`Full(Resync(BaseMismatch))`, or `Full(Resync(RasterReset))` when it holds nothing. After a
successful submission (ADR-0100) it holds the new version; a failed or unshown frame leaves the held
version as it was, so its damage stays owed through the base, not through an accumulator a reset can
clear. The slot's settlement is where the held version is reported: `RasterOutcome` gains
`rastered` when the owner acknowledges versions, and no settlement names one today.

`completed` moves `acked` forward only, ignores an id of another lineage, drops the log entries at
or below `acked`, and hands back the contents they replaced as `ReleasedContents`, which a caller
holding the owner borrowed passes to an `Outbox` (ADR-0287), so their destructors (an annotation's
value is user code) run once the owner is free. `apply` keeps the version it replaces among the
two it retires and hands each back the same way once no other holder (the raster side, a
pipeline, a probe) reads it, or when a newer one pushes it out; `renew` hands back its version and
every retiring one. The caller frees what it is handed with `ReleasedContents::reclaim`, which runs
those destructors and keeps, emptied, the version records, table nodes, contents and the chunks of
those contents (each with its `DisplayList`) the owner held alone; `SceneOwner::restock` takes
them back, the next apply copies a shared table node into an emptied one, and a composited-layer
update (`SceneWriter::with_effects`) writes into an emptied content, so a frame that moves a layer
allocates nothing in the scene once the owner holds as many emptied contents as the frame
releases and each content stays within the room an emptied one keeps. A repaint builds each
boundary's content into an emptied one
(`SceneWriter::content_builder`, finished by `ContentBuilder::finish_shared`), its
layers' room and `Arc` reused, and its stream's `Arc` and vectors too while the emptied content
kept a stream of its own (each emptied content keeps bounded room; `flui-layer`'s
`ARCHITECTURE.md` names the caps), and writes each run into an emptied chunk
(`SceneWriter::chunk`): the run is moved into the chunk's own command list and leaves the canvas its
buffers (`DisplayList::refill`), which records the next run into them (`Canvas::record_into`); a
chunk someone else still holds is dropped, never emptied.
Buffers come back with the completion while only the `Copy` id crosses up (ADR-0045 §1). A refused
submit changes nothing: the next publication's damage still starts at `acked`.

A frame that was not shown (`PresentOutcome::NotShown`, ADR-0068) is retried by publishing the
version the owner already holds: `acked` did not move, so the publication's damage is still every
change since the last shown frame. The engine draws every retry after `NotShown` in full: the
executor owes its slot a full redraw (`RasterReset`) on that verdict, and the full frame replays
from the recording cache every chunk it kept under the same key, so it records nothing it already
holds.
The presentation's scene holds the withheld version as a debt beside the target (surface size in
device pixels and device pixel ratio) the current version was applied for; the retry's wake
(`wake_frame()`) runs a frame, and a frame whose paint finds nothing to change publishes that
version again with nothing painted (`crates/flui-runtime/src/presentation_scene.rs`,
`held_retry`). Only a verdict or a new version pays the debt: the raster side showing that version
or a later one of its lineage (an acknowledgement that arrives while a frame holds the scene is
applied when the scene returns), or a frame that applies a version. A republish pays nothing, so a
republished frame discarded before its submit leaves the debt to the next frame. Only the
settlement of a frame of the current tree owes its version, and a debt for a later version of the
lineage is never replaced by an older one. The retry repaints the tree in full instead when the
target changed since the version was applied or a newer version was applied since the withheld
one: the newest tree is drawn. A repaint the host asks for in between (a device rebuilt, a surface
restored, a display changed, or a painter that went with a failed frame, which the executor counts in
the `painter_epoch` of `RasterSender::device` and the host reads before each frame, ADR-0305 §7, §8) dirties the
tree, and that frame applies a new version as any frame that paints does; a retry that reaches a
raster side whose recordings went (a resource epoch advanced) records again what it draws, since a
recording is keyed by the resources it names. A surface reconfigured in between makes that
publication `Full(SurfaceChanged)`, as any change of `SurfaceKey` does. Flutter's counterpart is
`Rasterizer::DrawLastLayerTree`.

§8. **Paint starts at each owed boundary.** `PipelineOwner::run_frame` takes a `SceneWriter`. It
paints the boundaries in the paint queue, deepest first (the order `paint.rs:127` already sorts),
so a child's node exists before its parent's slot names it, and no other: a clean boundary emits
nothing, and a clean boundary whose position changed emits `Place`. The owner keeps per boundary
a `BoundaryRecord { node, content: Arc<BoundaryContent>, origin, offset_override, parent }`, the
values ADR-0253 §2's replay carried down. A boundary painted alone receives the paint anchor a walk
from the root would have given it by walking its records' `parent` chain, O(depth) per painted
boundary: an ancestor that moved without repainting changed only its own record, so the derived
anchor cannot go stale, where a stored anchor per record would be a second copy to invalidate on
every `Place`. A disposed boundary's node is retired. The runtime applies
the patch where it now freezes the per-frame tree
(`crates/flui-runtime/src/ui_runtime/frame.rs:625-639`), with its own node for the performance
overlay, republished when the overlay's numbers change; the overlay-style probe, input regions,
leader watches and follower hit-test placement read the applied version. The runtime reports it to
`PipelineOwner::scene_applied`, which reads off it, for hit-testing and input regions, the transform of each follower the patch
moved (`SceneOwner::moved_followers`) or whose boundary was painted
(`SceneVersion::follower_transform`, the resolution the engine draws by), and the
geometry of the watched leaders the patch may have moved (`WatchedLeaders`, which compares the
version with the one before it; `leader`, `leader_origin`, and `leader_placement`, the map
onto the surface and the clips on its chain); the runtime then probes the overlay
style (`SceneVersion::find_annotation`) and collects the input regions. A device-pixel-ratio
change re-records every chunk,
as the captures are dropped today (`paint.rs:116-120`), and changes the root placement:
`Full(SurfaceChanged)`.

A frame whose paint emits nothing applies no patch and publishes nothing: the version the raster
side holds is what the window shows, so an idle frame costs no submit. These frames publish the
current version again with nothing painted, its damage still counted from the acknowledged base:
the retry of a version the surface withheld (§7), a frame of an external texture, the frame a
window that lost what it showed is owed, and the frame a window whose background changed is owed,
which publishes a version of its own with the new background and full damage (ADR-0469 §1). The
last three are one answer, `PresentationState::owes_publication`, which every frame gate reads
beside tree work. A texture
frame or retirement waits in the presentation's `TextureRegistry` and wakes the runtime, as
Flutter's `markTextureFrameAvailable` schedules a frame. The held version owes a publication for
it when it was applied for the target the pipeline now lays out for, the window has not refused
it, and a retirement waits or an attached entry of the version draws a texture with a pending
frame (`PresentationScene::owes_texture_frame` over `TextureRegistry::has_updates_for` and
`SceneVersion::draws_texture`). That answer, through `owes_publication`, is what the runner's gate counts as tree work
(`UiRuntime::has_pending_tree_work`, under the holds tree work has: not hidden, no dropped-frame
backoff, not saturated, device not given up), what admits the presentation's segment and what the
frame republishes for. So a frame fed while the previous one renders, after the host took the
updates and before the frame's end clears the redraw mark, is still seen by the gate. When the
frame's paint emits nothing it publishes the held version, which carries no scene damage once the
raster side showed it, for the raster host to take the texture's frames with
(`RasterHost::submit` into a buffer it keeps, `TextureRegistry::take_updates_into`, §9). A target
change owes nothing: the repaint it asks for carries the frames, and a repaint that cannot run
(a layout that waits for input) leaves no texture work for the gate to spin on. A texture no
attached entry draws (an offstage subtree) owes nothing, and a version the window refused owes
nothing while it is current, until the raster side shows it or a later version of its lineage,
since a refused window costs none (ADR-0334 §4); their frames wait in the registry, the newest
per id, for the next publication. A window whose raster executor died takes its frames into its
slot's carry, which a replacing executor receives, so none stays owed. The registry keeps a frame
until a host takes it, so a frame withheld before the host took it is published again by the
next, several frames fed between two frames go out in one publication with the newest frame of
each texture, a texture frame fed while the tree has a change goes out with that change's version,
and a frame after the host took them publishes nothing. The `Texture` widget neither rebuilds nor
repaints for a frame; its leaf repaints only when it is given another texture
(`crates/flui-widgets/src/image/texture.rs`, `crates/flui-runtime/src/ui_runtime/frame.rs`).

§9. **The raster side retains recordings and redraws a region rect by rect or under its box,
whichever costs less.** The engine walks the held version and steps over what cannot land in the
damage: a chunk by its bounds, a child boundary by its subtree footprint, and an effect with
everything under it by what they draw together, each through the chain above it. Many siblings, the
entries of one parent (the boundary itself or one effect), are stepped over a block at a time, by
the union of what each block draws. An effect that holds a child boundary or a follower is entered,
since what they draw is its version's to know and not its content's, and slots are asked about one
by one for the same reason. Where all a child boundary draws lands in the damage and no clip around
it cuts that (`SubtreeCull::holds`), so does each of its chunks and child boundaries outside an
effect, and the walk asks about none of them. What an effect draws is kept in the space around it, whatever maps that
space, so a clip that cuts any of its content counts there whole. A partial
frame redraws its `Region` in one pass per rect, at most `Region::MAX`, or in one pass under the
region's bounding box, counted as `region_passes`: each pass clears its rect under that rect's
scissor and redraws
what a walk culled by that rect reaches, and a chunk that meets two rects is drawn in each, from
its kept recording when it has one. The invariant: no pixel outside the pass rects is written, and
every chunk that meets a written pixel is drawn there in paint order. One scissor around the region
with culling per rect breaks it: the pixels between the rects are cleared and not redrawn, or drawn
and blended twice.

The choice is made each time the damage is closed over its backdrop readers, at most
`Region::MAX` rounds a frame (`crates/flui-engine/src/frame/region_cost.rs`). A pass over a rect is
priced from the chunks that rect reaches, in units of one replayed command:

```text
pass(rect) = Σ (commands + CHUNK_COST) over the chunks reached + PIXEL_COST · area + PASS_COST
per rect   = Σ pass(rect)
box        = pass(bounding box)
```

The cheaper is taken, the rects on a tie. One walk of the version, culled by every rect at
once, prices the rects. The box replays at least the chunks they reach, so when those and the box's
pixels already cost as much as the rects, the box is not walked; otherwise its walk stops at the
chunk that brings it to their cost. Each walk still tests every child boundary once: over 3 600
boundaries planning took 0.3 to 0.8 ms of CPU in the
`region_cost` bench. An effect costs only
through the chunks under it: what a pass pays for each effect it reaches (a backdrop
snapshot, a save-layer's offscreen, an opacity group) is not weighed, so the rule prices a region
over many effects as if they were free. When the box is taken it is closed again, since it can
meet readers the rects did not, until one rect is owed or the rects win; a closure that has not
settled after `Region::MAX` rounds becomes a full frame. With the rects, a reader in the gap
between them, which no rect meets, is left as the last frame drew it. The precedents are Flutter,
whose raster cache redraws one bounding rect of the frame's damage, and Chromium, whose compositor
keeps a few damage rects or their union. Neither rule alone fits what was measured: in the
`region_cost` bench of `flui-engine` on an RTX 3070 Ti, two cells in opposite corners of a 60 × 60
grid at 1200² cost 0.24 ms of CPU and GPU time per rect against 3.5 ms under the box, and eight
spread rects over one chunk of 20 000 rects cost 5.2 ms per rect against 0.85 ms under the box, which
replays the chunk once instead of eight times.

`CHUNK_COST` (40 commands), `PIXEL_COST` (0.015) and `PASS_COST` (2 000) are fitted to that bench
under Direct3D 12 on an RTX 3070 Ti and an Intel UHD Graphics 770, over six flat scenes with five
damages each; three scenes of rounded cards and one of nested boundaries were kept out of the
fit. The weights are a compromise: a pixel costs the integrated GPU several times what it costs the discrete one. The
fits give a chunk 33 to 57 commands, a pixel 0.002 on the discrete GPU and 0.016 on the integrated
one, and a pass 1 200 to 3 000; a chunk from 20 to 60 and a pixel from 0.012 to 0.015 pick the same
plans. Over the 50 cases the plan taken is more than 5%
slower than the other in three on the discrete GPU and two on the integrated one, at worst by 28% on
each; the weights fitted on lavapipe, with no price for a chunk, miss in twelve and six, at worst by
a factor of 6.1 and 2.9. The cap `Region::MAX` is not fitted, and a tiling
mobile GPU is owed a run ([docs/gaps.md](../gaps.md#accepted-adr-sections-not-built-yet)). A chunk that
meets several rects and has no kept recording is recorded once per pass; recording it once and
splicing it into the later passes is not built, since on the `raster_share` bench no chunk was recorded in more
than one pass ([docs/gaps.md](../gaps.md#accepted-adr-sections-not-built-yet)).

A chunk's IR outlives the frame in a recording cache:

```rust
struct RecordingKey {
    content: ContentVersion,
    raster: RasterKey,
    ambient: AmbientKey,
    epoch: ResourceEpoch,
}
```

`RasterKey` is the canonical bits (ADR-0098 §4) of the linear part of the chunk's device transform
and of the fractional part of its translation; the integer part is applied at replay, so a chunk
moved by whole pixels replays without recording. `AmbientKey` is whatever the IR bakes from outside
the chunk beyond its transform: the size of the target a fill of the whole target covers. The
opacity it is entered at is not in it, since a translucent layer records into a group of its own
and is composited at replay. The scissor, the SDF clip and the clip chain it is entered under are
not in it either: ADR-0306 §2 records a chunk with none of them and applies the entry's where the recording
is spliced, so a chunk scrolled by whole pixels under a fixed clip replays. A chunk under a
projective transform is not cached. `ResourceEpoch` advances when every recording goes at once: a
font-source switch, whose new glyph atlas packs from its first texel, and a raster panic (§10). A
rebuilt device brings a new painter, whose recording cache starts empty. A glyph or image evicted or placed again leaves it: a recording holds the generation of
each glyph and image it names, and its splice misses when one changed (ADR-0461 §3). No kept recording reads the surface
format (a backdrop, which does, is a draw item and is never kept), so a format change keeps them.
A chunk's recording is captured only when the chunk is drawn under one key on a second frame:
capture copies every arena the chunk appended, and a chunk drawn once (every chunk of a first
frame, content that changes on every frame) pays for the copy and never replays it. Flutter's
raster cache is the precedent: `RasterCache` caches a picture only once it has been seen on
`access_threshold` frames (three by default). FLUI takes two, the earliest frame that tells a
repeated chunk from a one-off: on the `raster_share` bench, under lavapipe, two and three cost the
same on a first frame and on an update, and three only delays the first replay by a frame. Until it
is admitted a key is a candidate, held in a table of at most 4096 keys in the order they were last
drawn. When the table is full, a new key displaces the least recently drawn candidate if that one
was drawn on an earlier frame and is not tracked if it was drawn on this one, and each frame's end
takes out up to two candidates it did not draw, so the candidates of a lineage no target draws age
out. Each draw costs a bounded number of steps and the table is never walked whole; a frame that
draws more keys than the table holds admits the first 4096 on their next draw rather than
displacing each before it comes round again; and keys that change every frame give way to a
repeated key drawn after them. The bound that remains: a frame that draws 4096 new keys before a
repeated one leaves that one untracked for as long as it does so. A resource-epoch advance drops
the candidates with the recordings. Flutter's second rule, which
skips a picture too simple to be worth caching, is not taken: the measured frames capture nothing
once admission waits for a second draw, so it has nothing left to save there. An admitted entry
is inserted only after its recording completed and placed every glyph it asked for; a refused
capture starts its key over as a candidate. Eviction is least recently rastered first, by the
engine's memory ledger and its one budget
([ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)),
and a presentation's entries go when its slot detaches. Counters: `recording_cache_hits` and
`recording_cache_evictions`; the cache's bytes are the `Recordings` holder of
`RasterCounters::memory`. A chunk has one parent entry, so it never straddles an effect scope,
and a destination-reading chunk across a pass's rect is redrawn whole because the damage is
closed over it (§6): the renderer keeps no straddle self-heal. The raster side draws one form. A
scene authored by hand is a `LayerTree` that `Scene::new` converts into a version
(`SceneVersion::from_tree`: one node, each picture without children a chunk, every other layer an
effect), so the walk, the damage closure and the cull above are the only ones the engine has.

A texture frame or retirement drained with a publication (`RasterHost::submit`; when nothing else
changed, the held version §8 publishes for it) damages the device
footprints of that texture's users in the version it draws, closed under §6
(`SceneVersion::texture_damage`, which reads the texture-user index and works in a
`RedrawScratch` the host keeps between frames); a texture no entry draws damages nothing.
Damage already `Full` takes no union, and the union is held to the threshold the publication's
damage was: `DamageBaseline::damage_for` answers both together, so every host composes a frame's damage
the same way. A frame that carries a
texture frame and is not shown loses neither: a frame superseded in the slot's inbox folds its
damage and its texture updates into the survivor (`executor/sender.rs`), and one the
executor does not show (`NotShown`, a render error or panic) leaves the slot owing a full redraw
(`owe_full(RESET)`), which its next frame draws with the updates it applied. A new frame of a
native view's own content damages nothing: the system composes it under the surface, and the scene
holds the hole it shows through (ADR-0577 §1). The performance overlay is versioned
content: the runtime publishes its readout as one chunk at a node of its own and records it
again only when the readout changes (`the_overlay_records_its_readout_only_when_it_changes`), so
a frame whose numbers hold still damages nothing.

§10. **Failure paths.**

| Point | What holds after it |
|-------|---------------------|
| A paint pass that unwinds (a render object's own paint panic is contained in its node, ADR-0478) | The pass commits nothing (ADR-0062): no patch is applied, the version and log are unchanged, the paint queue keeps the boundary, and the next publication's damage still starts at `acked`. Ids and content versions minted for the failed pass stay spent and are never reissued. |
| A refused patch (`SceneError`) | A defect in the producer: a debug build panics with `BUG:`. A release build calls `renew(Rebuilt)`, the pipeline owner drops its boundary records and marks the root for a full paint, the frame is not presented, and a frame is requested; that frame publishes `Full(Resync(Rebuilt))`. A second refusal in a row is a defect the rebuild did not cure: that frame fails without asking for a retry, and the next frame waits for a change (`a_second_refusal_in_a_row_asks_for_no_retry`). |
| `seq` exhausted | `IdMint` refuses with `IdExhausted` (it never wraps), `apply` returns `VersionsExhausted`, and the refused-patch path renews the lineage, so `seq` starts over where no old version can equal a new one; a renewal with sequence left runs it on. |
| Owner retirement | Published versions stay valid on the raster side until the presentation's slot detaches; a new owner has a new lineage, so its first publication is `Full(FirstFrame)` and no recording of the old lineage is replayed for it. |
| A hot reload (`DevReloadHook`) | Code changed under the recordings and content versions, so the reload calls `renew(Rebuilt)` on every presentation's scene owner: the next frame is `Full(Resync(Rebuilt))` and no recording made by the old code is replayed. |
| A raster-side panic or device loss | The raster side holds no version for that presentation and drops its recordings; the next frame is `Full(Resync(RasterReset))`. The owner's `acked` does not move, so nothing it owes is dropped. ADR-0305 says where the panic is contained. |
| A base mismatch | `Full(Resync(BaseMismatch))`. |
| A lost or coalesced completion | `acked` lags; the log folds and the damage over-reports; nothing is lost, and a completion older than `acked` is ignored. |
| Arithmetic | Depth is checked (`DepthOverflow`); a region's area is bounded by the surface; a generation that would overflow retires its slot. |
| A non-finite rect, placement or chain | `Placement::try_new` refuses a non-finite offset at the producer; a non-finite footprint is `Full(NonFinite)`, never `Unchanged`. |
| User code | `paint_raw` runs before any operation exists, and `apply` runs none. The contents a version replaced (an annotation's `Drop` is user code) are released after `completed` has committed the owner's state, as ADR-0287 §1 releases a replaced value; on the raster side a version is dropped where a `Scene` is dropped now. Tracing events are emitted after the state commits. |

§11. **The full diff stays as the oracle.** `LayerDiffer` moves behind `flui-layer`'s `testing`
feature and compares `SceneVersion::flatten()` (a `LayerTree` built from a version, test-only) of
consecutive versions. The patch damage must cover the diff damage.

### Consequences

- Good, because a frame costs O(patch) in paint and recording, and in damage O(patch) plus
  a walk of the effects over each follower in its content, O(depth) for each follower it may have
  moved, O(filtered × depth) for the closure and one fold of the effects and slots of each parent §4 names; nothing walks the whole scene.
- Good, because two distant changes repaint two rects, and a boundary holding a follower and the
  performance overlay stop being repainted or damaged every frame.
- Good, because the pixels redrawn, the damage reported and the filter reads come from one function.
- Good, because owed damage survives superseded, refused, failed and unshown frames through the
  base, by construction.
- Bad, because the scene is a persistent structure: path copying, atomic reference counts shared by
  the owner and raster threads, and a table `flui-layer` has to write and test itself.
- Bad, because the contract spans `flui-layer`, `flui-rendering`, `flui-runtime`, `flui-app` and
  `flui-engine` and changes as one.
- Bad, because a child that draws back from a side it alone held has its parent folded over all its
  effects and slots, on every frame it shrinks (§4).
- Bad, because bounding rects and a folded log over-report, which costs pixels, and the recording
  cache costs memory under a budget still to measure.
- Good, because a retry after an unshown frame republishes the held version and re-records
  nothing (§7), where ADR-0068 §3 repainted the whole tree.
- Neutral, because the inspector's layer link (`Link::Layer`, `crates/flui-layer/src/scene/inspect.rs`)
  is made from the node's `SceneNodeId` (its lineage, slot and generation) and resolves only in a
  version of that lineage, so a boundary keeps its link across frames
  and a link into an old lineage resolves to nothing.

### Confirmation

- Compiler: `DamageRegion`, `FullReason` and `ResyncReason` are exhaustive and matched without a
  wildcard; `SceneOp` carries `SceneNodeId`, never an index; a placement exists only through
  `Placement::try_new`.
- Gates: `cargo xtask globals` passes with the lineage mint under its `counter` grant;
  `cargo xtask send-impls` lists no new `unsafe impl`; no author-written `Send` or `Sync` bound is
  added, so `cargo xtask send-positions` is unchanged.
- `flui-layer`: `tests/scene.rs` and `tests/scene_damage.rs`
  (`a_slot_naming_its_own_ancestor_is_refused`, `a_stale_generation_is_refused`,
  `a_node_of_another_owner_is_refused`,
  `a_node_named_by_two_slots_is_refused`, `a_refused_patch_leaves_the_version_and_log_unchanged`,
  `a_place_damages_the_subtree_under_both_placements`,
  `an_effect_chain_change_damages_every_slot_under_it`,
  `a_follower_resolves_after_its_leaders_boundary_moves_parents`); `tests/region.rs`
  (`a_ninth_rect_merges_the_cheapest_pair`, `rects_that_share_a_side_merge`, `merged_rects_stay_pairwise_disjoint`,
  `a_non_finite_rect_escalates_to_full`, `full_keeps_its_first_reason`); content-version tests in
  `tests/scene.rs` (`a_replaced_owner_never_reports_unchanged`,
  `an_exhausted_mint_renews_the_lineage_and_publishes_full`, through `IdMint::starting_after`);
  `tests/pending_log.rs` (`a_full_log_folds_its_two_oldest_entries`,
  `damage_from_an_older_base_covers_the_newer_one`, `a_base_from_another_lineage_renders_full`,
  `a_lost_completion_over_reports_and_never_under_reports`,
  `a_surface_change_in_the_log_publishes_full`); and the property test
  `patch_damage_covers_diff_damage`, which runs random trees, marks, moves and followers against the
  §11 oracle and fails on a planted patch that drops one operation's footprint;
  `stored_bounds_are_a_function_of_the_version`, which compares the bounds of random patched trees
  with those of the same scene published at once; and `tests/scene_bounds.rs` (a
  settled track and a child that drew back leave their ancestors as small as they are). The existing
  `union_table` and `bounds_round_outward_with_aa_margin` (`scene_snapshot.rs:213`, `:227`) are
  rewritten for `Region`.
- `flui-rendering` (to be added): `a_clean_boundary_emits_no_operation`,
  `a_paint_pass_that_unwinds_applies_no_patch_and_keeps_the_presented_version`,
  `a_boundary_holding_a_leader_is_retained`,
  `a_boundary_painted_alone_reads_the_anchor_its_parent_gave_it`. The existing
  `retained_frames_match_a_full_repaint_over_random_trees_and_marks`
  (`crates/flui-rendering/tests/nested_boundary_capture.rs`) compares flattened versions, and
  `pipeline_frames_diff_to_the_changed_boundary_rect`
  (`crates/flui-rendering/tests/boundary_contents.rs`) asserts the patch damage. The kept
  chunks of §2: `a_repaint_keeps_the_chunks_of_the_render_objects_that_owe_no_paint`,
  `a_render_object_above_a_change_keeps_the_chunk_it_records_again` and
  `a_render_object_no_mark_walked_through_keeps_its_chunk_unread` (`boundary_contents.rs`), and
  `flui-painting`'s `a_list_draws_as_another_that_holds_the_same_values` (`recording.rs`).
- Texture damage: `flui-layer`'s `a_texture_frame_damages_the_footprint_of_its_users`
  (`tests/scene_damage.rs`: a texture draw and a texture layer under a backdrop, closed over
  what the backdrop reads, a sibling and an unattached user left out), and `flui-app`'s
  `a_texture_frame_damages_only_its_users` (the `raster_host::tests`: a texture
  frame drained with an empty patch reaches the backend as its user's rect alone), with
  `a_texture_frame_over_most_of_the_surface_draws_in_full` (the union is held to the threshold),
  `a_full_frame_reads_no_texture_users` (full damage reads no user) and
  `a_replaced_texture_frame_still_damages_its_users` (a texture frame superseded in a raster
  thread's inbox damages its users through the survivor).
- Idle and texture frames (§8): `flui-widgets`' perf scenarios
  `perf_an_idle_frame_leaves_the_retained_scene_alone` and
  `an_idle_frame_after_a_texture_frame_publishes_nothing` (no submit, no allocation),
  `perf_a_texture_frame_republishes_the_held_version` (a texture frame builds, lays out and paints
  nothing, applies no patch, and the sink takes the frame with the held version),
  `texture_frames_between_two_frames_go_out_in_one_publication` and
  `a_texture_frame_rides_the_frame_of_a_tree_change` (the change paints what it alone paints);
  `flui-runtime`'s `external_textures` tests of `ui_runtime::tests`
  (`a_fed_frame_republishes_the_held_version`: no scene damage;
  `a_texture_frame_not_taken_is_published_again`; `a_hidden_texture_repaints_nothing`: no submit,
  no owed work; `a_frame_fed_during_a_submit_is_still_owed`: the gate sees a frame fed after the
  host took the updates; `a_refused_window_costs_no_texture_frame`;
  `a_shown_refused_version_takes_texture_frames_again`;
  `a_texture_frame_while_a_new_size_waits_owes_nothing`); `flui-layer`'s
  `a_frame_nothing_draws_owes_no_publication`, `taking_into_a_kept_buffer_folds_as_merge` and
  `a_version_draws_only_the_textures_of_attached_users`; `flui-testing`'s
  `each_window_takes_its_own_texture_frames` and
  `a_frame_in_a_lineage_a_reload_renewed_takes_its_texture_frames`; and `flui-app`'s
  `a_texture_frame_reaches_the_slot_as_its_users_damage` (the slot redraws the texture's user
  alone), `a_refused_window_costs_no_texture_frame` (a size the device refused, a render that
  panicked) and `a_window_whose_attach_the_raster_thread_does_not_answer_is_kept` (a dead
  executor's window owes no texture frame).
- `flui-engine` (to be added): `a_chunk_drawn_once_is_not_captured`,
  `the_candidate_table_stays_bounded`, `stable_keys_are_admitted_under_churn`,
  `a_cached_chunk_replays_the_command_stream_it_recorded`
  (ADR-0006 §6), `a_chunk_moved_by_whole_pixels_hits_the_recording_cache`,
  `an_atlas_reset_misses_the_recordings_that_name_its_texels`, `a_blurs_reach_stays_inside_its_read_closure`,
  `a_base_mismatch_renders_full`,
  `a_raster_panic_renders_the_next_frame_in_full`, and the readback row
  `region_frames_match_a_full_frame`, whose two damaged rects sit in opposite corners with
  translucent content between them, so a plan that clears the gap without redrawing it, or blends
  it twice, fails; `a_region_is_redrawn_the_way_predicted_cheaper`, whose cases fail with the
  plan fixed to either shape, and `a_region_redrawn_under_its_bounding_box_matches_a_full_frame`. The
  existing
  `latest_frame_wins_and_superseded_damage_folds_into_the_survivor`
  (`crates/flui-engine/tests/executor.rs`) and
  `a_moved_box_repaints_its_old_and_new_positions_only`
  (`crates/flui-engine/src/tests/damage_readback.rs`) stay.
- `flui-runtime` (to be added): `a_refused_submit_keeps_its_damage_owed`,
  `a_refused_patch_rebuilds_under_a_new_lineage` and `a_hot_reload_renews_every_scene_lineage`.
- The retry of a withheld frame (§7): `flui-runtime`'s
  `a_frame_not_shown_is_retried_from_the_held_version` (the retry paints no node, applies no patch
  and shows the withheld tree), `a_not_shown_retry_repaints_when_the_held_version_is_stale` (a row
  per guard: another surface size, and the late withheld settlement of a frame older than one
  painted since), `a_withheld_version_is_republished_only_for_its_own_target` (size, scale, a debt
  that a republish or an older debt does not pay and a version shown at or after it, or one
  applied, does) and `a_version_shown_while_the_scene_is_lent_pays_its_debt_on_return`;
  `flui-app`'s `a_withheld_frame_retried_over_a_reset_painter_paints_a_new_version` (a device
  rebuilt within one turn, or a sibling window's render that panicked, repaints the window and
  publishes a new version, drawn in full); `flui-engine`'s
  `a_withheld_slot_is_retried_in_full_after_its_siblings_panic` (lavapipe: the sibling's panic is
  counted in `painter_epoch`, and the full retry draws what a fresh renderer draws) and
  `a_frame_not_shown_is_retried_without_recording` (lavapipe; the engine has no path that redraws
  a held version of its own, so it drives the forced full frame of the same version a retry is:
  after a frame that failed once begun, that frame records no chunk and replays every one from
  the cache, and after a frame that panicked once it recorded, it records every chunk again and
  reports the recordings the panic and a reclaim before it dropped; the pixels are a fresh
  renderer's each time); and the perf scenario `not_shown_retry`
  (`nodes_painted = 0`, `scene_ops = 0`).
- The perf scenario `caret_blink_in_10k_list` (`crates/flui-widgets/tests/perf.rs`,
  counts in `crates/flui-widgets/perf/baseline/`), whose `nodes_painted` and `scene_ops` per blink
  are equal at 1,000 and 10,000 items; the engine's half is `flui-engine`'s
  `a_caret_blink_records_as_many_chunks_at_any_list_size` (lavapipe), a version of a caret
  boundary over a list boundary of 1,000 and of 10,000 row boundaries whose blinks enter, ask the
  cull and record as much at both sizes: one chunk, the caret's, in one pass per blink.

## Pros and cons of the options

### 1. A new tree each frame, a full diff and a multi-rect region

- Good, because it changes only the region type and the engine's scissor loop.
- Bad, because paint still re-composes O(layers) every frame (ADR-0253 §6), the differ still walks
  every node, and the engine still records the whole scene.
- Bad, because followers, textures and canvas layers are still damaged every frame, and the two
  footprint rules stay.

### 2. Raster-side subtrees grafted by command

- Good, because the raster side keeps recordings per boundary and the owner sends only what changed.
- Bad, because the structure lives on the raster side, so the owner cannot compute the footprint of
  a move or a follower without a mirror of it, a second copy of state to keep in sync.
- Bad, because a graft in a frame the latest-wins mailbox supersedes is lost unless commands queue,
  which turns the slot into an unbounded queue or needs a resynchronisation protocol of its own.
- Bad, because the raster side would mint and check the identity of owner-side objects.

### 3. A retained scene changed by typed operations (chosen)

- Good, because paint and recording are each O(patch), damage adds only the folds §4 names, and the
  raster side needs only the version and its base.
- Good, because footprints are computed where the structure is, before the hand-over, and the full
  diff stays as an oracle for them.
- Bad, because it adds a persistent structure and its invariants (parent, depth, links, bounds) to
  `flui-layer`, and every producer of the scene changes.

### 4. No retention

- Good, because nothing retained can go stale, and the code is the smallest.
- Bad, because every frame costs O(scene): `damage_scissor` measured 2901 µs for a full frame of 64
  layers against 56 µs for a damaged one (ADR-0061, "What it is worth").

## More information

- The measurements cited are `flui-engine`'s `damage_scissor` bench (ADR-0061), `flui-layer`'s
  `damage_diff` bench (`crates/flui-layer/ARCHITECTURE.md:172-173`) and `flui-app`'s
  `raster_share` bench.
- Revisit `Region::MAX`, the region cost's three weights (§9), the pending log's 16 entries and the
  recording cache's budget and admission threshold when the `caret_blink_in_10k_list` counts or a
  readback bench show another value wins; each is a constant, not a contract.
