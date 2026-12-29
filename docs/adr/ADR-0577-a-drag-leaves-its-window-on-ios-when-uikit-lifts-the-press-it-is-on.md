# ADR-0577: A drag leaves its window on iOS when UIKit lifts the press it is on

- **Status:** Proposed
- **Date:** 2026-12-29
- **Supersedes:** the iOS sentences of [ADR-0211](ADR-0211-unified-drag-and-drop.md) §11 (an iOS session is
  decided at the start and never escalates)
- **Related:** [ADR-0208](ADR-0208-gesture-ownership-table-and-composition.md) §3 (a hold and its successor),
  [ADR-0312](ADR-0312-drag-and-drop-owns-the-transfer-transport-and-the-clipboard-stays-plain-text.md) §4
- **Sources:** Apple, [`UIDragInteraction`](https://developer.apple.com/documentation/uikit/uidraginteraction),
  [`liftBehavior`](https://developer.apple.com/documentation/uikit/uidraginteraction/liftbehavior-swift.property),
  [`allowsPointerDragBeforeLiftDelay`](https://developer.apple.com/documentation/uikit/uidraginteraction/allowspointerdragbeforeliftdelay),
  [`UIDragInteractionDelegate`](https://developer.apple.com/documentation/uikit/uidraginteractiondelegate);
  Flutter, [`LongPressDraggable.delay`](https://api.flutter.dev/flutter/widgets/LongPressDraggable/delay.html)

## Context and problem statement

UIKit offers no call that starts a drag. A `UIDragInteraction` on the view recognises the gesture itself and
asks its delegate for the items (`dragInteraction:itemsForBeginningSession:`): a finger is asked about after a
lift delay whose length the documentation does not state and which iOS 27 lets an application lengthen
(`liftBehavior`), a pointer once it crosses UIKit's movement threshold (`allowsPointerDragBeforeLiftDelay`).
An empty answer leaves the press to the view.

FLUI recognises the same press by its own clock and slop. A `Draggable` with `DragTrigger::LongPress` starts its
session when its hold ends; under a context menu it starts once the finger moves after the menu opened; an
immediate one starts past the hit slop. Either recogniser may be first, and by an amount no document states.
How does a FLUI drag become a UIKit session whichever comes first?

## Decision drivers

- **Both orders work.** The result does not depend on which of two clocks is shorter.
- **UIKit is answered in the call**, on the main thread.
- **A press that drags nothing is untouched**: it scrolls, selects and opens a menu as before.
- **A drag UIKit does not lift still runs in its window**: one injected by a test or an agent, and one whose
  finger moved before UIKit asked.
- **The application writes one `Draggable`** for every platform.
- **No lift, no cost.** A frame and a move of a finger do no work for the drag of another application.

## Considered options

1. The lift is an input event of the press, and the moment a drag may leave its window.
2. The session is decided at its start, and the host keeps the request until UIKit asks.
3. The platform's lift replaces the clock of a long press.
4. The render tree publishes the areas of its draggables and their items with each frame.
5. The host asks the runtime what a point would drag, by a hit test of its own.

## Decision

Chosen option: 1, because it alone needs no agreement between the two recognisers: the drag already running
answers the lift, and where none runs the arena of the press starts one.

### §1 The lift

```rust
// flui-platform
enum PlatformInput {
    /// The platform's own drag gesture completed on this press. A drag that leaves its window in answer
    /// reaches `PlatformDragSource::start` before the dispatch returns.
    DragLift(PressId),
    // …
}

enum OsDragStart {
    /// When the platform lifts the press the drag is on (`PlatformInput::DragLift`), and at no other time.
    AtLift,
    // OnLeavingWindow, AtStart { eager_data } as before
}

enum DragMoment { Start, LeavesWindow, Lift }
```

`IOS_DRAG_START` becomes `AtLift`, and `AtStart` is the Web's alone.

### §2 The answer

The runtime answers a lift in this order:

1. A session of that press that runs in its window is planned for `DragMoment::Lift`, by the rule every
   platform shares (`plan_os_session`).
2. Otherwise the arena of the press hears the lift. A long press that is still waiting ends its hold, and the
   drag that succeeds a hold takes the contact with no move; an immediate drag that is still a member claims it.
   The session that starts is then planned as in 1. An arena won by another member, and one with no drag, ignore
   the lift.

A planned session is entered as the outermost callback ends, which is before the dispatch returns. The iOS
source takes a request only while the delegate asks and only for the press asked about; outside that it answers
`DragError::Unsupported`, and the session stays in its window. The delegate returns the items of the request it
got, or none: UIKit then leaves the press alone and the drag goes on in the window.

### §3 A lift that goes nowhere

A finger may come up after the lift without a move. The session then ends as cancelled, as the in-window drag of
a hold let go at rest does. A context menu the hold opened stays open: it closes when the drag begins.

The host tells the two apart, since UIKit takes the touch away in both. Once a lift was answered with items it
keeps back the end of that touch. `dragInteraction:sessionWillBegin:` delivers a `Cancel`; the lift animation
returning to its start delivers an `Up`. A menu closes on the `Cancel` of a contact it handed over, and stays on
its `Up`.

## Consequences

- Good, because a drag by a finger, by a pointer and from under a menu leave the window by one rule.
- Good, because a platform whose system owns the drag gesture needs only this event.
- Bad, because a finger that moves after FLUI's hold and before UIKit's lift drags in the window only.
- Bad, because the recorded input gains a kind, which takes a new version of the recording format.

## Pros and cons of the options

### 1. The lift is the moment a drag may leave

- Good, because each order of the two recognisers ends in the same session.
- Good, because the arena keeps the one answer to what a press does.
- Bad, because the arena gains a way to complete a hold early.

### 2. The host keeps the request

- Good, because no event is added.
- Bad, because a session handed to the host has left its window: if UIKit never asks, the drag is lost, and if
  UIKit asks first there is no request.

### 3. The platform's clock is the hold

- Good, because one clock remains.
- Bad, because a press UIKit does not see, from a test or an agent, never becomes a drag, and a pointer's
  threshold stays a second one.

### 4. Published areas

- Good, because the delegate answers with no call into the runtime.
- Bad, because items are made for drags that never start, on the frame path, and the areas are a second copy of
  the hit test.

### 5. A question about a point

- Good, because it is small.
- Bad, because the answer does not know who won the press: a list being scrolled would lift its row, and a drag
  already running would be started twice.

## Confirmation

- `plan_os_session`: a row for each start and moment.
- `Draggable` tests through `Tester`: a lift before the hold ends, a lift after it, a lift of an immediate drag
  before its slop, a lift on a press a scroll won, and a lift under a menu followed by an `Up` and by a `Cancel`.
- A row of the backend conformance table for `AtLift`: a lift on a draggable reaches the drag source before the
  dispatch returns, a lift elsewhere reaches nothing, and a drag that never lifts stays in its window.
- Drags from an iPad into Files and Notes, by finger and by pointer, are device runs of #3458.
