# ADR-0577: The lift UIKit recognises starts the drag the held press is on

- **Status:** Proposed
- **Date:** 2026-12-29
- **Related:** [ADR-0211](ADR-0211-unified-drag-and-drop.md) §11 (an iOS session starts at
  lift and never escalates), [ADR-0208](ADR-0208-gesture-ownership-table-and-composition.md) (a long press and the drag after
  it), [ADR-0312](ADR-0312-drag-and-drop-owns-the-transfer-transport-and-the-clipboard-stays-plain-text.md)
- **Sources:** Apple, "Making a view into a drag source",
  <https://developer.apple.com/documentation/uikit/making-a-view-into-a-drag-source>; Apple,
  `UIDragInteractionDelegate`, <https://developer.apple.com/documentation/uikit/uidraginteractiondelegate>

## Context and problem statement

UIKit offers no call that starts a drag. A `UIDragInteraction` on the view recognises its own gesture, a
press held for a time UIKit does not state, and asks its delegate for the items
(`dragInteraction:itemsForBeginningSession:`). An empty answer leaves the touch to the view; any other lifts
the item, and the drag begins once the finger moves. FLUI decides on a drag the other way round: the arena
holds the press, and a `Draggable` starts its session when the finger moves after the hold. When UIKit asks,
no session exists. How does the delegate learn what the held press would drag?

## Decision drivers

- **UIKit is answered in the call**, on the main thread.
- **A press that drags nothing is untouched**: it scrolls, selects and opens a menu as before.
- **The application writes one `Draggable`** for every platform.
- **One source of truth.** What a press would drag is decided by the arena that owns the press.
- **No lift, no cost.** A frame and a move of a finger do no work for the drag of another application.

## Considered options

1. A session waits for the question, as on the Web: `dragstart` takes the session the runtime started on
   the press.
2. The host tells the runtime of the lift as an input event of the held press, and the arena answers it by
   starting the drag.
3. The render tree publishes the areas of its draggables and their items with each frame.
4. The delegate always lifts an item, and cancels where nothing drags.

## Decision

Chosen option: 2, because it alone asks the owner of the press at the moment UIKit does.

### §1 The lift

```rust
// flui-platform
enum PlatformInput {
    /// The platform's gesture for picking up what the press is on is complete. A drag that starts in answer
    /// reaches `PlatformDragSource::start` before the dispatch returns.
    DragLift(PressId),
    // …
}
```

The iOS host delivers it from `itemsForBeginningSession:`. The runtime hands it to the arena of the press. A
`Draggable` triggered by a long press takes it as the end of its hold and as the move that begins its drag; an
arena another member won, and one with no such drag, ignore it.

### §2 The answer

The session starts as every session of an at-start platform does (ADR-0211 §11), and the runtime enters it as
the outermost callback ends, which is before the dispatch returns. `PlatformDragSource::start` of the iOS
host takes a request only while the delegate asks and only for the press it asks about. Outside that it answers
`DragError::Unsupported`, so a drag that begins by a move stays in its window. The delegate returns the items
of the request, or none.

A drag that reaches only its window makes no request, and one whose application gives it no actions outside
itself and has one window makes none either: UIKit then leaves the touch alone, and the drag goes on in the
window.

### §3 The end

A lift the finger leaves without a move ends the session as cancelled, as does a drag no target took.

## Pros and cons of the options

### 1. A session waits

- Good, because no seam is added.
- Bad, because a long-press drag starts after a move, and UIKit asks before one: no session would ever wait.

### 2. The lift is an input event

- Good, because the arena keeps the one answer to what a press does.
- Good, because a second platform whose system owns the lift gesture uses the same event.
- Bad, because the drag's own hold and UIKit's are two clocks: a menu that opens on the hold first keeps the
  press, and its item is then dragged in the window only.

### 3. Published areas

- Good, because the delegate answers with no call into the runtime.
- Bad, because items are made for drags that never start, on the frame path, and the areas are a second copy of
  the hit test.

### 4. Always lift

- Bad, because each long press in the application lifts a picture of nothing.

## Confirmation

- A row of the backend conformance table: a lift of a press on a draggable reaches the drag source before the
  dispatch returns, and a lift elsewhere reaches nothing.
- A `Draggable` test through `Tester`: the lift starts the session with no move, and a press another member won
  stays as it was.
- Drags from an iPad into Files and Notes are device runs of #3458.
