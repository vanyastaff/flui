# ADR-0494: An element's first build creates its render object, configured in full

- **Status:** Accepted (2026-12-23)
- **Date:** 2026-12-23
- **Revised:** 2026-12-23: a failed creation withdraws the targets it registered, and a panic of the
  host's wake is the host's
- **Supersedes:** [ADR-0322](ADR-0322-a-control-mounts-one-element-for-its-behaviours.md) §4 only
  (that the render object of a stateful render view is created and adopted at mount, by a
  `create_render_object` that is not lent the state, that the first build runs
  `update_render_object`, which hands out the repaint handle, and that `did_unmount_render_object`
  runs for an element whose state never initialized)
- **Related:** [ADR-0043](ADR-0043-presentation-bundled-trees-and-realm-globalkey-scope.md) §2 (how
  long a `GlobalKey` is claimed); [ADR-0046](ADR-0046-render-update-impact-contract.md) (what a later
  update reports); [ADR-0048](ADR-0048-frame-transaction-boundary.md) §2 (the seams that contain a
  hook); [ADR-0052](ADR-0052-lazy-sliver-child-identity-and-recovery.md) (the containment of a lazy
  item); [ADR-0053](ADR-0053-one-lazy-child-lifecycle-for-multi-box-slivers.md) (when a list counts an unknown source);
  [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md) (the containment of a
  hook); [ADR-0406](ADR-0406-a-failure-names-its-layer-every-seam-of-a-frame-has-a-record-and-a-retained-result-is-held-to-its-recomputation.md)
  §3 (`Tester::recompute`)
