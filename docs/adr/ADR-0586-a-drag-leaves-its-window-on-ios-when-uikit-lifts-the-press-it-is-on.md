# ADR-0586: A drag leaves its window on iOS when UIKit lifts the press it is on

- **Status:** Implemented (2026-12-31)
- **Date:** 2026-12-29
- **Supersedes:** [ADR-0211](ADR-0211-unified-drag-and-drop.md) what decisions 2, 9 and 11 say of iOS: that a
  session is decided at its start
- **Related:** [ADR-0208](ADR-0208-gesture-ownership-table-and-composition.md) §3 (a hold hands
  its press over past the slop, to which §3 adds the lift),
  [ADR-0312](ADR-0312-drag-and-drop-owns-the-transfer-transport-and-the-clipboard-stays-plain-text.md) §4 (who
  tells a source how its drop went), [ADR-0213](ADR-0213-input-capabilities.md) (`outgoing_drag`)

## Context and problem statement

UIKit offers no call that starts a drag. A `UIDragInteraction` recognises the gesture itself and asks its
delegate for the items (`dragInteraction:itemsForBeginningSession:`): about a finger after a lift delay whose
length is not documented and which iOS 27 lets an application lengthen, about a pointer once it crosses UIKit's
own threshold. An empty answer leaves the press to the view.

FLUI recognises the same press by its own clock and slop. A `Draggable` triggered by a long press starts its
session when its hold ends; under a context menu it starts once the finger moves after the menu opened; an
immediate one starts past the hit slop. Either recogniser may be first, by an amount no document states. How
does a FLUI drag become a UIKit session whichever comes first?

## Decision drivers

- **Both orders work.** The result does not depend on which of two clocks is shorter.
- **UIKit is answered in the call**, on the main thread, and "not now" is an answer.
- **A press is taken only for a drag that leaves.** A tap, a scroll, a menu and a drag that stays in its window
  go on as if UIKit had not asked.
- **A drag UIKit does not lift still runs in its window**: one a test or an agent injects, and one whose finger
  moved before UIKit asked.
- **The application writes one `Draggable`** for every platform.
- **No lift, no cost** on the frame path or for a move of a finger.

## Considered options

1. The host asks the window about the press, and the answer is the request of the OS session.
2. The lift is an input event, and a session it starts reaches `PlatformDragSource::start` before the dispatch
   returns.
3. The session is decided at its start, and the host keeps the request until UIKit asks.
4. The platform's lift replaces the clock of a long press.
5. The render tree publishes the areas of its draggables and their items with each frame.

## Decision

Chosen option: 1, because it alone makes a refusal a value: a question that cannot be answered now is `None`,
and no request is left behind for a delegate that has already returned.

### §1 The question

```rust
// flui-platform
trait WindowHandler {
    /// The platform's own gesture for dragging completed on `press`. The request of the drag that leaves with
    /// it, or `None`, which leaves the press as it was.
    fn lift(&self, press: PressId) -> Option<OsDragRequest>;
}

enum OsDragStart {
    OnLeavingWindow,
    /// When the platform asks for the drag of a press it lifts (`WindowHandler::lift`), and at no other time.
    AtLift,
    /// As the drag starts, with its representations made then: the Web's `dragstart`.
    AtStart,
}

enum DragMoment { Start, LeavesWindow, Lift }
```

`IOS_DRAG_START` is `AtLift`. `AtStart` loses `eager_data`, which only the iOS value set to `false`. A window of an
`AtLift` platform answers a `PlatformDragSource::start` with `DragError::Unsupported`: its sessions leave by the
question alone.

The answer is `None` when the window cannot run it now: inside another callback of the owner, while the window's
pointer input is held back, and after a panic. The question is never queued.

### §2 Who answers

The runtime first delivers the motion of the press that is still waiting for a frame, so a scroll that has
already won is heard. The contact record of the press, which knows its `PressId`, then names one of:

1. **The session that already runs on the press**, in its window.
2. **The drag that succeeds a hold on it**, whether the hold waits, or won and still has the contact.
3. **An immediate drag** in a contest not yet resolved, with no member waiting on a long-press deadline. Where one
   waits, a menu's or a plain long press, the finger at rest is the hold's in either order of the clocks. A long
   press says so as it joins the contest.

The answer has two steps, and the first changes nothing.

- **Prepare.** The member offers its lift: it makes the items, validates them, plans the session by the rule every
  platform shares (`plan_os_session(AtLift, DragMoment::Lift, …)`) and builds the terms. No plan, a refusal, or a
  panic of the item provider is `None`, with the press as it was.
- **Commit.** A hold that waits is ended, the drag takes the contact with no move, and the session starts from what
  was prepared, in the system phase. A panic of the application here (a menu that opens, `on_drag_started`) is
  reported and cancels the session: the answer is `None` and the press is spent, as when a drag's own start panics.

### §3 From the lift to the end

A lift is not yet a drag: the finger may come up without a move.

```rust
impl OsDragRequest {
    /// Where the item is in its window, for a platform that lifts a picture of it.
    pub fn bounds(&self) -> Option<Rect>;
}

struct OsDragParts {
    /// The platform began to carry a lifted item. Called at most once, before `on_end`.
    on_begin: Option<OsDragBeginHook>,
    // …
}

trait DragObserver {
    /// The platform draws the drag from here on.
    fn lifted(&self) {}
    /// The platform carries the item away from where it was.
    fn left(&self) {}
    // moved, escalation_refused, ended
}
```

- `lifted` removes the feedback of the window. A session refused by a host that starts it (`OnLeavingWindow`)
  gets its feedback back on `escalation_refused`.
