# ADR-0405: An element's view-independent code is compiled once

- **Status:** Proposed (2026-11-27)
- **Date:** 2026-11-27
- **Revised:** 2026-12-29 — a build, a creation and an unmount hand the author's hooks to one shared body through a vtable, where each view type kept its own copy of the steps between the hooks
- **Related:** [ADR-0245](ADR-0245-a-view-handed-back-unchanged-is-not-built-again.md) (an element
  holds the `Rc<V>` its view came in), [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md)
  (the panic containment the moved halves keep), [ADR-0303](ADR-0303-a-rule-takes-the-first-rung-that-states-it-and-an-xtask-gate-is-the-last.md)
  (where a rule is held)
- **Sources:** `flutter/flutter@3.50.1`, `packages/flutter/lib/src/widgets/framework.dart`:
  `abstract class Element` (line 3575), its `Widget get widget` (3671), `ComponentElement`
  (5793), `StatelessElement.build`, `(widget as StatelessWidget).build(this)` (5907),
  `StatefulElement.build`, `state.build(this)` (5949), `RenderObjectElement` (6635)

## Context and problem statement

Every element is one `Element<V, A, B>` (`crates/flui-view/src/element/unified.rs`), generic over
its view type. Rust compiles a generic function once for each type it is called with, so each view
type an application uses gets its own copy of every element method, and of every helper those
methods call that names `V`. What bears on it:

