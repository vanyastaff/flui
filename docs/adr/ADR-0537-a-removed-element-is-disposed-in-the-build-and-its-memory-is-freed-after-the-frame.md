# ADR-0537: A removed element is disposed in the build that drops it, and its memory is freed after the frame

- **Status:** Proposed (2026-12-25)
- **Date:** 2026-12-25
- **Related:** [ADR-0040](ADR-0040-tree-observation-seam.md) §4 (an un-keyed removal unmounts inline and is
  observed there, which this record keeps);
  [ADR-0050](ADR-0050-global-key-identity-and-frame-reservations.md) §3 (the sweep of what no `GlobalKey`
  retook);
  [ADR-0281](ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md) §3 (every withdrawn
  value is destroyed, each destructor under containment);
  [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md) (no borrow is held while user code
  runs); [ADR-0507](ADR-0507-a-runtime-without-frames-is-served-by-the-owners-turn.md)
  (a turn of the owner that carries no frame)
- **Sources:** `flutter/flutter@3.50.4`, `v8/v8@f9ea745002cc` (Oilpan), `defer-drop` 1.3.0

## Context and problem statement

A filter that hides 724 of 3 000 rows of the dashboard's table takes 16 607 elements out of the tree. The
table is not lazy, so each hidden row has its elements, render objects and shaped text. The frame of that
click is the only one of the interaction that grows with the rows: the next one takes 0.5 ms.

| Orders | CPU time of the click's frame | of which removal |
|---|---|---|
| 300 | 2.2 ms | 1.1 ms |
| 1 000 | 6.3 ms | 4.3 ms |
| 3 000 | 17.9 ms | 13.6 ms |

(`perf_dashboard_filter_hides_a_status_at_*_orders`, release, headless, medians of 15 runs on a shared
2.1 GHz Xeon. No GPU work and no platform presentation is in these numbers.)

No single step is hot. The passes over a removed subtree before its unmount take 2 of the 14 ms. In a
sampled profile of the frame the allocator's `free` and its consolidation are about a quarter, and
destructors of views, render objects and paragraph layouts are spread over the rest. The render nodes of a
row already leave their tree in one step (`PipelineCell::with_teardown`).

Which part of a removal has to happen before the frame is shown?

## Decision drivers

- The click's frame at 3 000 rows fits a 60 Hz period with room for the GPU's share of it.
- An application author sees no change in when `dispose` runs, and a guard held in a state (a
  `Subscription`, a ticker) ends when its row goes, not some frames later.
- The work does not come back as a long stall after the frame, where it delays the next input.
- No removed value outlives its owner, and no queue grows without a bound.
- A test that pumps a frame and reads what is left needs no new step.

## Considered options

1. Make the removal itself cheaper: one pass over the subtree.
2. Postpone the whole unmount until after the frame, as Flutter does, in portions.
3. Dispose in the build, free the memory after the frame, in portions.
4. Free the memory on another thread.
5. Allocate a row's nodes from an arena that is released whole.

Prototypes of 1 to 3 in one binary, at 3 000 orders:

| Option | Before the scene is handed over | Afterwards | Longest portion |
|---|---|---|---|
| Today | 18.9 ms | none | |
| 1. One pass | 19.4 ms | none | |
| 2. Whole unmount later, at once | 8.7 ms | 15.6 ms | 15.6 ms |
| 2. In portions of 100 rows | 8.7 ms | 15.0 ms | 2.2 ms |
| 3. Memory later, at once | 12.5 ms | 6.5 ms | 6.5 ms |

(Medians of 15 interleaved runs.) The prototype of option 3 in that run also dropped states late. The shape
decided below, with the state dropped at once and portions of up to 1 500 nodes from each tree, was run
later on a noisier machine: 25.1 ms today against 15.9 ms (the fastest runs: 21.3 and 13.3), with a longest
portion of 1.2 ms. Both runs put option 3 at about two thirds of today's time.

## Decision

Chosen option: 3, because it removes about a third of the frame without changing anything an author can
time a program by.

### §1 What happens in the build that drops the element

Everything an application can observe, in today's order, children before parents:
`did_unmount_render_object`, `ViewState::dispose`, the unmount hooks, the release of inherited and signal
reads, the drop of the `State` value, and `ElementUnmounted`. The render object is detached and leaves the
render tree, and both slots are freed with their generations advanced, so no ID resolves to a removed node.

The state is dropped here because Rust authors release through `Drop` as well as through `dispose`.

### §2 What waits

What is left are values nothing can reach: the element with its shared view, and the render object. Each
tree's owner keeps its own, in a queue of one type:

```rust
// flui-foundation
pub struct Retired<T> { /* values in the order they left */ }

impl<T> Retired<T> {
    /// Keeps `value`. Over `Self::LIMIT` values the oldest comes back for the caller to destroy now.
    #[must_use]
    pub fn push(&mut self, value: T) -> Option<T>;
    /// Takes up to `count` of the oldest, for the caller to destroy with no borrow of the owner held.
    pub fn take(&mut self, count: NonZeroUsize) -> impl Iterator<Item = T>;
    pub fn is_empty(&self) -> bool;
}
```

`BuildOwner` holds a `Retired<ElementNode>` and `PipelineCell` a `Retired<RemovedNode>`. `LIMIT` is 65 536
values. A removal past it pays for the excess at once, so an application that removes faster than it frees
slows down instead of growing.

A view and a render object may own values of the application: a captured `Rc`, a painter. These drop up to
a few turns later than today. A release that has to be on time belongs in the state, in `detach` (where
render objects already close their subscriptions, `RenderCustomPaint` among them) or in
`did_unmount_render_object`, and the documentation of `View` and `RenderObject` says so.