- `left` closes the menu whose hold the drag succeeded by a lift: that hand-off gives the drag the menu's
  dismissal. The menu stays open for a finger that comes up in place. A hand-off by a move closes the menu at once,
  on every platform.
- `on_end` ends the session. A lift that goes nowhere ends it as cancelled, as a hold let go at rest does.

A session a host starts by `PlatformDragSource::start` has no `on_begin` and its source hears no `left`: that
item left its place as the drag began.

### §4 The iOS host

- The view gets a `UIDragInteraction`, enabled on every device: UIKit's default depends on the device. `ios()`
  states `outgoing_drag`.
- UIKit names no touch, only a place. The press asked about is the open one nearest to it within the hit slop; none
  and two equally near answer with no items.
- One record per `UIDragSession` owns the hooks of its request. `sessionWillBegin:` begins it. Until then the lift
  animation returning to its start, the finger of its press coming up, or UIKit asking for the items of a session
  ends it. Once begun, only `session:didEndWithOperation:` ends it,
  since an iPad carries several drags at once. The window or its scene going ends every record; a
  target of the application that took the drop reads on, and its conclusion is the end. Each hook is called
  at most once.
- A drop that a window of the application accepted is told by the session's `localContext`, and its conclusion alone is
  what the source hears: `didEndWithOperation:` may come before the target has its data. For another application the
  source hears the operation of `didEndWithOperation:`, a move as a copy: UIKit says so before the target has the
  data, and a source deletes the original of a move (ADR-0312 §4). A drag that permits a move alone
  therefore ends cancelled there. A drop over a window of the application that no
  target took is told as cancelled, whatever the operation is.
- The picture is a snapshot of the window's view within `bounds`, taken in the call and
  so before any frame draws the drag. It shows what covers the item then: an open menu, or the stand-in of a drag that
  already ran. A picture of the item alone waits for the engine to draw a subtree apart, and the request's `DragImage`,
  which nothing makes yet, for the same step (`docs/gaps.md`).

### Consequences

- Good, because a finger, a pointer and a drag from under a menu leave the window by one rule.
- Good, because a platform whose system owns the drag gesture needs only this question.
- Bad, because a finger that moves after FLUI's hold and before UIKit's lift drags in its window only.
- Bad, because an immediate drag that shares a press with a menu or a long press never leaves its window by a
  finger at rest: a long-press
  trigger is what shares a press with a hold.
- Neutral, because a recording holds input and not the question: a replay shows the contact end where the live run
  lifted it, as it does for every OS session.

What Apple's documentation does not say, and a device has to show: whether UIKit takes the touch away at the lift
or at the begin; that a lift that never begins always returns its animation; whether it asks for a second session
while another lift of the window rests; and that a snapshot of a Metal-backed view shows its content. If the
animation did not return, the finger's release ends the lift, and where UIKit had taken the touch, the next
question or the window's end does. A second question ends a lift that rests.

### Confirmation

- `plan_os_session`: a row for each start and moment, and in the backend conformance table the plans of the `uikit`
  profile: none at the start or on leaving, all at the lift, identity alone for a sibling window. The at-start fault
  row runs on the `web` profile.
- Runtime contracts (`tests/contracts/drag_drop.rs`): the request is returned by the call; the answer inside a
  callback and with input held back is `None` and leaves no pending session.
- `flui-interaction` (`tests/drag_sessions.rs`): a panic of the source as the drag is lifted, and one of the start
  the arena makes, end the drag cancelled and reach the host.
- `Draggable` tests through `Tester`, which gains a verb for the lift: before and after the hold ends, after a motion
  that waits for a frame, an immediate
  drag at rest, the same beside a plain long press, a press a scroll won, a drag that stays in its window, items that
  panic or that nothing can serialize (the tap is still heard), a menu before and after it opened, both
  followed by a begin and by an end without one.
- `flui-native` on Linux: the choice of the press, and the records of lifts over every order of their signals, two
  sessions at once and a conclusion after `didEndWithOperation:` among them.
- Drags from an iPad into Files and Notes, by finger and by pointer, are runs of
  [platform parity](../platform-parity.md).

## Pros and cons of the options

### 1. The host asks the window

- Good, because the answer is a returned value, for one press, in one call.
- Good, because the plan comes before the arena changes.
- Bad, because the window handler gains a method, and the arena a way to end a hold early.

### 2. The lift is an input event

- Good, because it is recorded and routed as input is.
- Bad, because the answer comes back through what the source remembers of being asked. An event that was queued, or
  whose handler panicked, looks the same as no drag and leaves a request for a delegate that has returned.
- Bad, because the recording format and the agent protocol take a new version, and a recording carries no press id.

### 3. The host keeps the request

- Good, because no seam is added.
- Bad, because a session handed to the host has left its window: if UIKit never asks, the drag is lost, and if UIKit
  asks first there is no request.

### 4. The platform's clock is the hold

- Good, because one clock remains.
- Bad, because a press UIKit does not see, from a test or an agent, never becomes a drag, and a pointer's threshold
  stays a second one.

### 5. Published areas

- Good, because the delegate answers with no call into the runtime.
- Bad, because items are made for drags that never start, on the frame path, and the areas are a second copy of the
  hit test that does not know who won the press.

## More information

- Apple: [`UIDragInteraction`](https://developer.apple.com/documentation/uikit/uidraginteraction),
  [`liftBehavior`](https://developer.apple.com/documentation/uikit/uidraginteraction/liftbehavior-swift.property),
  [`allowsPointerDragBeforeLiftDelay`](https://developer.apple.com/documentation/uikit/uidraginteraction/allowspointerdragbeforeliftdelay)
  (true by default on iOS),
  [`UIDragInteractionDelegate`](https://developer.apple.com/documentation/uikit/uidraginteractiondelegate).
