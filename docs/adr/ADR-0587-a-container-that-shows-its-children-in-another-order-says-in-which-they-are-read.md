# ADR-0587: A container that shows its children in another order says in which they are read

- **Status:** Proposed (2026-12-29)
- **Date:** 2026-12-29
- **Supersedes:** [ADR-0575](ADR-0575-tab-visits-the-controls-in-the-order-the-screen-is-read.md) §1 only, for the
  clause that a node's own rank and its slot alone place it among its siblings; §2 only, for what a step of the
  place holds
- **Related:** [ADR-0452](ADR-0452-a-paragraph-lays-out-the-boxes-its-spans-embed-and-an-editing-value-holds-its-placeholders.md)
  §6 (children read among the words of a paragraph),
  [ADR-0483](ADR-0483-an-unchanged-subtree-keeps-its-semantics-nodes-and-a-move-is-its-containers-transform.md)
  §2 (what a kept subtree is compared by)
- **Sources:** `flutter/flutter@3.50.4`

## Context and problem statement

Tab and a screen reader take siblings by `reading_rank` and then as they are declared (ADR-0575). Four boxes of
FLUI can show children against their declaration, and nothing tells the reading order:

| Layout | What is shown first | What is read first |
|--------|---------------------|--------------------|
| `Flex` and `Column`, vertical, `vertical_direction(Up)` | the last child, at the top | the first child, at the bottom |
| `ListBody::reverse(true)`, both axes | the last child | the first child |
| `OverflowBar`, `overflow_direction(Up)`, once the row does not fit | the last child, at the top | the first child, at the bottom |
| `Wrap`, `vertical_direction(Up)` | horizontal: the last run; vertical: the last child of each run | the first child |

A sighted user of the keyboard sees the focus go up the screen. An application can put a rank on every child, but
for the last two rows it cannot know which: the runs of a `Wrap` and the form of an `OverflowBar` come out of the
layout. ADR-0575 left the case open: "the container can answer the ranks itself".

A right-to-left `Row`, `Wrap` or `ListBody` is not such a case. Its first child is at the right, where reading
starts.

Which order do the children of such a container have, and who says it?

## Decision drivers

- One order for Tab and for the screen reader, from one source, with semantics off as well as on (ADR-0575).
- What an author states about a child outranks what a layout derives.
- An order that a layout decides is told by that layout, and an author cannot forget it.
- The order does not depend on scrolling, on transforms or on animation.
- A container that shows its children as declared pays nothing it does not pay today.

## Considered options

1. The container gives each child a rank of its own, below the child's.
2. The widget wraps each child in a `reading_rank`.
3. Rectangles, inside these containers only.
4. Declaration order stays the default and a container opts in, as CSS `reading-flow` does.
5. The reversing parameters are removed: an author reverses the children.

## Decision

Chosen option: 1, because the layout is the only place that knows the order it shows in all four rows, and an
author has nothing to remember.

**§1 The order of siblings.** Among the children of one parent the order is decided by the child's own
`reading_rank`, then by the rank its parent gives it, then by the slot. All three compare the direct children of
one parent and reach no further. A rank an author states therefore keeps its meaning: in a reversed `Column` a
child of rank -1 is read first, wherever it is shown.

**§2 Who gives it.** `RenderObject`, `RenderBox` and `RenderSliver` have

```rust
/// The rank this node gives the child in `child_slot`, compared after the child's own.
fn child_reading_rank(&self, child_slot: usize) -> i32 { 0 }
```

It answers from the configuration and from what the last layout left, for any slot: before the first layout, after
a failed one and for a slot that layout did not have, it answers without a panic, and equal ranks fall back to the
declaration. It borrows nothing a layout holds and runs no user code. An object whose answer depends on
configuration alone reports `SEMANTICS` when that changes; one whose answer comes from a layout needs no mark, since
a node that is laid out is assembled again.

**§3 The four layouts.** They answer the order their children are shown in, from the top and from the side reading
starts at:

- `RenderFlex`, vertical with `Up`: last to first. A horizontal one answers 0: there `Up` moves children across the
  row and reorders none.
- `RenderListBody`: last to first when it is reversed. A physical `AxisDirection` cannot tell a reversed body in
  left-to-right text from a plain one in right-to-left text, so the render object is told which it is.
- `RenderOverflowBar` with `Up`: last to first while its last layout is a column, 0 while it is a row.
- `RenderWrap` with `Up`: by the runs of its last layout. A horizontal wrap is read from the last run to the first
  and each run as declared; a vertical one from the first run to the last and each run from its last child.

`flui_foundation::last_to_first(slot)` is the rank of a slot in a list read backwards. It saturates, so no slot
overflows.

**§4 The two readers.** `ReadingPlace::enter_child` takes the parent's rank beside the child's own, and
`PipelineOwner::reading_place` reads both on its way up. The semantics walk sorts what the children of a node
contribute by the same pair. A subtree kept between two assemblies is kept only while both ranks are what they
were. What a node draws among its children has the pair (0, 0) at the slot it names, as before.

