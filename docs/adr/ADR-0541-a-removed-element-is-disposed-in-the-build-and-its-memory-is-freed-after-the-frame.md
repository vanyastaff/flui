# ADR-0541: A removed element is disposed in the build that drops it, and its memory is freed after the frame

- **Status:** Implemented (2026-12-28)
- **Date:** 2026-12-25
- **Related:** [ADR-0040](ADR-0040-tree-observation-seam.md) §4 (an un-keyed removal unmounts inline and is
  observed there, which this record keeps);
  [ADR-0050](ADR-0050-global-key-identity-and-frame-reservations.md) §3 (the sweep of what no `GlobalKey`
  retook);
  [ADR-0281](ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md) §3 (every withdrawn
  value is destroyed, each destructor under containment);
  [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md) (no borrow is held while user code
  runs); [ADR-0343](ADR-0343-the-owner-promises-turn-deadlines-and-the-window-states-user-placement.md) §1 (the
  turn deadline the portions run at); [ADR-0507](ADR-0507-a-runtime-without-frames-is-served-by-the-owners-turn.md)
  §1 (a runtime with frames is left to its frames, which this record keeps for everything it serves)
- **Revised:** 2026-12-28: §3 hands the portions out through the turn deadline every loop already serves (ADR-0343
  §1) in place of a position of their own in each loop, and the budget is a setting of the runtime.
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
portion of 1.2 ms. It dropped the state before the hooks, which §1 does not. Both runs put option 3 at about
two thirds of today's time.

A change of the whole page gains much less. Medians of 15 to 21 interleaved runs of the switch's frame at 3 000
orders (`perf_dashboard_messages_open_over_3000_orders` and `perf_dashboard_overview_returns_with_3000_orders`),
before the scene is handed over:

| Option | Overview to messages | Messages to overview |
|---|---|---|
| Today | 171.9 ms, of which removal 66.4 | 131.5 ms, of which removal 24.5 |
| 2. In portions of 100 rows | 136.1 ms | 110.4 ms |
| 3. In portions of 1 500 nodes | 157.9 ms | 130.5 ms |

Option 3 takes 30 ms out of the removal on the way there and 14 ms of it come back elsewhere in the frame:
today the page that is built is given the memory the old one has just freed, and with the freeing postponed it
is given new pages.

## Decision

Chosen option: 3, because it takes about a third off the frame and changes nothing an author is likely to
time a program by, the capture of a view apart (§2).

### §1 What happens in the build that drops the element

Everything an application can observe, children before parents, in today's order: the element's inherited and
signal reads are released; it unmounts (`ViewState::dispose`, `did_unmount_render_object`); its unmount hooks
run; `ElementUnmounted` is emitted; its slot is freed with the generation advanced, so no ID resolves to it.
Then its `State` is dropped, with the values it published for its descendants. The render objects of a
subtree are detached and leave the render tree together, when the element of the topmost one unmounts.

That drop is a step of its own, `ElementBase::drop_state`, because Rust authors release through `Drop` as well
as through `dispose`. It stays after the hooks: a state holds the `UnmountHook` tokens that keep its hooks
registered.

### §2 What waits

What is left are values nothing can reach: the element with its shared view, and the render object. Each
tree's owner keeps its own, in a queue of one type:

```rust
// flui-foundation
pub struct Retired<T> { /* values in the order they left */ }

impl<T> Retired<T> {
    pub fn push(&mut self, value: T);
    pub fn append(&mut self, values: &mut Vec<T>);
    pub fn mark(&self) -> RetiredMark;
    /// Puts the values added since `late` before every other of the pass, and ends the pass (§5).
    pub fn end_pass(&mut self, late: RetiredMark);
    /// Hands out the newest, for the caller to destroy.
    pub fn take_newest(&mut self) -> Option<T>;
    pub fn len(&self) -> usize;
}
```

`BuildOwner` holds a `RetiredStack<ElementNode>` and `PipelineCell` a `RetiredStack<RemovedNode>`. `ElementTree::remove`
and `remove_finalized` answer whether the element left, and no longer hand its node to the caller.

