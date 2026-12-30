# ADR-0615: A contact's remainder stretches the scrollable that stretches, and a fling goes only outward

- **Status:** Proposed (2026-12-30)
- **Date:** 2026-12-30
- **Supersedes:** [ADR-0209](ADR-0209-nested-scroll-connection.md) §6a only, the clause that a
  scrollable moves from past an extent only toward its range
- **Related:** [ADR-0208](ADR-0208-gesture-ownership-table-and-composition.md) (a press catches a
  moving scrollable),
  [ADR-0544](ADR-0544-a-lazy-slivers-layout-places-a-child-under-a-transform-and-a-list-wheel-is-one-such-sliver.md)
  §4 (a policy that steps)
- **Sources:** `flutter/flutter` 3.50.4, `packages/flutter/lib/src/widgets/nested_scroll_view.dart`
  (`_NestedScrollCoordinator`); `androidx/androidx` `androidx-main` on 2026-12-30,
  `AndroidOverscroll.android.kt` (`applyToScroll`) and `NestedScrollModifier.kt`; CSS Overscroll
  Behavior Level 1; flutter/flutter#54059

## Context and problem statement

Two gaps meet at the edge of a nested scrollable.

- A clamping list stands at its start inside a bouncing one that is at its start too. A finger that
  pulls down on the inner list moves neither, and a fling there takes the outer list past its start.
  One hand's two motions get two answers.
- A fling that starts on the outer scrollable stops at its edge. It never goes on in a scrollable
  inside it.

They look like one mechanism, the two directions of a hand-off, and are two. The first asks how far
an ancestor goes, and the channel already knows which ancestor: the next in the chain. The second
asks which scrollable: an outer one may hold several, and the chain a sequence snapshots lists only
those above the place it started at.

## Decision drivers

- A drag and a fling into the same edge have the same end.
- A scrollable answers its own drag and a remainder by one rule, its physics.
- A finger that turns back undoes what it did, in the reverse order.
- A step allocates nothing, and a chain without a stretched scrollable costs what it costs now.
- Nothing guesses which scrollable the user meant.

## Considered options

For the drag:

1. An ancestor takes a contact's remainder by its own physics, and gives a stretch back first
2. The remainder goes through the whole chain within the extents, and what is left stretches the
   outermost that can
3. No ancestor is stretched by a drag, and a fling's residual stops at the extent too

For the fling:

4. A residual goes only outward, and a pair that shares one fling says so with a connection
5. A residual goes to the scrollable under the point of the release

## Decision

Chosen options: 1 and 4. The rule of a scrollable for itself is the rule for what reaches it, and a
hand-off goes only where the chain names the next one.

**§1. A remainder of a contact asks the ancestor's physics.** `ScrollOwner::take_remainder` takes a
`ScrollStep` with `cause: UserInput` and `contact: true` through
`ScrollPhysics::apply_boundary_conditions`, by the function a drag of its own goes through. A bouncing
ancestor at its extent stretches, a clamping one leaves the rest to the next. The nearest that can
goes first, as with a fling's residual (ADR-0209 §4). A wheel, a key, momentum and framework motion
stay within the extents. What a rubber band resists is spent, so no scrollable further out moves by it.
`OverscrollBehavior::Contain` and the latch hold as before.

**§2. A stretch is given back before anything below it moves.** A sequence that holds a scrollable
past an extent offers it the part of a contact's step toward its range first, before `pre_scroll` and
the leaf, and it takes no more than brings it to the extent. Of several, the last one stretched goes
first. The snapshot's link says so (`Link::owed`, with the owner past its extent), so there is no
second record. Without this the inner list would scroll away under an outer one still pulled down.

**§3. A release settles it as it does now.** The sequence owes a settle to what it moved (ADR-0209
§6a), which springs back from past the extent under the same sequence.

**§4. A residual goes only outward.** `post_fling` asks the participants above the scrollable that ran
the fling and never one inside it. A header that shares a scroll with the content below it is a
connection above that content (`CollapsingHeader`), so that the fling runs on the content and the
header takes its part of every step.

### Consequences

- Good, because a drag and a fling into one edge end alike.
- Good, because an ancestor's custom physics is asked for a drag, whoever hands it over.
- Bad, because an application that put a clamping list in a bouncing one sees the outer one stretch
  where it stood still.
- Bad, because a fling started on an outer page still ends at the page's edge, over an inner list
  with room to go.
- Neutral, because the order on iOS is not recorded on a device yet (ADR-0209 §6a says the same).

### Confirmation

Rows of `crates/flui-widgets/tests/contracts.rs`, by touch and by mouse:

- a drag past the start of a clamping list in a bouncing one stretches the outer, as far as a drag of
  its own does, and a release brings it back;
- a finger that turns back brings the outer to its extent before the inner moves;
- a wheel at the same edge moves neither;
- a grandparent with room stays still while a bouncing parent takes the drag;
- a fling of the outer scrollable over an inner one leaves the inner where it was, and the sequence
  ends once.

`docs/gaps.md` loses both entries.

## Pros and cons of the options

### 1. The ancestor's own physics, a stretch given back first

- Good, because it is the rule a residual already follows, and it adds no setting.
- Good, because Compose gives a stretch back first too (`applyToScroll` relaxes before it scrolls).
- Bad, because a step of a contact looks at each scrollable of the chain once more.

### 2. Within the extents first, then the outermost

- Good, because nothing stretches while something can still scroll.
- Bad, because a drag that starts on the middle scrollable stretches it, and the same drag started on
  the inner one would scroll the page.
- Bad, because a fling's residual goes to the nearest, and would have to change too.

### 3. Nothing stretches

- Good, because it is the least code. Flutter's `NestedScrollView` assumes it for its outer view.
- Bad, because the outer list then feels dead under a finger at its edge, which is what users of
  Flutter report (flutter/flutter#54059).

### 4. Outward only

- Good, because the next participant is always known, and CSS scroll chaining and Compose's
  `onPostFling` go only to ancestors too.
- Bad, because a pair that wants one fling has to be written with a connection.

### 5. To the scrollable under the point

- Good, because a page and the list that fills it would scroll as one.
- Bad, because the content moves under the finger during a fling, so the list at the point at the end
  is not the one the user aimed at.
- Bad, because two lists side by side have no right answer. Flutter goes inward only in
  `NestedScrollView`, where a coordinator holds the inner positions by name.

## More information

Revisit §4 if FLUI gets a scroll view of a header and several bodies that share one position, or §1
when a recording of nested `UIScrollView`s on a device shows another order.