**§5 What stays as declared.** `Stack`, `Grid`, `Flow` and a custom layout delegate place each child where the
author says, and which order that shows is a judgement: the author ranks the children. Paint order, hit testing and
the build order do not change.

**§6 A reversed scroll view is not decided here.** `ListView::reverse(true)` and its kind are read by index, as
today. Their slivers grow both ways from a centre, their constraints do not say how text reads, and what a chat
should read first is a question of its own. It takes a record of its own, over the hook of §2.

### Consequences

- Good, because the four layouts are read as they are shown, with no work for an author.
- Good, because a later container (a masonry, a carousel) answers one function.
- Good, because `reading_rank` stays the one statement of an author and wins.
- Bad, because a window that is resized can turn an `OverflowBar` into a column and change where Tab goes next. What
  is seen changes in the same frame, and the control in focus keeps it.
- Bad, because an application that declared such children in the order they should be read, and reversed them for
  looks alone, now hears the order it shows. It puts ranks on them, or drops the reversal.
- Bad, because a reversed `Column` and a reversed `ListView` differ until §6 is decided.
- Neutral, because the assembly makes one more call for each child it presents, and a key press one more for each
  step of the way up.

### Confirmation

- `flui-foundation`: the table of `ReadingPlace` gains the parent's rank, below the child's own and above the slot.
- `flui-rendering`, `tests/reading_rank.rs`: a container that gives ranks, with a ranked child in it; the published
  order and `reading_place` agree; a kept child is walked again when the rank given to it changes.
- `flui-widgets`, `tests/tab_order.rs`, `a_reversed_layout_is_read_as_it_is_shown`: the four layouts by Tab and in the
  published tree, both forms of the bar, both axes of the wrap, a ranked child in a reversed column.
- `flui-widgets`: a bar whose width changes from a row to a column between two frames, with semantics on.
- The `instructions` count of the semantics scenarios of `Perf` does not rise by more than 1 %.

## Pros and cons of the options

### 1. The container gives a rank

- Good, because the order is asked of what laid the children out, when it is needed, and stored nowhere else.
- Good, because it extends the comparison of ADR-0575 and leaves its two readers.
- Bad, because a third number decides the order of siblings, and a layout that forgets to answer is silent.

### 2. The widget wraps each child

- Good, because it needs no new hook.
- Bad, because the widget does not know the runs or the form, so it covers two of the four rows.
- Bad, because a wrapper hides the parent data of an `Expanded` child, and overwrites the rank an author gave.

### 3. Rectangles inside the container

- Good, because it covers any delegate and `Stack` too. Flutter orders a screen reader's siblings like this
  (`packages/flutter/lib/src/semantics/semantics.dart:4932`, `_childrenInDefaultOrder`) and Tab by a second sort of
  rectangles (`widgets/focus_traversal.dart`, `ReadingOrderTraversalPolicy`).
- Bad, because it brings back what ADR-0575 removed: columns read in a zigzag, an order that a transform or an
  animation changes, and two sorts that can disagree.

### 4. An opt-in property

- Good, because an author who reverses for looks alone keeps the declared order. CSS works like this:
  `reading-flow: normal` follows the DOM, and `flex-visual` follows the items as they are seen.
- Bad, because CSS has the default it has to keep pages working: a page's order was its DOM order for decades. FLUI
  has no such pages, and the default would be the defect.
- Bad, because the author who forgets a rank forgets the property too.

### 5. No reversing parameters

- Good, because declaration, reading and what is seen are then one order, and code goes away. CSS says as much of its
  own reversal: "Authors must use order only for spatial, not logical, reordering of content".
- Good, because for `Column` and `ListBody` the parameter does no more than a reversed list of children and the
  opposite alignment would.
- Bad, because an `OverflowBar` that puts the last button on top when it overflows cannot be written that way: whether
  it overflows is known after the layout. The same holds for the runs of a `Wrap`.
- Bad, because the hook is then needed for two layouts anyway, and removing the parameter from the other two saves one
  line in each.

## More information

- CSS Display 4, editor's draft, read 2026-12-29: `reading-flow` "controls the order in which elements are rendered to
  speech or are navigated to when using (linear) sequential navigation methods", so one property moves both; with
  `flex-visual`, a `row-reverse` in English is read from left to right
  (<https://drafts.csswg.org/css-display-4/#reading-flow>). `reading-order` on an item is the author's override inside
  it, as the child's own rank is here.
- WCAG 2.2, 2.4.3: the focus order need not follow the layout as long as it preserves meaning, and it should make sense
  to a sighted user of the keyboard and to a user of a screen reader
  (<https://www.w3.org/WAI/WCAG22/Understanding/focus-order.html>). Technique C27 asks for the two orders to match
  (<https://www.w3.org/WAI/WCAG22/Techniques/css/C27>).
- Flutter's `OverflowBar.overflowDirection` and `VerticalDirection.up` mean what they mean here
  (`packages/flutter/lib/src/widgets/overflow_bar.dart:153`), and its reading order follows them because it follows
  rectangles.
- To revisit: §5, when a delegate of a custom layout needs to answer for its children.