The newest goes first, so a parent is freed before its children. A view written inline owns its children's
views, and an element shares its own: freed first, the parent only lets go of views the child elements still
hold, and each is destroyed with its own element. Freed last, it would destroy the whole tree of views in one
destructor that no budget can interrupt.

A view and a render object may own values of the application: a captured `Rc`, a painter. These drop up to
some turns later than today, a parent's before its children's. A release that has to be on time belongs in the
state, in `detach` (where render objects already close their subscriptions, `RenderCustomPaint` among them) or
in `did_unmount_render_object`, and the documentation of `View` and `RenderObject` says so.

### §3 When it is freed

Freeing is an operation of its own, which every host's loop hands out:

```rust
// flui-runtime
pub enum FreeBudget { Time(Duration), Values(NonZeroUsize) }
pub enum Freed { All, Waiting }

impl UiRuntime {
    pub fn set_free_budget(&self, budget: FreeBudget);
    pub fn free_retired(&mut self) -> FreeingProgress;
    pub fn has_retired(&self) -> bool;
}
impl OwnerHost { pub fn runtimes_to_free(&self) -> Result<Vec<UiRuntimeId>, DispatchError>; }
// RuntimeOperation::FreeRetired
```

- **Trigger.** Each operation that can remove an element frees a portion at its end: a pump whatever its
  outcome (painted, idle, failed or deferred) and a turn without a frame. After a painted frame, that
  is after the scene is handed to the sink. This first portion runs inside the turn, before the turn reads its
  deadlines and answers who waits for it to settle, so a frame that a destructor asks for counts in both. Values
  that still wait keep no runtime unsettled: a destructor of a later portion that asks for a frame wakes the
  runtime as any other request does.
- **More to free.** A pump that leaves values asks for a turn of the owner that carries no frame
  (`RuntimeHostServices::with_owner_turn`). Every such turn delivers `RuntimeOperation::FreeRetired` to each
  runtime `runtimes_to_free` names, and plans the turn after it: while values wait, the turn deadline of the loop
  (ADR-0343 §1) is one instant right after the last portion, which stands however often the loop asks. An answer
  of "now" would never be due for a loop that reads its clock before it asks, as those of Android and the modal
  loops of Win32 do. A turn that finds another operation under way (the code of a runtime runs the loop, in a
  modal loop of the system) or work carried over frees nothing and plans the next one 16 ms later, whether or not
  it sees values waiting: a portion queued there would run ahead of the input behind it, and what a runtime in use
  holds is not known until its code returns.
  So the loop of each backend orders the portions by the rule it already has for that deadline: Win32 asks
  for it once the message queue is empty, X11, Wayland and Android before they wait and serve it after the events
  they read, AppKit, UIKit and the web through a timer, which runs behind the input that waits. The operation
  calls `free_retired` and nothing else: it requests no redraw, sets no `needs_redraw` and does not reach
  `FrameWait` or `withhold_frames`, so jobs, tasks and timers of a visible window still wait for its frames
  (ADR-0507 §1).
- **Order.** A portion takes from the element queue until it is empty, then from the render objects.
- **Budget.** 2 ms for each operation unless a host sets another, read from the monotonic clock of the
  process every 64 values and not from the runtime's clock, which a test may hold still.
- **Bound.** An operation that ends with more than 65 536 values waiting in a tree frees down to that number
  whatever the budget. An application that removes faster than it frees slows down instead of growing.
- **Text.** The portion that empties a pipeline's queue trims its text context: the trim after layout ran
  while the hidden rows still held their paragraphs.

A value is taken out of its owner and destroyed with no borrow of either tree held, before the next is taken.

`flui_testing`'s `HeadlessHost` and `flui_app::testing`'s `HeadlessRun` set a budget of everything, so a pump
frees all of it. A test sees no value waiting, and a scenario's heap counts stay those of the whole removal. A test
of the portions sets the budget and takes them one at a time.