- **Sources:** `flutter/flutter@3.50.1` `packages/flutter/lib/src/widgets/framework.dart`;
  [`xilem_core` 0.5.0, `View`](https://docs.rs/xilem_core/0.5.0/xilem_core/trait.View.html);
  Jetpack Compose runtime,
  [`Updater`](https://developer.android.com/reference/kotlin/androidx/compose/runtime/Updater)
  and [`ComposeNode`](https://developer.android.com/reference/kotlin/androidx/compose/runtime/ComposeNode.composable)

## Context and problem statement

A render element met its render object twice. Its mount called `create_render_object` with a context
that holds no tree, so a value read from an ancestor (`Directionality`, `MediaQuery`) came back as a
stand-in. Its first build, in the same frame, called `update_render_object` with the tree and pushed
the whole configuration again. Every render object was therefore configured twice and every paragraph
got its span twice; a view whose `create_render_object` left a field out worked all the same, so
nothing said which of the two hooks owned what.

The mount also had to know where the new render object goes. Each element kept a copy of its render
parent and of its slot under a lazy sliver, set before its mount and refreshed on every relocation, for
the one moment that read them.

When is the render object of an element created, and what does its creator owe?

## Decision drivers

- A page switch builds thousands of elements in one frame: a render object is configured once.
- A value read from an ancestor is the ancestor's, never a stand-in.
- One owner for the place of an element: the element tree.
- A panic of either hook gives the element's place to the error view.
- The author of a view writes the two hooks, and each has one job.

## Considered options

1. Create at mount without the tree and configure in the first build (what the code did).
2. Create at mount with the tree borrowed, as Flutter does.
3. Create in the first build.
4. One hook that both creates and updates, given `Option<&mut RenderObject>`.
5. A factory of a bare object and one list of properties, run at its insertion and again for each
   property that changed, as Jetpack Compose does (`ComposeNode(factory, update)`, `Updater::set`).

## Decision

Chosen option: 3, because the first build is where the tree is already lent, inherited reads are
already recorded and hook panics are already contained, so the creation needs no second copy of any of
them.

`RenderView` keeps its two hooks, and their contract is a partition:

```rust
/// Called once, in the element's first build. `ctx` resolves and records inherited reads.
/// Answers an object that needs nothing more: no update follows.
fn create_render_object(&self, ctx: &RenderObjectContext<'_>) -> Self::RenderObject;

/// Called in a later build, and never in the first.
fn update_render_object(&self, ctx: &RenderObjectContext<'_>, object: &mut Self::RenderObject)
    -> RenderUpdateImpact;
```

A `StatefulRenderView` creates its object in the first build too, after `create_state` and
`init_state`, by the same partition: `create_render_object(&self, state, ctx)` reads the state as it
reads the view, and the state's `update_render_object` runs from the second build on. A state that
fails to initialize leaves the element without a render object.

`LayoutBuilder`, `SliverLayoutBuilder`, the lazy slivers and the persistent headers hand their first
build the same creation and register what the layout service finds them by right after it. A lazy
sliver pushes its view in every later build, as any render element does. The other three build their
child themselves, whenever layout asks, and push a new view when their parent hands them one rather
than in those builds.

The place comes from the tree when it is needed: `ElementTree::render_place` walks from the element to
the nearest one above it that owns a render object, and names, where that one is a lazy host, the
host's direct child it came through; the host answers that child's position (ADR-0453 §4). An element
keeps no copy. The walk is as long as the run of composite elements
between two render elements, and a parent is built before its child, so the answer exists.

A panic of `create_render_object` or of the object's `attach` is staged like a panic of
`update_render_object`: `build_scope` replaces the element with the error view and records one
`RecoveredPanic` with `LifecycleHook::Mount`. The record is made once the error view stands in the
place and the host has been woken for it. A panic of that wake is held until then and goes on
afterwards, so it hides no failure. A `GlobalKey` the element had taken from a live element of another
type goes back to it, as the registration of the key remembers the holders it displaced.

Neither leaves an object in the render tree, so `did_unmount_render_object` has nothing to run on. The
framework withdraws what `create_render_object` registered in the interaction lane instead: a target's
id is minted in order, so the targets of a failed creation are the ones of this presentation newer than
the mark taken before it. No view guards its own registrations.

The wake of the host that the insertion sends is the host's, and the parent data is an ancestor's. A
panic of either is not the view's failure: the object stands in the tree, the insertion answers its id
and the panic of the wake side by side, and the panic goes on with nothing recorded against the view.
The object leaves the render tree through `did_unmount_render_object`, as an unmounted element's does,
so what its creation registered is released, and the element waits and creates another in its next
build.

An application's error view stands inside a component of the framework, `FailureSubstitute`, and that
is how a failure below it is known: whenever one happens, as the error view mounts, in its build, in
the item builder of a lazy list it holds or in a later drain, the whole substitute leaves the tree, its
place stays empty, the panic goes on, and the parent waits to mount the child it declares there again.
No list records which elements are error views. The one function that makes an error view asks for a
`NoErrorViewAbove`, which the tree answers for a place, so no seam can nest them.

### Consequences

- Good, because a render object is configured once, with resolved values.
- Good, because an element has no render parent, sliver slot or parent id to keep in step with the
  tree: a relocation writes only the element's own slot, and that of a lazy child writes no element.
- Good, because a creation that leaves a field out shows at once instead of being repaired by a push
  nobody wrote for it.
- Bad, because a view that leaned on that repair is now wrong: `RawImage`, the floating header and the
  persistent header left out what their first update set.
- Bad, because an element owns no render object between its mount and its first build. Both happen in
  one `build_scope`, and nothing runs between them for a child of a first build; a test that mounts an
  element by hand has to build it before it reads its render object.
- Neutral, because the walk replaces a stored value: one or two hops for each creation.

### Confirmation

- One hook a build, with inherited data resolved:
  `a_render_object_is_configured_once_with_its_inherited_data` (flui-widgets).
- Its cost: the allocation counts of `perf/baseline/dashboard_page_*.toml`.
- What a creation left out: `Tester::recompute` compares a page just created with the same page after
  every view was built again, which runs every update. The gallery's
  `every_page_opens_at_its_route_and_settles` asks it of every page as it opens. It sees what a render
  object reports through `Inspect`; a property no field reports, or a view no page opens with, is held
  by that view's own test, as the floating header's snap is
  (`a_floating_header_snaps_open_when_a_scroll_ends_past_half`).
- The place: `a_render_child_built_under_a_renderless_owner_carrying_parent_is_refused`, which reaches
  the debug assertion that a render element below another element finds a render object above it.
- The containment: `lazy_render_create_panic_substitutes_at_its_logical_index`,
  `a_failed_first_build_emits_the_child_and_then_its_substitute`,
  `an_error_view_that_fails_too_leaves_its_place_to_the_child`,
  `lazy_error_view_that_fails_too_leaves_its_index_to_the_item`,
  `a_list_inside_an_error_view_that_fails_takes_the_error_view_out` and
  `a_wake_that_panics_does_not_hide_what_the_error_view_stands_for`; without its parent data,
  `a_render_object_without_its_parent_data_is_created_again`.
- The targets of a creation that failed, and of one whose wake did: `a_creation_that_fails_leaves_no_target`;
  every kind of target the lane holds: `a_mark_withdraws_what_its_owner_registered_since`
  (flui-interaction).

## Pros and cons of the options

### 1. Create at mount, configure in the first build

- Good, because the render object exists as soon as the element does.
- Bad, because every property is set twice, the first time with stand-ins for inherited values.
- Bad, because each element mirrors its place, and a relocation refreshes the mirror down a subtree.

### 2. Create at mount with the tree borrowed

- Good, because it is Flutter's order: `RenderObjectElement.mount` calls `createRenderObject(this)`
  and attaches, with no update after it (`framework.dart:6807-6827`).
- Bad, because the element enters the tree in the call that would need the tree shared, so the insert
  would take the element out again as a build does, with a second buffer for the reads it records.
- Bad, because the state of a stateful render element does not exist at mount.

### 3. Create in the first build

- Good, because one place lends the tree, records reads and contains panics.
- Good, because it is the shape newer Rust frameworks chose: `View::build` answers the finished element
  and `rebuild` takes the previous view (`xilem_core` 0.5.0).
- Bad, because a mounted element that was never built has no render object.

### 4. One hook for both

- Good, because nothing can be left out of the creation.
- Bad, because every view writes a branch on `None`, and a creation pays the comparisons of an update.

### 5. A bare object and one list of properties

- Good, because nothing can be left out of the creation, and a property is written once in the source.
- Good, because it is proven at scale: `Updater::set` runs at insertion and for each changed value.
- Bad, because a property is configured twice wherever the constructor needs it, and most render
  objects have no bare state: a paragraph is created from its span, an image from its fit, a sliver
  from its delegate. Compose keeps the case apart as `Updater::update`, which does not run at insertion
  "when initial value set […] in the constructor callback already has the correct value": the same
  partition as option 3, chosen property by property, where a wrong choice is a stale property again.
- Neutral, because option 3 leaves the form open to a view: `create_render_object` may build a bare
  object and call the update on it, as `InteractiveNode` does.

## More information

Revisit if a view needs its render object before its first build, or if `RenderUpdateImpact` grows a
form that lets the compiler derive both hooks from one description of the properties.
