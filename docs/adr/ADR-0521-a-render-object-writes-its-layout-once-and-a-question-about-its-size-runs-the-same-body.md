# ADR-0521: A render object writes its layout once, and a question about its size runs the same body

- **Status:** Accepted (2026-12-24)
- **Date:** 2026-12-24
- **Revised:** 2026-12-24 (a frame has no compositing phase,
  [ADR-0529](ADR-0529-a-frame-has-no-compositing-phase.md); the names of the hit, region and semantics
  hooks in §6), 2026-12-29 (the memory is named by an attribute, §1; §5 and §7 say what a settled
  memory and an edit of the tree by a listener do), 2026-12-30 (`hit_over_child`, `hit_under_child` and
  `semantics_regions` in §6, and what a source or a comparison that panics leaves; `prepare` and
  `Many<P, D, Kept>` in §3; the first and the highest line read from the children where they are asked for,
  `in_sequence`, `in_runs` and `holds_children`, §6; `#[keeps(..)]` in place of an output lent by the walk,
  §1 and §4, `contribute`, §5, and `kept_line`, §6)
- **Supersedes:** [ADR-0017](ADR-0017-build-during-layout-callback-seam.md) §1 and §5 for how a layout
  hands its constraints to a builder (the cell it publishes to);
  [ADR-0046](ADR-0046-render-update-impact-contract.md) §2 for what computes an impact (setters);
  [ADR-0190](ADR-0190-owner-local-render-invalidation.md) "Attachment lifecycle" for the `attach` and
  `detach` pair on a render object;
  [ADR-0406](ADR-0406-a-failure-names-its-layer-every-seam-of-a-frame-has-a-record-and-a-retained-result-is-held-to-its-recomputation.md)
  §4 for `check_predictions` only;
  [ADR-0433](ADR-0433-a-live-baseline-read-is-a-layout-dependency-of-its-reader.md) §3 for where a
  container keeps its line;
  [ADR-0440](ADR-0440-a-parent-whose-children-stay-in-their-sizes-finds-the-hit-child-by-searching-their-laid-out-rects.md)
  for the form of its declaration (an associated constant)