The close of a presentation, the drop of its owners and a memory-pressure notice free everything that waits.

### §4 A panic

- A panic of `dispose`, of a hook or of a render object's `detach` is recorded in the build. A panic of a destructor of
  the `State` or of a value it published goes on out of the removal once the subtree has left, the first of
  several, and each of them drops under `FirstPanic::retire`.
- A late destructor runs under `FirstPanic::retire`, one value at a time. The rest of the portion is destroyed,
  and the first panic of a presentation is reported at once as a contained
  `FrameFailureKind::DestructorPanic`, with the type of the view or the kind of the render object, which every
  `FrameFailureDetail` policy tells; the others are logged by that name. It does not join the build's recovered
  panics, which the next frame discards. It fails no frame and stops no reconcile. For a view this is a change:
  today its panic goes on out of the removal. A render object's is recorded against its element today.
- Under test the report is kept, and the host's next pump, or the tester's next verb or end, raises it unless the test takes it
  (`take_destructor_panics`), as a paint panic is (ADR-0478 §5).
- At a close the first panic, that of the detach among them, goes on once every value is destroyed.

### §5 Global keys

An element under a `GlobalKey` still waits in the inactive queue for the rest of its frame, since it can be
retaken. What the sweep of ADR-0050 §3 unmounts is disposed there and joins the queue of §2 as one group,
placed as if it had left before anything the same frame's build retired. The parent whose view declared the
key then stays the newer of the two and is still freed first. A value in that queue has no ID and no key, so
nothing can retake it.

### Consequences

- Good, because the click's frame at 3 000 rows goes from over a 60 Hz period to about two thirds of its
  time, and what follows is portions of 2 ms.
- Good, because the destructor of a view or a render object runs with neither tree borrowed, where a removal
  runs it inside the build today.
- Bad, because the frame still grows with the rows it hides: about 8.5 of the 14 ms stay in the build. A
  long table should be lazy, and then it removes about a screen of rows.
- Bad, because the drop of a value a view captured is no longer in the frame of its removal. The change
  that builds this lists every `Drop` in the workspace reachable from a view or a render object, and moves
  to §1 each that releases something another part of the program can see.
- Good, because no loop gains a position: the portions use the turn deadline that every backend serves already.
- Bad, because the memory of removed rows is held for some turns more, and a page that replaces another cannot
  reuse it: a page switch gains 8 % one way and nothing the other.
- Bad, because one value whose own destructor is long (a painter holding a large buffer) still runs whole.
- Neutral, because ADR-0040, ADR-0050 and ADR-0507 stand as written.

### Confirmation

The change that builds this writes these tests through the public API:

- a filtered row's `dispose`, `ElementUnmounted` and its state's `Drop` come in that order before the frame's
  paint, and its view's `Drop` after it; a hook whose token the state holds still runs;
- on a visible window, with a budget of one value, a removal of several takes several freeing turns, and none
  asks for a frame;
- while a turn of the owner leaves values, the turn deadline of the loop is one instant after it, the same at every
  question, and none once they are freed; a turn in the middle of another operation plans one a pace later;
- a removal in a frame that paints nothing, and one by a detach, are freed too;
- one inline subtree with a `GlobalKey` in its middle is freed with no value destroying more
  than its own;
- a destructor that panics in a portion leaves the others destroyed, is reported once, and the next frame
  is shown;
- a window closed with values waiting destroys them before its owners are gone;
- an operation never ends with more than the bound waiting;
- a late destructor that schedules a build, writes a signal or reads the pipeline finds no borrow held.

That the input which waits comes before a portion is the order of each native loop, which no test of its own
holds: X11, Wayland and Android serve the deadline after the events they read, Win32 on an empty queue, and
AppKit, UIKit and the web through a timer.

The last of the list is held by its test, not by a type: a taken value can still be destroyed inside a borrow. That nothing is
freed before the scene is handed over is held by `a_removed_view_is_destroyed_after_the_scene_is_handed_over`.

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