| Fact | Evidence |
|---|---|
| The generated counter links 33 element types. Their code (every symbol that names `Element<…>`: its trait methods and drop glue) takes 210,225 bytes of machine code, 6,370 bytes per type: `build_into_views` 117,934, `update` 35,381, `mount` 22,491, `unmount` 11,036 | `nm -S` of the counter as the CI `size` job builds it (the template's release profile, `flui/release-max-level-info`), unstripped, at `641799f6a` |
| Most of that copy does not depend on the view: the dirty check and its trace, building the `BuildContext`, recording a caught panic and substituting the `ErrorView`, inserting and adopting the render object, the `BoxedView` unwrap of an update. Of those bodies only `view.build(ctx)`, `create_render_object`, `update_render_object`, the downcast to `V` and `should_skip_rebuild` name `V`; the rest needs `TypeId::of::<V>()` at most, as a value | `behavior.rs`, `behavior_commons.rs`, `render_custody.rs`, `dispatch.rs` |
| `CoreState` already took the cold lifecycle transitions (`mount`, `activate`, `set_pipeline_owner`) out of the generic core for this reason; the build, update and render-custody helpers still took `&ElementCore<V, A>` and were inlined into each copy | `crates/flui-view/src/element/generic.rs` |
| Per view type is where a FLUI application grows faster than a Flutter one: the Material counter links 135 element types and the notes example 166 | the size audit (counter, Material counter, notes), 2026-11-23 |
| Flutter's `Element` is one class tree that is not parameterized by the widget. A `StatelessElement` reads its widget through `Element.widget` and calls `(widget as StatelessWidget).build(this)`: the only per-widget code is the widget's own `build` | Sources |

How much of an element is compiled once per view type?

## Decision drivers

- An application's binary grows with the code its views write, not with a copy of the framework
  per view type.
- The authoring API does not change: `StatelessView`, `StatefulView`, `RenderView` and their
  hooks keep their signatures, and an author writes no new code.
- The frame path keeps its cost: no downcast to the view or its state is added where a build or an
  update runs per frame, and an indirect call only where the instructions counted by the perf
  scenarios stay within their 3% tolerance.
- Panic containment (ADR-0287) and every lifecycle record keep their order and their attribution
  to the element's view type.

## Considered options

1. Keep the element generic and inlined (today).
2. Keep `Element<V, A, B>` generic and give every view-independent half its own function, compiled
   once, over `CoreState` and the view's `TypeId`.
3. One non-generic element, as Flutter has: the view held as `Rc<dyn View>`, the behavior as a
   trait object, each hook downcasting to its view type.

## Decision

Chosen option: 2, because it removes the framework's copy per view type, the cause, with no change
to how views are written and no downcast on the frame path. Option 3 goes further only by
the part that names `V`, which is the view's own code in both shapes.

### §1. A helper that does not name `V` takes `CoreState`

The element's view-independent state is `CoreState` (`element/generic.rs`), reached as
`ElementCore::state`. A helper whose body needs nothing of `V` but its `TypeId` takes `&CoreState`
and the `TypeId` as a value, not `&ElementCore<V, A>`. A generic function keeps only the
expressions that name `V` (the call of the author's hook, the downcast, the comparison) and hands
the rest to such a helper.

### §2. The steps between the author's hooks are one body

A build, a creation, an update and an unmount each run several steps around what the author wrote:
the context, the containment, the published values, the record of a panic. Those steps are one
function that takes the author's hooks as a trait object, so a view type adds its hooks and a
vtable. The trait object borrows the view and the state from the element for the call, so it
allocates nothing and needs no downcast:

| Shared body | Takes the hooks as |
|---|---|
| `build_stateless`, `build_stateful` (`element/component_build.rs`) | `BuildHooks` (`provide`, `build`), `StateHooks` (`start`, `apply_view`) |
| `start_state`, `armed_state_hook`, `publish_provided`, `build_or_recover_begun` | one `dyn FnMut` |
| `create_boxed`, once per render protocol; `push_any`, `unmount_any` (`render_custody.rs`) | one `dyn` closure over the view and the render object |

`contained_state_hook` stays generic: most states leave `deactivate` and `dispose` empty, and the
optimizer then removes the whole call.

### §3. A body that runs after user code failed is its own function

The half that runs after a caught hook and the render custody's insertion and removal are
functions marked `#[inline(never)]`: a function the release profile's optimizer inlines into each
caller is copied again, so the attribute is what keeps it once. A half that runs only when a hook
panicked is also `#[cold]`, and its caller tests `FirstPanic::is_held` before the call, so a build
that does not panic makes no call:

| Function | Runs |
|---|---|
| `recover_build`, `start_failed`, `armed_hook_failed`, `record_contained_hook`, `provide_failed`, `stage_hook_panic` | only after a hook panicked (`#[cold]`) |
| `create_boxed`, `insert`, `take_parent_data`, `unmount_any`, `remove_render_object_from_tree` | once per creation and unmount |

The shape, as `render_custody::push` has it:

```rust
// Generic: the author's hook, and the types as values.
push_any(
    render_id,
    core.state(),
    owner,
    TypeId::of::<V>(),
    TypeId::of::<R>(),
    &mut |ctx, render_object| update(ctx, render_object.downcast_mut().expect("…")),
);

// Compiled once: the contained call of the hook, then its failure half.
if caught.is_held() {
    // #[inline(never)] #[cold]
    stage_hook_panic(core, owner, view_type, LifecycleHook::Update, …, &caught);
    caught.resume();
}
```

`insert` and `create_boxed` are generic over the render protocol alone, so each is compiled once per protocol. The
helpers on the build and update path that run for every element built (`should_build_with_trace`,
`finish_child_views`, `make_build_ctx`, `should_build_render`, `finish_render_build`,
`context`, `unwrap_boxed` and the dispatch's traces) take `CoreState` too
(§1) and carry no attribute: forced out of line they cost about 0.3% of the instructions of
`filter_3000_keyed_rows` for 12 KB of the counter's code, so the optimizer decides.

`FirstPanic`'s `Drop` is `#[inline]`, so the empty collector a hook that did not panic leaves is
dropped by one test in its caller rather than by a call.

### §4. What stays generic

The call of the author's hook, the `BoxedView` the build returns, the downcast of an update and
`should_skip_rebuild` stay in the generic function. That is the code Flutter also has per widget:
its `build`.

### Consequences

- Good, because taking `CoreState` alone brought the counter's element code from 210,225 to 178,801
  bytes, and the shared bodies of §2 bring everything under `flui_view::element::` from 178,390 to
  140,656 bytes (21%, 30 element types), and `.text` from 18,526,262 to 18,493,670. A view type
  saves about 1.2 KB, so an application with 135 element types (the Material counter) would save
  about 160 KB; that is an estimate, not a build.
- Good, because no author-facing signature changes, and a build or an update makes the same calls
  in the same order. A build no longer takes a second handle on the shared view.
- Neutral, because the frame path's cost is nearly unchanged: with the shared bodies of §2 the
  `flui-widgets` perf scenarios' instructions (callgrind, local) move between -0.13% and +0.23%,
  and by +0.53% in `filter_3000_keyed_rows`, which mounts and unmounts 1,500 rows. Allocations
  are the same.
- Neutral, because what remains per type is the view's own hooks and `update`'s downcast and
  comparison; option 3 could not remove them.

### Confirmation

- The CI `size` job holds `counter_element_bytes` in `perf/size.toml`: the bytes of every
  symbol under `flui_view::element::` in the counter, the methods compiled once per view type and
  the helpers compiled once. A helper that names `V` again counts once per view type whether the
  optimizer inlines it or not, and moves the line past its 2% tolerance on `main`. The counter's
  total bytes hold the rest.
- A reader of "Before a merge" checks, from AGENTS.md "Rules a reader holds", that a new helper
  in `element/` that does not name `V` takes `CoreState`, that the steps around a hook stand in a
  shared body, and that a body after a caught hook is `#[inline(never)]` and `#[cold]`.
- `flui-view`'s suite holds the behavior: build recovery, lifecycle records and render custody
  are unchanged by it.

## Pros and cons of the options

### 1. Keep the element generic and inlined

- Good, because nothing changes.
- Bad, because each view type copies about 6 KB of framework code, so an application's binary
  grows with the number of its view types faster than with its own code.

### 2. View-independent halves compiled once

- Good, because it removes the copy without changing the authoring API or the element's shape.
- Good, because each step is local: a helper at a time, measured.
- Bad, because the split between a generic function and its once-compiled half is a convention
  the compiler does not check; a new helper can take `&ElementCore<V, A>` again.

### 3. One non-generic element

- Good, because it matches Flutter's shape, where the element is one class tree.
- Bad, because each hook downcasts its view and its state through `dyn Any` on every build and
  update, which the generic element does not.
- Bad, because the behaviors become trait objects held beside the element, one more allocation
  per element, against ADR-0245's shared view.
- Bad, because what it removes beyond option 2 is the view's own code, which it keeps per type
  behind a vtable.