- **Related:** [ADR-0054](ADR-0054-the-viewport-commits-one-result.md),
  [ADR-0181](ADR-0181-fallible-text-and-layout-measurement.md) and
  [ADR-0417](ADR-0417-a-structural-edit-is-corrected-by-the-measured-move-of-the-shown-row.md)
  §2 (a stand-in is no measurement, a recoverable error is no stand-in, a returned correction is kept:
  all three hold here),
  [ADR-0308](ADR-0308-layout-build-fixpoint-charges-only-passes-without-progress.md) (the passes §7 waits for),
  [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md) and
  [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  §5 (the text context and the pixel ratio stay lent and their reads recorded; the contexts that lend
  them become `Cx`),
  [ADR-0424](ADR-0424-a-tap-is-classified-against-the-regions-on-the-path-of-its-down-by-the-binding.md) §2 (a region publishes its id: by the `identity` hook of §6)
- **Sources:** `chromium/chromium@e5e04bf1`, `linebender/xilem@dfaf9bab1e`, `DioxusLabs/taffy@6552ae5054`,
  `flutter/flutter@7cdce60728`, `androidx/androidx@5ea3a810bc`, `facebook/yoga@314274dac7`

## Context and problem statement

`RenderBox` (`crates/flui-rendering/src/traits/render_box.rs`) asks an author for the size rule of one
box up to eight times: `perform_layout`, `compute_dry_layout`, `compute_dry_baseline`,
`compute_distance_to_actual_baseline` and four `compute_*_intrinsic_*`. `RenderSliver` asks once, and
has the same questions about state and effects. Measured over `crates/flui-objects` on 2026-12-24:

| Fact | Number |
|---|---|
| Code lines of `perform_layout` in the catalog's boxes | 1 353 |
| Code lines of the two dry methods, reached only through `pipeline/owner/query.rs`, whose callers are tests | 1 458 |
| Code lines of the four intrinsic methods, in the 42 types that write all four | 1 844 |
| Types of 91 whose intrinsic size differs from their dry layout under an open axis | 29 |
| Setters that each decide what an update marks | 319 |

The copies disagree. A `Wrap` asked for its height measured a text wider than itself as one line and
laid it out as several. A box also changes itself inside layout: `perform_layout` takes `&mut self`, so
a motion is started, a scroll position written and a phase advanced by a run that may be repeated,
abandoned or answer for a failed child.

The scope is `flui-rendering` (the traits, the contexts, the question walk), `flui-objects` (the
catalog), `flui-macros` and the update path of `flui-view`. What shape lets an author write the size
rule once, and makes most of the mistakes above fail to compile?

## Decision drivers

- One size rule for each type, for a layout, a question about its size and a question about its line.
- A wrong call is a compile error where a type can say so, and a kit law where it cannot.
- A layout that is repeated or thrown away leaves nothing behind.
- A leaf author meets few names; a viewport author pays for what a viewport does.
- The surface is independent of how the walk decides what to run, so that the walk can change under it.
- The frame path stays synchronous, without a lock or an allocation for each node and run.

## Considered options

1. Keep one method for each question, and hold them together with a test.
2. Two bodies: a measurement that returns a size, then a placement that is given one.
3. One body, told by a mode argument whether it measures or commits.
4. One body over a room that says what it asks, with children as tokens and effects as values.

## Decision

Chosen option: 4, because it is the only one in which the size rule, the placement and a question are
one text, and in which a run has nothing to undo.

The names below live in `flui_rendering::layout`, which `flui-sdk` exports. `RenderBox`, `RenderSliver`
and their contexts stay until §8 removes them, so no name clashes.

### §1. One declaration, one body

```rust
pub trait Render: RenderConfig + Sized + 'static {
    type Children: Children;                       // §3
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE;   // §6
}
pub trait BoxLayout: Render<Children: InBox> {
    fn layout<'p>(&self, room: Room, kids: KidsOf<'p, Self>, cx: &mut Cx<'p, Self>) -> RenderResult<Size>;
}
pub trait SliverLayout: Render<Children: InSliver> {
    fn layout<'p>(&self, given: &SliverConstraints, kids: KidsOf<'p, Self>, cx: &mut Cx<'p, Self>)
        -> Result<SliverGeometry, Halt>;
}
pub enum Halt { Failed(RenderError), Correct(f64) }
```

The walk runs the body for a **commit**, whose result is shown, or for a **question**, whose result is
an answer and nothing else. The body cannot ask which it is. What it may ask is what the room asks (§2).

What outlives a run (§4) is named beside the derive, `#[remembers(M)]` with `M: Memory`, and `cx.memory()`
exists for such a type alone. What a run leaves for the hooks is named beside it, `#[keeps(G)]`, for
`cx.keep(value)` and `shown.kept()`. Neither is an associated type, since every type without one would
write `()`.

`Halt::Correct` is a sliver's request to move the scroll offset. It leaves a sliver by `?`. There is no
`From<Halt> for RenderError`, so a box that hosts slivers has to match on it.

A type that lays its one child out in its own room and at its origin (an opacity, a tap region, a
semantics label) has `Children = Through` and writes no layout; without a child it takes the least size
of its room, or all of it where its hooks say `fills_without_child`, as a listener's do. A blanket impl
of both layout traits over `Render<Children = Through>` makes it serve both trees.

The tree holds a `Mounted<T>`: the configuration with its subscriptions, what its last layout kept, the memory, the
draft (§5) and the bits of the hooks. It implements `RenderObject<BoxProtocol>` for a `BoxLayout` and
`RenderObject<SliverProtocol>` for a `SliverLayout`. A view implements, in place of `RenderView`:

```rust
pub trait ConfiguredView: View {
    type Protocol: Protocol;
    type Render: Render;
    fn configure(&self, ctx: &RenderObjectContext<'_>, shown: Option<&Self::Render>) -> Self::Render;
    fn unmounted(&self, ctx: &RenderObjectContext<'_>, last: &Self::Render) {}
    // the children of the view, as `RenderView` has them
}
```

A blanket impl makes it a `RenderView` whose update is §6. `shown` is the mounted configuration, from
which an update carries over what a gesture in progress holds; `unmounted` releases what `configure`
registered. Nobody has `&mut` access to a mounted configuration.

### §2. A room says what it asks

`Room` replaces `BoxConstraints` in the body. It is private, `Copy`, 32 bytes, and holds both bounds of
both axes.

```rust
pub enum End { Least, Most }
pub enum Limit { At(f64), Open, Content(End) }
impl Room {
    pub const OPEN: Room;
    pub fn tight(size: Size) -> Room;            pub fn loose(size: Size) -> Room;
    pub fn least(&self, axis: Axis) -> f64;      pub fn limit(&self, axis: Axis) -> Limit;
    pub fn asks(&self, axis: Axis) -> Option<End>;
    pub fn is_content(&self) -> bool;            pub fn is_tight(&self) -> bool;
    pub fn clamp(&self, size: Size) -> Size;     pub fn fill(&self, or: Size) -> Size;
    pub fn bounded(&self) -> RenderResult<Size>;
    pub fn constraints(&self) -> Option<BoxConstraints>;   // `None` with a content axis
    pub fn deflate(self, by: Insets) -> Room;    pub fn loosen(self) -> Room;
    pub fn open(self, axis: Axis) -> Room;       pub fn flipped(self) -> Room;
    pub fn within(self, axis: Axis, own: RangeInclusive<f64>) -> Room;
    pub fn give(self, axis: Axis, share: RangeInclusive<f64>) -> Room;
    pub fn asking(self, axis: Axis, end: End) -> Room;
}
```

- **An upper end is one of three things.** `At` is a number, `Open` is no limit, `Content` asks for the
  size of the content at its least or at its most. `limit` is the only way to an upper number, and it
  is a `match` of three arms: no getter returns infinity, and none reads `Open` and `Content` as one.
- **Only `asking` makes a content axis.** `deflate`, `loosen`, `open` and `flipped` keep one, so a box
  that pads or turns its child passes the question on without knowing of it. `give` replaces it: it is
  the parent's own decision.
- **`fill(or)` takes the room, and `or` where there is none.** The fallback is an argument, so a box
  that takes its room cannot answer 0 or infinity by omission.
- **A node's own limits hold in a question.** `within` clamps them into the room's bounds. On a content
  axis it records them in the room it returns; `clamp` and `fill` of that room obey them, `limit` still
  says `Content`, and `least` still says 0. Equal ends turn the axis into `At`. The record belongs to
  the node: `Kid::layout` and `Kid::ask` drop it before the child sees the room, because a child that
  scales its own child would meet it in the wrong unit.
- **Numbers are checked at the hand-over,** where the parent is known: finite and ordered lower bounds,
  no content axis in a commit. A breach is `RenderError::ContractViolation` naming the parent.
  `deflate` and `within` never go below zero.
- **A delegate of an application is given a `Room` too,** and its size goes through `fill` or `clamp`.
  A builder is given `BoxConstraints`: it is built for a commit, which has no content axis.

### §3. The kind of children is a type, and a child is a token

| `Children` | The body gets | A question |
|---|---|---|
| `()` | nothing | runs the body |
| `One<P, K>` | `Option<Kid>` | runs the body |
| `Many<P, D, K>` | `Kids`: an iterator in child order, which is all a body with a fixed role for each child needs, and `child(slot)`; `D` is the parent data, of which `Kid::data` gives a copy | runs the body |
| `Through` | no body | is asked of the child |
| `Through<Kept>` | as `Through`, of a sliver | is never asked: a sliver |
| `Repeated<D>` | `Passes`: sliver children, lent afresh for each pass of a box that scrolls | is refused |
| `Built<I, P>` | `Building::built_for(input)`: the child, once its element built it for that input | is refused |
| `Lazy<E, D>` | `Rows`: rows by index, and the table `E` | is never asked: a sliver |

`Through<Kept>` is a sliver whose hooks compute from its last layout: a clip or a decoration over all
the sliver can paint. The node keeps the constraints and the geometry, which `Shown::laid` lends to such
a type alone, and `Through` keeps nothing. The constraints are those its child's geometry was computed
under, which are another pass's where the child is served poisoned. The record is emptied when a layout
begins and written only with a geometry the walk accepts; while it is empty the node is neither painted,
hit nor published. A field that changes the shape therefore marks the paint and the semantics, and no
layout.

`InBox` and `InSliver` are sealed and say which kinds each trait takes. A type of any kind may answer
questions by the `answers` hook (§6) in place of the third column: a delegate whose size does not depend
on its children does, and so does a viewport that answers with what it last measured.

- **`Kid` has no size.** `ask(&self, Room) -> RenderResult<Option<Asked<'_>>>` asks any number of
  questions; `None` is a refusal, and the asker decides what to do. `layout(self, room)` consumes it and
  gives `Laid`. `Kids` gives each slot once: `child(slot)` answers `None` for one already given, and the
  iterator skips it.
- **`Laid` has a size, a line and a standing** (`size`, `line(kind) -> RenderResult<Option<f64>>`,
  `is_sound`). `place(self, at)` and `announce(self, at)` (in semantics and focus only) consume it. A
  `Kid` or `Laid` that is dropped is a hidden child, for paint, hit test, semantics and coordinates.
- **`overlay(self, room, at: impl FnOnce(Size) -> Offset)`** lays out and places a child that does not
  decide the size, such as a positioned child of a `Stack`. A question about the size skips it.
- **`prepare(self, room)`** lays out a child that is not shown now, such as the other children of an
  `IndexedStack`, so that its geometry is there once it is. Every question skips it.
- **Where the child lies is for the hooks of a type that says so.** `One<BoxProtocol, Kept>` keeps the
  rectangle of the last layout that ended well; `Shown` lends it with a word on whether it can be relied
  on, and a box that cuts what leaves it cuts while it cannot. `place_in(self, area, at)` keeps the
  area the child is aligned in beside its rectangle, for a hook that bounds the hits of the child by
  it: like the rectangle, it is of the last layout that ended well, and it does not go through the
  memory, which no hook sees (§4). `One<P>` keeps nothing, and reading the
  place there does not compile. `Many<P, D, Kept>` keeps one bit, whether the box holds every child it
  shows: a box that cuts what leaves it asks nothing else of them. A child the body dropped has no part in
  it, and neither has a failure below that child.
- **In a question, `Kid::layout` asks the child** the same room and commits nothing. A child that
  refuses counts as an empty one: its `Laid` has the least size of the room and is not sound. The answer
  above it stands, as a row holding a text and a builder is as wide as the text.
- **The lifetime `'p` is invariant,** so a token cannot be kept in the output, the memory or a later
  pass.
- **Children paint in child order and are hit in reverse,** whatever order they were laid out or placed
  in. The `order` and `present` hooks (§6) say otherwise.
- **`Rows::keep(band, also: Option<usize>)` is called after measuring.** A row left out is not a read of
  the list, and its pending text does not hold the frame. `also` is one row outside the band, such as a
  header that sticks.
- **What the element owns of a lazy sliver is lent by `Rows`:** the count it learned from the builder
  and the pinned indices. The element writes them through `Mounted`, which marks layout.
- **`Passes::pass(&offset, body)`** runs the slivers once. A `Halt::Correct` that leaves the body is
  written by the walk to the scroll position as it leaves, unclamped and heard by no listener
  (`ViewportOffset::correct_by`), whatever becomes of the pass, the frame or the proposal. The body
  gives it in the direction of the offset: a viewport negates it for a sliver before its centre.
- **A viewport** begins with the detached proposal of ADR-0181, which knows how its position follows a
  new dimension, and adds to it each correction of its passes. It clamps a copy of the sum and never a
  clamped value again. It goes on to its fixed point over an unsound pass, and proposes only from a
  sound one. Its scroll position is the one thing outside its configuration a body reads; every write of
  it but a correction marks the viewport, and a correction does not make a proposal old.

### §4. Each piece of state has one owner

| State | Owner, and who writes it | A run that fails | A run repeated in the frame |
|---|---|---|---|
| Configuration: the struct | the element, by an update (§6) | is not touched | reads the same |
| The last sample of a listened value | `Mounted`, when its mark is drained (§6) | is not touched | reads the same |
| What the hooks read beside the placements, `#[keeps(G)]` | the body, through `cx.keep(value)` | the new one is dropped, the shown one stays | starts without one |
| `Memory`: a phase, a caret's scroll, a header's reveal | `Mounted`, from the draft, once a frame (§7) | keeps its value | reads the value the frame began with |
| The draft: next memory, proposal, tells | `Mounted`, from the last commit (§5) | stays the last commit's | is replaced |
| The table of a `Lazy` sliver, and a move it has measured and not returned | the sliver's body, in place | stays | reads what the first run wrote |
| A returned correction, and the sum of all of them | the scroll position, written by the walk (§3) | stays | is in the position it begins with |
| The count and the pinned rows of a lazy sliver | `Mounted`, from the element (§3) | is not touched | reads the same |

- **`#[keeps(G)]` names what a body leaves for the hooks**, by `cx.keep(value)`: where the lines between a
  table's rows are, or that a grid's children lie row after row. It is one value and no storage a body
  writes into, so a run that fails cannot have changed what is shown, and a value that holds more than its
  type has room for allocates in each layout: one block for the edges of a table of more than one row. A pool
  that lends the storage of the last run would save the block and need a rule for what a body that panics
  wrote there. After a layout that keeps nothing the hooks read `None`.
- **`cx.remember(next)` asks for one more run in the next frame** when `next` differs, because a body
  may answer differently from its new memory. **`cx.remember_settled(next)` states that it does not:**
  the body, run again from `next` in the room the node has, gives the same size, lines and placements. It
  says nothing of another room, so a node whose answer to a question is in use is laid out again after it
  too. A header and a caret use the second, a motion's phases the first where a run is under way. The
  testing kit runs the law (Confirmation).
- **What paint needs is kept.** A hook does not see the memory, because a refused draft would pair a new
  layout with an old memory.
- **`Cached<K, V>`** is a value that depends on its key alone, held in memory with a fixed number of
  entries. `make` is a function pointer, so it captures nothing the key does not hold; the cache itself
  joins the font generation and the resolved text sizing to a key made with the text session, and a hit
  is recorded as a read of the session as a miss is. `Cached::revise` lends `make` the last entry to
  start from. Clones share the entries, and a question fills them for the layout that follows.
- **A correction has one owner at a time:** the table until the sliver returns it, then the position. No
  failure, repeat, suspension or refusal drops it, so content does not jump by an extent that was
  already learned. A jump written later overwrites the position, corrections and all, as it should.
- **A stand-in is not measured** into a table.

### §5. A body reaches the outside by a value

```rust
impl<'p, T: Render> Cx<'p, T> {
    pub fn tell<M: 'static>(&mut self, to: &Rc<impl Listens<M> + ?Sized>, told: M);
    pub fn propose<M: 'static>(&mut self, to: &Rc<impl Decides<M> + ?Sized>, asked: M) -> RenderResult<()>;
    pub fn contribute<M: 'static>(&mut self, to: &Rc<impl Gathers<M> + ?Sized>, measured: M) -> RenderResult<()>;
}
pub trait Listens<M>: 'static { fn hear(&self, told: M); }
pub trait Decides<M>: 'static { fn decide(&self, asked: M) -> Verdict; }
pub trait Gathers<M>: 'static { fn gather(&self, measured: M, by: RenderId); }
pub enum Verdict { Taken, Again }
```

A run's next memory, its proposal and its tells are one draft. A question's is dropped. A commit's stays
on the node until §7 hands it over or a later commit replaces it, so a motion is started and a scroll
position moved once however often the body ran. A run has at most one proposal; a second is
`RenderError::ContractViolation`. The one listener that may refuse is asked first, so nobody is told of
a step that was not taken.

**A record that several nodes are laid out by is told at once.** `cx.contribute(record, measured)` hands
`measured` to `Gathers::gather` as soon as the layout of the node has ended, inside the pass, where a
tell would wait for the end of the frame: the columns of the rows of one table agree in every frame that is
painted (ADR-0538 §3), so the row that widens one has the others laid out again before the paint. The record
only grows and the same twice changes nothing, which is what lets a layout that runs twice give twice. A run
that fails and a question give nothing, and a second contribution of a run is an error as a second proposal
is.

What a body needs to know of an answer beforehand is part of a sample: a motion's says whether a start
would land at once, so a size animated with no duration takes its size in the same frame.

`SliverConstraints` gains `user_offset: Option<f64>`: the scroll offset less the sum of all corrections
its position ever took, and `None` for a sliver that is not scrolled. A header steps by its difference to
the one it remembered. The same offset offered twice, after a refusal or a failure, is a step of zero,
and a correction is no step.

`cx.device_pixel_ratio()` is the ratio of the presentation, for a border or a stroke laid out in whole
device pixels (ADR-0425 §5). It is read when it is asked for, in a layout and in each question, and the
read is recorded: a new ratio lays the node out again and drops the answers it went into. A body that
does not ask is laid out again for none.

`cx.text()` gives a handle whose operations each borrow the text context for themselves. No loan is held
between them, so a paragraph may lay out an inline child between two. `cx.warn(text)` is a diagnostic of
a commit, given once for a node.

### §6. Configuration is compared, and optional behaviour is one table

`#[derive(RenderConfig)]` implements `fn update(&mut self, next: &mut Self) -> RenderUpdateImpact`: it
swaps in each field that differs and joins what the fields say. Each field has
`#[affects(none | layout | paint | layer | semantics)]`, or `#[affects(by = path)]` with a
`fn(&Old, &New) -> RenderUpdateImpact` where both values decide. A field without the attribute does not
compile. The replaced values stay in `next`, which the element drops after it returned the borrow of
the tree and applied the impact. A `by` field is swapped whatever the function answers, since two
delegates cannot be compared. Only the derive implements the trait, and a `Box` of a configuration
forwards it: its method is `#[doc(hidden)]`.

- **`Watched<T>`** is a listened object, alone in a field, in an `Option` or in a `Vec`. The field keeps no
  value of it: a `LiveValue` (ADR-0423 §3) is read by the paint it marks.
  It holds its subscription while the node is mounted, and an update keeps that of a source that stays.
  Values a node reads together are one source: a surface's fill, shadow and elevation implement `Source`
  as one value, equal when each paints alike, which listens once to each object they are read from.
  A source that panics as it is listened to keeps no other from its subscription, and the panic goes on
  once every source is listened to and what the update changed is marked. An update that panics before
  all is compared listens to what it brought, and marks a layout and the semantics.
- **`Tracked<V, T>`** is the value of an animation in a field, with the same subscription, and where the
  raster may draw the motion alone the track `T` of it (ADR-0439). A tick only marks. The value is read
  when its mark is drained: before the layout of a frame, once for all the ticks until then, and before
  the paint or the semantics for a tick inside it, whose marks for a phase already past wait for the next
  frame. It is also read when the animation is first listened to, and never as the field is made. So a
  rebuild that brings the same animation keeps the subscription and the value and runs none of its code,
  and a listener that a source kept after its subscription ended finds nothing changed. A value that is
  not usable (`Sampled::is_usable`) leaves the last one, of another animation too, while the `None` of an
  `Option` is a value to show; so does a read that
  panics, and the panic goes on. The read is user code inside the frame, as a layout or a paint is: it may
  not ask the pipeline. What a change marks is asked about a `Reading` before and one after, the value with
  the track drawn in its place: the same rule answers an update, a tick and a track that has settled. The
  track is left out once it has settled at the value the animation holds, and the same track stated again is
  not drawn again. A change that marks a layout is read by a drain before a layout alone, so that a body
  that runs twice in a pass reads one value and no phase draws a value over the layout made with another:
  a later drain of the frame leaves the value and its mark for the next frame. A frame driver counts an
  unread tick among the layouts left to do, so one raised inside a layout is served in its frame.
  A field of type `Tracked<InMotion<V>, T>` reads with the value whether a run holds the animation
  (ADR-0425 §2): the two are one reading, a change of either is a change, and a value that is not usable
  leaves the last one and still brings the motion read with it. What a field reads is its type (`ReadOff`),
  so a node that draws a run no differently asks for none of it.
- **`Stated<V, T>`** is a value the view states with the track of its motion, where it holds no animation
  the node could read: the colour and the decoration of an `AnimatedContainer`. It is judged by the same `Reading`, and the
  derive tells it of a settled track as it tells a `Tracked`. The view states both at once, so a track is
  left out by its time alone, with no value to compare: the rest of a colour's track is its value up to
  the rounding of its components. The same track stated again after that is not drawn again.
- **A part** is a field that is a configuration itself, `#[affects(part)]`: an update goes into it, and its
  fields say what they mark and what they listen to, for the node of the whole. One that may be absent
  stands in an `Option` and names what its arrival and its departure mark, `#[affects(part = semantics)]`.
  The hooks of the whole say what of a part they use. So the one node of a control (ADR-0322) holds the
  configurations of the wrappers it stands for, and restates none of their rules.
- **`Hooks<T>`** is a constant built from `NONE`. A hook that is not set costs no call: the table is a
  constant of the type.

| Hook | Holds, of today's methods |
|---|---|
| `line` | `compute_distance_to_actual_baseline`, `line_owner`: a function of the kind of line that answers `None`, `Child`, which is that of the first of several that has one, `Of(slot)`, that of one of them, `At(f64)` or `Highest`, of the children the box shows, which the live walk reads where it is asked and no layout does; by default the child's for `One` and `Through`, none for `Many`, and none without a child. A box of the kind `()` has no line, and does not compile with the hook |
| `kept_line` | the same two, for a box that knows its line only once it is laid out: read from what the layout kept, and for a question before one from what the run of that question leaves. A type with both hooks does not compile |
| `fills_without_child` | the size `perform_layout` and `compute_dry_layout` give a `Through` box without a child: the largest of its constraints, in place of the least |
| `answers` | none: the size for a room without running the body, or a refusal |
| `paint`, `skip_paint` | the same; `paint` stands in place of painting the child, which it paints itself, and answers `RenderObject::draws_itself` |
| `offstage` | none: the node paints and shows nothing, is not hit and leaves its descendants out of the semantics; its child is laid out as it would be shown, and the node takes the least room, whatever scroll correction the child asked for |
| `hit` | `hit_test`, `hit_test_children`, `hit_test_self`, `joins_hits_below`; `blocks_hit_slop` follows from it: the child is not asked and the node blocks. Without the hook a node is hit where its child is, and one of the kind `()` in its whole size |
| `hit_shape`, `hit_self`, `hit_child`, `hit_area` | the part of the box `hit_test` accepts; `hit_test_self` where the node is hit in a part of what its child is asked in; the part `hit_test_children` asks the child in; `hit_slop_area`. Of a box alone: a type with one of them does not compile in a sliver tree |
| `hit_over_child`, `hit_under_child` | `hit_test` of a box that draws over its child or under it: whether the node is hit there before the child is asked, and where the child is not, each with the cursor over the position. The two say all of where the node itself is hit, so a type with one has neither `hit` nor `hit_self`. Of a box alone |
| `asks_child_outside_size` | the child of a box is asked at a position outside its size, where the child is shown elsewhere, and the node itself is not hit there. Of a box alone too |
| `bounds_no_hits` | the child of a box is asked outside its size, where it lies: the node adds no bound, as if it were not there. In both trees |
| `targets` | the same: `RenderObject::targets` answers in one value what an entry of a hit path carries, the pointer, scroll, pan-zoom and smart zoom targets, the mouse region, the cursor and the metadata |
| `adds_regions`, `claims_presses`, `passes_presses` | `describe_input_regions`; `REPORTS_INPUT_REGIONS` holds for a type with the first |
| `effects` | `paint_effects`. The opacity and the filter are left out while the node has no child and no `paint`: over nothing, a filter or a blend mode changes the empty pixels up to the clip |
| `clip` | the clip of `paint_effects`, the part of the box `hit_test` accepts, and `describe_approximate_paint_clip`: one `PaintClip` cuts the picture, the hits and the semantics alike, and none of them at `Clip::None`, where it is still a layer; `None` is neither a cut nor a layer. A shape that holds nothing is not hit. In a sliver tree with `Through<Kept>` alone, in the coordinates the sliver paints in, where a hit position is read by the one `SliverFrame` that also reads the parts of a lazy sliver; `describe_semantics_clip` comes with the viewport |
| `clip_in_paint` | as `clip`, with the clip recorded in the node's own picture in place of a layer. The clip of a layer may change without a paint, so nothing is known of how far such a node reaches out of view; a clip in the picture bounds it (ADR-0490). A sliver paints nothing under a shape that holds nothing; a box paints there, so that a leader in it still leads |
| `clip_child` | `hit_test_children` and `describe_approximate_paint_clip` of a box whose own paint reaches past the clip of its child, a surface that casts a shadow: the `paint` hook, without which the type does not compile, opens the clip itself, and this one cuts the child's hits and what assistive technology is told of it, neither at `Clip::None`. Of the three clip hooks the last one holds. Of a box alone |
| `boundary` | `is_repaint_boundary`, `is_paint_anchor`: a constant, `Repaint` or `PaintAnchor` |
| `present` | `drawn_transform`, `apply_paint_transform`, `hit_test_transform`: one matrix over the place of the child, or `None` for a child shown nowhere. The picture, the coordinates and, unless it says otherwise, the hits follow it; a plain move has no layer. Of a box alone, whose kind of children knows the place, and without `paint`, `only_drawn` and `clip_in_paint` |
| `transform` | the same three, `own_move` and `skip_paint`: one `Pose` of the whole box, its own paint included. It holds the matrix the box rests under, the `TransformTrack` that draws the way there where there is one, in place of the matrix and never over it, and whether hits follow the picture. A plain move at rest has no layer unless the pose keeps one, any other matrix and every track one, inside the opacity and the filter of `effects`; a collapsed matrix is neither painted nor hit. A hit reads the track at the time it asks about, a query that names no time where it rests. A node that draws nothing itself and has no child has no such layer. The hooks of the hit test are asked before the matrix. Of a box alone, and without `present`, `clip`, `clip_in_paint`, `clip_child`, `popup`, `hit_area`, `semantics`, `semantics_regions`, `adds_regions`, `claims_presses` and `passes_presses`, whose answers are read where the box lies |
| `order` | none: a paint order other than the child order |
| `semantics`, `semantics_regions`, `excludes_semantics` | `describe_semantics_configuration`, `semantics_regions`, `excludes_semantics_subtree` |
| `visits` | `visits_child_for_semantics` |
| `only_drawn` | `visits_child_for_semantics` and the part of `hit_test` that passes a child over: a child in a slot is a part of the picture alone, painted, neither hit nor presented |
| `inspect` | `inspect_layout`, given `Shown`: what the hooks compute from the last layout |
| `stays_inside` | `HIT_TEST_STAYS_IN_SIZE` (ADR-0440) of a type that places its children; a `Through` box holds it unless it has `hit_area`, `bounds_no_hits` or `asks_child_outside_size` |
| `in_sequence` | the `hit_test` that calls `hit_test_children_in_sequence` (ADR-0440 §4): the axis along which the layout placed the children one after another, none over the next, or `None` |
| `in_runs` | the `hit_test` of a box of several runs (ADR-0440 §6): the axis of a run and the edges the children and the runs begin at, read of `Shown`, or `None` where the last layout did not place its children so |
| `holds_children` | `content_fit` that answers `HoldsChildren`: a child past an edge of the box had no room |
| `same_room` | `constraints_hold`: two rooms the node cannot tell apart |
| `identity` | `attach`, `detach`: the anchor (`SubtreeAnchor`) that names the node while it is mounted, and an update of the configuration that brings another moves the name |
| `reassemble` | `reassemble`: what a development reload clears in the memory |

The rest have no hook. `Arity`, `ParentData` and the sliver's
`calculate_*_offset` follow from the kind of children, the placements and `SliverConstraints`.

`present` gives the matrix and the opacity each child is seen through, and whether hits follow it. It
runs after a commit and when a field that affects `paint` or `layer` changed, without a layout, so a
tick of a flow moves its children and lays nothing out. `Mounted` compares the new record with the old
at the laid-out size: a layer that appears, goes or collapses is a mark for paint, any other move one
for the layer. Paint, hit test, semantics and coordinates read that one record. A track is dropped only
when it has settled where the sample stands.

Hooks that draw or measure read `Shown<'_, T> { node, size }` with `child_rect(slot)` and
`child_line(slot, kind)`, of a type with `#[keeps(G)]` `kept()`, and of a sliver with `Through<Kept>`
`laid()`: the committed run and nothing of a draft.

### §7. The walk runs it

The new form runs in today's layout walk, with today's marks and boundaries. What changes is the
question and the end of a layout.

1. **There is one question walk,** `answer(node, Room)`, in place of the intrinsic, dry-layout and
   dry-baseline walks. It returns a whole size. `Asked::line(kind)` is a second question of the same
   room, which runs the body with its overlays asked: a question about a size never pays for a line,
   and a node runs at most twice for one room.
2. **Answers are kept by room** in one box on the node, made at its first question. It keeps eight
   answers between passes and grows to 32 within one, so an answer computed in a pass is not computed
   again in it. A further question is answered and not kept, and a counter of
   `PipelineOwner::counters` says so.
3. **A mark clears the answers, and walks on past a boundary when the node was asked.** That is a bit
   of its own, set by every question whatever came of it: a refusal and an answer resting on a stand-in
   keep no answer, and the asker used them. A reassemble, a change of ratio and a change of fonts clear
   both, as they clear today's cache.
4. **A commit of a node that answers by the hook** runs the hook again for the rooms it was asked, and
   marks the asker of an answer that moved, as ADR-0433 §2 does for a line. It does so at most ten times
   for a node in one frame. After that the answer stands, a diagnostic names the node, and the mark
   waits for the next frame under point 10: these marks are served inside one layout, which ADR-0308
   does not count.
5. **An `Ok` commits:** the size is clamped into the room and checked, then the kept value, size, lines,
   placements and the draft are swapped in together. What they replace is dropped after the walk, with
   no borrow of the tree or the pipeline cell held, but for a kept value and a draft: one that a later run
   replaces, like the one of a question, is dropped inside the walk, as whatever else a body made and did
   not return.
6. **A recoverable error** (`RenderError::is_recoverable_layout_error`) ends the walk. Nothing on the
   stack commits, the marks stay and no frame is presented (ADR-0181). What committed before it stays,
   and so do its drafts: a clean node does not run again to write another.
7. **Any other error, or a panic,** poisons the node as today. Its last committed size stands in, its
   kept value, placements, memory and draft stay, and `Laid::is_sound` is false at it and above it. An answer
   that rests on a stand-in is not kept.
8. **Drafts are handed over once a frame, at the end of its last layout,** before paint. The
   layout pass ends in a value that holds the due drafts and no borrow, and only that value, once heard,
   opens the paint pass. `PipelineCell::run_frame` is the one public way through a frame:
   `PipelineOwner::run_frame` becomes private to the crate and its callers move. The owner is back in
   the cell around each call below, and the cell refuses a layout or a frame started from one.
   - Which drafts are due is decided before the first call: those of nodes that are attached, not marked,
     and placed by the last layout of every ancestor. A node placed and not painted, under an opacity of
     zero, is due too. The draft of a hidden or marked node waits on it. A node removed by a listener loses
     its draft. An update of a node whose draft waits marks it for layout, whatever field changed, so a
     draft never reaches a listener the configuration has replaced.
   - A listener edits no part of the render tree. The frame could not paint the edit without laying it out,
     so it ends in `RenderError::PaintBeforeLayout` and is tried again.
   - The proposal is decided. On `Again` the draft is dropped and the node runs in the next frame.
   - The memory is adopted. After a `remember` that changed it the node runs in the next frame.
   - The tells are heard. A panic in one does not undo the memory or silence the others.
   - A panic in either call is contained and reported with the node's id, and the first one is the
     frame's. In a proposal it counts as `Again`. It is no failure of the node's layout.
9. **A mark made while settling** for layout, by the walk or by a listener, waits in the inbox of the
   next frame and sets no flag before it. A mark for paint, layer or semantics is served by this frame,
   whose phases for it are still ahead.
10. **A node may ask itself to run eight frames in a row,** by `Again` or by `remember`. The count is
    its own, takes in the frames alone in which nothing else asked for a layout anywhere in the tree
    (what a `LayoutBuilder` or a lazy list builds to answer a layout of the frame is part of that
    layout, while a build that waited before it is something else),
    is reset by any other frame and by a run that asks for nothing, and does not poison
    the node. When it is spent the node stops asking and says so once, so a listener that always refuses
    does not keep the host awake.

### §8. The old form leaves by families

`Mounted<T>` and an old object are both `RenderObject<P>`, so each may be the child of the other from
the first day. The old queries and `answer` meet in one place:

| Asked | Of a node of the old form |
|---|---|
| a room without a content axis | `compute_dry_layout` |
| a content axis | the intrinsic size of that end, given the upper end of the other axis, or infinity where that is `Open` or `Content`; across it the dry layout at that size, or the size of the room where it leaves no choice, for a node that answers no dry layout |
| a line | `compute_dry_baseline`, or the live line after a commit |

An old parent's intrinsic query is a room tight across at its number, or open across at infinity, asking
the content along: the types that read the number read it as tight. A refusal reaches an old parent as
the zero it gets today, and an old node that answers zero by default is not a refusal. The clearing of
either cache counts for the mark that walks through both.

The families, each with its sliver twins and its users outside the catalog, move in this order:

| Family | With it |
|---|---|
| Through: opacity, pointer and semantics wrappers, tap regions, leaders and followers; with them the listeners | the `identity`, `targets` and `effects` hooks |
| One child: padding, alignment, limits, fitting, rotation, `AnimatedSize` | |
| Many children: flex, wrap, stack, table, grid, `Flow` | `present`, `order` |
| Delegates and builders: custom layouts, custom paint, `LayoutBuilder`, persistent headers | the public delegate traits, `PersistentHeaderRenderObject`, `flui-material`'s scaffold |
| Text: paragraph, edited text, icon, image | `Cached` |
| Slivers and viewports | `LazyMultiBoxRender`, the sparse children of `flui-view`, `ViewportOffset` |

- **A family moves whole** and its old methods go in the same change. New render objects are written in
  the new form from the change that brings it.
- **A family's change lists the sizes it moves.** The types below report another size to a question than
  the one they take, and report the size they take from the change that moves them. The other types of
  the 29 keep today's answer, by `fill`, by `within` or by a `match` on `Content`; any difference there
  is a defect of the new body.

  | Type | A question it answers wrong today |
  |---|---|
  | `Baseline` | reports 80 and takes 142 |
  | `FittedBox`, and `Align` with a factor | reports its child's size, for the fitted or scaled one |
  | `FirstThatFits` | reports 500 and takes 20 |
  | `Flex` and `Table` with a row on a baseline | reports 30 and takes 35 |
  | `Flex` with a loose child that takes less than its share | reports the height at the whole share |
  | `Table` with a `Fill` cell | counts the cell's content in the row, whose layout leaves it out |
  | `ConstrainedBox`, `Container` | asks its child across at the offered width, not at its own maximum |
  | `LimitedBox`, and `ConstrainedBox` with a highest | the same along both axes: its child's height at the offered width and its width at the offered height, not at the limits it lays it out in |
  | `IntrinsicWidth` with steps of the height | asks its child how high it is at the width it resolved, where its layout asks at the offered one |
  | `OverflowBox` | reports its child's size without the bounds it lays the child out in, and asks for it where it fills its room and the child decides nothing |
  | `Image` | reads a loose limit across as its width: 200 for 100 |
  | `Wrap` | asks a child for its height at a width the wrap does not have |

- **The last family removes** `RenderBox`, `RenderSliver`, their contexts, `query.rs`,
  `testing::check_predictions` and the first table of this section. Until then `docs/gaps.md` names the
  families left. The guides that teach the old form (`docs/extending.md`, `docs/architecture.md`,
  `docs/agents/render.md`, the crate's `ARCHITECTURE.md`) teach the new one from the change that brings it.

### Consequences

- Good, because the catalog loses the second and third copies of its size rules: about 3 300 lines of
  dry and intrinsic methods against 1 353 of layout.
- Good, because these stop compiling: a child laid out twice, a size read too early, a token kept, a
  content question read as an infinite width, a correction that leaves a box, a field whose change
  marks nothing.
- Good, because a repeated layout has no effect to undo, which is what a walk that leaves layouts out
  or reorders them needs.
- Good, because a text asked for its width and laid out shares one shaping.
- Bad, because two forms live side by side until the last family moved, and a question that crosses
  from the new to the old form costs an intrinsic query and a dry layout.
- Bad, because `&self` does not stop a write through a `Cell` or an `Rc` a configuration holds. A body
  that does so has an effect in a question. The derive refuses a field whose type names a cell, a kit
  law catches an answer that changes when asked twice, and the rest is a rule a reader holds.
- Bad, because a body that gives a wrong size for `Content(Least)` passes the compiler and the laws.
  Only a pinned row of its type holds it, and about 22 types branch on the question.
- Bad, because `remember_settled` is a promise. A body that breaks it shows a stale placement until
  its next mark.
- Bad, because a pointer event between a suspended walk and its resumption meets new sizes at old
  placements, as today.
- Neutral, because an author of a leaf meets about 9 names, of a padding 12, of a row 14 and of an
  animated size 17.
- Neutral, because a scroll of an edited text runs its layout body, with its lines from the cache.

### Confirmation

- **The compiler.** `crates/flui-rendering/tests/compile_fail/` holds one case for each wrong call: a
  child placed twice, laid out twice, asked after layout, measured before layout; an answer placed; a
  `Limit` used as a number; a field of the configuration or the memory assigned in a body; a token kept
  in the output or past its pass; the kinds `Lazy` and `Through<Kept>` in a box and `Repeated` in a
  sliver; a clip of a sliver that keeps no layout; a clip of the child without a paint; a correction
  leaving a box by `?`; a field without `#[affects]`; a paint pass from an unsettled layout. A
  child of the wrong protocol is a run-time error at its insertion, as today.
- **The laws,** public functions of `flui_rendering::testing` in place of `check_predictions`, so that
  the author of a package runs them over a tree and a set of rooms: a question and a layout of one room
  agree in size and lines; a box laid out in its content size fits; a question asked twice has one
  answer and leaves the next layout as it was; a node that used `remember_settled` answers the room it
  has the same from its adopted memory. `every_row_of_the_harness_obeys_the_laws` runs them over the
  catalog, and `RenderTester` and the widget `Tester` run the last at the end of each frame.
- **Content sizes.** `the_content_sizes_of_a_family_are_pinned`, one table for each family, taken from
  the old form before the family moves. An edited row is one of the types of §8.
- **A node's own limits.** `own_limits_hold_in_a_question_and_stay_with_their_node`, over random trees
  of limits, factors and paddings.
- **Settling,** through `run_frame`: `a_body_that_runs_twice_in_a_frame_is_heard_once`,
  `a_draft_outlives_a_suspended_frame`, `a_draft_of_a_hidden_node_waits_until_it_is_shown`,
  `a_listener_that_marks_another_node_does_not_cost_it_its_draft`, `a_refusal_leaves_the_others_untold`,
  `a_listener_that_always_refuses_stops_waking_the_host`,
  `a_panic_while_hearing_keeps_the_adopted_memory`, `a_question_leaves_no_draft`,
  `a_mark_made_while_settling_is_laid_out_in_the_next_frame`,
  `a_colour_changed_while_settling_is_painted_in_the_same_frame`,
  `a_waiting_draft_does_not_reach_a_replaced_listener`.
- **Corrections.** `a_correction_outlives_a_failed_a_suspended_and_a_refused_frame`,
  `a_jump_overwrites_a_correction`, `a_header_offered_the_same_scroll_twice_steps_once`.
- **Failure.** `a_failed_body_keeps_what_it_showed`,
  `a_boundary_that_refused_a_question_marks_its_asker_when_it_can_answer`,
  `an_answer_that_never_settles_ends_its_frame`.
- **Cost.** `a_question_chain_asks_each_node_at_most_thirty_two_times`; a `const` assertion that `Room`
  is 32 bytes; the perf scenarios of the dashboard and the notes app, whose counts of frames, layouts
  and allocations a family's change does not raise.

## Pros and cons of the options

### 1. One method for each question, held together by a test

- Good, because nothing moves, and a type with an odd question writes just that method.
- Bad, because the copies drift where nobody looks. Flutter has this shape: dry and real layout of
  `OverflowBox` differed (flutter/flutter@b34b017b4), four intrinsic methods lacked the guard their
  layout had (flutter/flutter@b2d157623), and its comparison is off by default
  (`packages/flutter/lib/src/rendering/box.dart:2762`). FLUI's own check found 29 types.
- Bad, because a layout with `&mut self` keeps its effects.

### 2. A measurement, then a placement

Masonry (`masonry_core/src/core/widget.rs:140`: `measure` for one axis, `layout` for a given size) and
SwiftUI's `Layout` (`sizeThatFits`, `placeSubviews`) have this shape.

- Good, because a placement cannot decide a size.
- Good, because an alignment that ticks could run the placement alone.
- Bad, because a row needs in its placement what it computed in its measurement: the shares, the runs,
  the lines. Either both functions compute them, or one leaves a plan the other has to trust.
- Bad, because the plan is a fourth kind of state, with its own rules for a failed or repeated run.

### 3. One body with a mode

Taffy has this shape (`RunMode`), and so did Yoga's measure pass.

- Good, because the size rule is one text.
- Bad, because the body reads the mode. Taffy's `ComputeSize` and `PerformLayout` gave a flex container
  two sizes until a shared resolver (DioxusLabs/taffy@6d53ad8f15), and Yoga read a baseline from
  positions only its layout pass wrote (facebook/yoga@6fff7953c5).
- Bad, because "commit nothing in a measurement" is a rule the author keeps.

### 4. One body over a room that says what it asks

Blink is the nearest: one algorithm on the stack for each layout, children as handles without a size,
placement only by handing a result to the builder
(`third_party/blink/renderer/core/layout/layout_algorithm.h:47`, `box_fragment_builder.h:378`), with a
second method for content sizes. Masonry's `LenReq`
(`masonry_core/src/layout/len_req.rs:10`) is the nearest to `Limit`.

- Good, because it adds to them what an owned language allows: the token is consumed, and the question
  is the room.
- Good, because its rules hold together in a model: the state of §4, the drafts of §5 and the settling
  of §7, over a walk that also leaves layouts out, compared with a tree laid out from nothing after
  each of 3 million frames of random edits, suspensions, refusals and failures, differ in none, and
  differ once a rule is taken out. `Stack`, `Wrap`, `Table`, `Flow` and the edited text were written
  against the surface and compile.
- Good, because the rule for a node's own limits came from a count: of 4 million answers over random
  trees 283 508 were wrong with the limits left out, 9 972 with them handed on to the child, none as §2
  has it.
- Bad, because the surface has more types than a trait with one method.
- Bad, because a body can still branch on `Content` wrongly.

## More information

- **What the walk does with it later.** The body records every answer it reads by the way it reads it,
  so a walk can keep those answers and prove in the order they were asked that a body need not run. It
  is not decided here. Counted on today's code, the layouts repeated for an equal result are 44 to 95 %
  of the bodies of a small frame and about 0.1 ms of its time. It takes a record of its own once a
  measured scene pays for it, and a resize of 3 000 rows is no slower with it.
- **Exponential questions** are why §7 keeps the answers of a pass: Yoga measured a leaf 7 161 times
  ten containers deep before its memo (facebook/yoga@3b372324f2), and Taffy grew its slots for the same
  reason (`CHANGELOG.md:932`, `:1286`, `:1304`). In the model above one node was asked at most 13 times
  in chains up to 80 deep.
- **A query with effects** is why a question keeps nothing: in Compose a query after a measurement
  replaced the drawn layout (androidx/androidx@cb03d5e773), and one that marked its asker never
  finished (androidx/androidx@c0cf035bd4).
- **To revisit:** a render object that cannot be written with the kinds of §3, or a second type whose
  content size no `match` on `Limit` gives.