### §3 When it is freed

`UiRuntime` frees after a frame's scene is handed to the sink, for at most 2 ms, reading the clock every 64
values. While something is left it asks its host for a turn of the owner, the wake a posted job uses. It
marks no frame demand, so an idle window stays idle on screen. A frame that comes first is served first, and
frees its own portion at its end. The budget is a constant of the runtime, the same for every host.

`flui_testing`'s `HeadlessHost::pump` gives the turns it is asked for before it returns, on the same path. A
test sees no value waiting, and a scenario's heap counts stay those of the whole removal.

These free everything that waits:

- The close of a presentation and the drop of its owners, before the owners' other fields go.
- A memory-pressure notice of the host.

### §4 A panic

- `dispose`, a hook and the drop of the state panic in the build and are recorded as they are today.
- A late destructor runs under `FirstPanic::retire`, one value at a time. The rest of the portion is
  destroyed, and the first panic is recorded against the presentation with the type of the view or render
  object that raised it. It fails no frame, since the frame it belonged to was shown.
- At a close the first panic goes on once every value is destroyed.

### §5 Global keys

An element under a `GlobalKey` still waits in the inactive queue for the rest of its frame, since it can be
retaken. What the sweep of ADR-0050 §3 unmounts is disposed there and joins the queue of §2. A value in
that queue has no ID and no key, so nothing can retake it.

### Consequences

- Good, because the click's frame at 3 000 rows goes from over a 60 Hz period to about two thirds of its
  time, and its tail is portions of 2 ms.
- Good, because a late destructor runs with neither tree borrowed, where a removal runs it inside the
  build today.
- Bad, because the frame still grows with the rows it hides: about 8.5 of the 14 ms stay in the build. A
  long table should be lazy, and then it removes about a screen of rows.
- Bad, because the drop of a value a view captured is no longer in the frame of its removal. The change
  that builds this lists every `Drop` in the workspace reachable from a view or a render object, and moves
  to §1 each that releases something another part of the program can see.
- Bad, because the memory of removed rows is held for some turns more, up to `LIMIT` values in each tree.
- Neutral, because ADR-0040 and ADR-0050 stand as written.

### Confirmation

The change that builds this writes these tests through the public API:

- a filtered row's `dispose`, its state's `Drop` and its `ElementUnmounted` come before the frame's paint,
  and its view's `Drop` after it;
- a host that gives turns of the owner and no frames frees everything, and asks for no frame;
- a destructor that panics in a portion leaves the others destroyed, is reported once, and the next frame
  is shown;
- a window closed with values waiting destroys them before its owners are gone;
- a removal past `LIMIT` never holds more than `LIMIT`;
- a destructor that schedules a build, writes a signal or removes another element finds no borrow held.

`Retired::take` hands values out by move, so an owner cannot destroy one while it is borrowed (compiler).
The `dashboard_click_filter_*` scenarios hold the count of nodes freed before the scene is handed over: 0.

## Pros and cons of the options

### 1. One pass over the subtree

- Good, because it would reduce the work, not move it.
- Bad, because it does not: gathering the render nodes in the same walk was no faster. The elements are
  read from memory once either way, and the time is in the destructors.

### 2. Postpone the whole unmount

Flutter deactivates in the build and unmounts in `BuildOwner.finalizeTree`, called after layout and paint
(`flutter/flutter@3.50.4 packages/flutter/lib/src/widgets/framework.dart:3357`,
`packages/flutter/lib/src/widgets/binding.dart:1592`). It does all of it in that frame, with no portions.
React has run `useEffect` cleanups after the screen updates since 17.0.0
([changelog](https://github.com/facebook/react/blob/main/CHANGELOG.md)).

- Good, because it takes the most out of the frame: 8.7 ms against 12.5.
- Bad, because a hidden row lives on for several frames in portions: its timers fire, its subscriptions
  deliver, its focus node and pointer regions stay registered, and each of these needs a rule for a row
  that is gone from the screen but not disposed.
- Bad, because `dispose` runs at a time that depends on how many other rows were removed.
- Bad, because the prototype did about 5 ms more work in total, to detach and deactivate first.

### 3. Dispose in the build, free later (chosen)

Oilpan, the collector of Chromium's DOM objects, splits a dead object the same way: pre-finalizers run at
once, and destructors run incrementally, on the thread that allocated the object, after the program goes on.
Its documentation names the hazard this record answers with §1, a destructor relied on to unregister its
object (`v8/v8@f9ea745002cc include/cppgc/README.md:101`).

- Good, because `dispose`, state and observation keep their time and order.
- Good, because ownership proves the late part unreachable: the queue holds the only owner of each node.
- Bad, because it moves less than option 2.

### 4. Another thread

`defer-drop` sends values to one background thread through an unbounded channel
([docs](https://docs.rs/defer-drop/1.3.0)).

- Good, because the owner's thread would pay almost nothing.
- Bad, because views and render objects are not `Send`: they hold `Rc`, and their destructors are the
  application's code written for the owner's thread (ADR-0323). There is nothing to send.

### 5. An arena for each row

- Good, because it could remove the allocator's quarter of the time.
- Bad, because destructors still have to run, a rebuilt child outlives or predeceases its row's arena, and
  `Rc` and `Box` in an arena need `allocator_api`, which is unstable.

## More information

The prototype is on the branch `claude/project-thread-elz35p-unmount-after-frame-wip` at `b6681b4db`,
switched by the environment variables `WIP_DEFER`, `WIP_LATER` and `WIP_CHUNK`. It is measurement code and is
not to be merged.

Revisit option 2 if a table that cannot be lazy misses its frame with this built.
