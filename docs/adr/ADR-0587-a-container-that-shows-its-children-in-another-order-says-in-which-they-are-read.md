# ADR-0587: A container that shows its children in another order says in which they are read

- **Status:** Proposed (2026-12-29)
- **Date:** 2026-12-29
- **Related:** [ADR-0575](ADR-0575-tab-visits-the-controls-in-the-order-the-screen-is-read.md) (once accepted, this
  record replaces its §1 clause that a node's own rank and its slot alone place it among its siblings, and its §2
  clause on what a step of the place holds),
  [ADR-0452](ADR-0452-a-paragraph-lays-out-the-boxes-its-spans-embed-and-an-editing-value-holds-its-placeholders.md)
  §6 (children read among the words of a paragraph),
  [ADR-0483](ADR-0483-an-unchanged-subtree-keeps-its-semantics-nodes-and-a-move-is-its-containers-transform.md)
  §2 (what a kept subtree is compared by)
- **Sources:** `flutter/flutter@fd84ba6db81a` (3.50.4)

## Context and problem statement

Tab and a screen reader take siblings by `reading_rank` and then as they are declared (ADR-0575). Five boxes of
FLUI can show children against their declaration, and nothing tells the reading order:

| Layout | What is shown first | What is read first |
|--------|---------------------|--------------------|
| `Flex` and `Column`, vertical, `vertical_direction(Up)` | the last child, at the top | the first child, at the bottom |
| `ListBody::reverse(true)`, both axes | the last child | the first child |
| `OverflowBar`, `overflow_direction(Up)`, once the row does not fit | the last child, at the top | the first child, at the bottom |
| `Wrap`, `vertical_direction(Up)` | horizontal: the last run; vertical: the last child of each run | the first child |
| `RenderToolbarItems`, expanded over more items than fit | the button, declared last | the button is read last; Tab does not enter it |

A sighted user of the keyboard sees the focus go up the screen. An application can put a rank on every child, but
for the last three rows it cannot know which: the runs of a `Wrap` and the forms of the two bars come out of the
layout. ADR-0575 left the case open: "the container can answer the ranks itself".

A right-to-left `Row`, `Wrap` or `ListBody` is not such a case. Its first child is at the right, where reading
starts.

Which order do the children of such a container have, and who says it?

## Decision drivers

- One order for Tab and for the screen reader, from one source, with semantics off as well as on (ADR-0575).
- What an author states about a child outranks what a layout derives.
- An order that a layout decides is told by that layout, and an author cannot forget it.
- The order does not depend on scrolling, on transforms or on animation.
- A container that shows its children as declared pays at most one call for each child when the order is asked for.

## Considered options

1. The container gives each child a rank of its own, below the child's.
2. The widget wraps each child in a `reading_rank`.
3. Rectangles, inside these containers only.
4. Declaration order stays the default and a container opts in, as CSS `reading-flow` does.
5. The reversing parameters are removed: an author reverses the children.

## Decision

Chosen option: 1, because the layout is the only place that knows the order it shows in all five rows, and an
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

It is total: it answers for any slot in any state, 0 where it gives no order, and equal ranks fall back to the
declaration. A slot its last layout did not place, one inserted since included, is answered as a child that layout
leaves out. It borrows nothing a layout holds and runs no user code.

An answer that comes out of a layout is *the order the last accepted layout showed*, the direction included. Only
`perform_layout` writes it, and only once nothing can refuse the layout any more. An update of the configuration does
not clear it and a failed layout does not replace it, so that Tab, pressed before the next layout, follows the screen
the user still sees. A dry layout and an intrinsics query do not touch it.

A change that is laid out needs no mark: a node that is laid out is assembled again. A change of the answer that lays
nothing out reports `SEMANTICS`. An answer that is configuration alone changes with the update.

**§3 The five layouts.** They answer the order their children are shown in, from the top and from the side reading
starts at:

- `RenderFlex`, vertical with `Up`: last to first. A horizontal one answers 0: there `Up` moves children across the
  row and reorders none.
- `RenderListBody`: last to first when it is reversed. A physical `AxisDirection` cannot tell a reversed body in
  left-to-right text from a plain one in right-to-left text, so the render object is told how text reads:
  `with_text_direction(TextDirection)` and `set_text_direction(TextDirection)`, `Ltr` until it is told. It is reversed
  when it runs `BottomToTop`, or against the text: `RightToLeft` in `Ltr`, `LeftToRight` in `Rtl`. That is derived and
  not a `reversed` flag beside the direction, which could contradict it, and a `BottomToTop` body made without the
  widget is right with no further call. A turn of the text alone that changes the answer moves no child and reports
  `SEMANTICS`.
- `RenderOverflowBar` with `Up`: last to first while its last layout is a column, 0 while it is a row.
- `RenderWrap` with `Up`: by the runs of its last layout. A horizontal wrap is read from the last run to the first
  and each run as declared; a vertical one from the first run to the last and each run from its last child. The
  indicator of a wrap with `max_runs` belongs to the run it ends. The children the wrap leaves out come after all it
  shows, as declared: its answer for them is `i32::MAX`, above every rank it gives a child it shows, and a child
  inserted since the last layout is one of them.
- `RenderToolbarItems`: the button before the items while its last layout is expanded and has some left over.

`flui_foundation::last_to_first(slot)` is the rank of a slot in a list read backwards. It saturates, so no slot
overflows.

**§4 The two readers.** `ReadingPlace::enter_child` takes the parent's rank beside the child's own, and
`PipelineOwner::reading_place` reads both on its way up. The semantics walk sorts what the children of a node
contribute by the same pair. A subtree kept between two assemblies stays kept when only the rank its parent gives it
changes: the parent was laid out or marked, so it is walked and orders its children afresh, and a wrap that breaks its
runs elsewhere walks none of its unchanged children (ADR-0483). What a node draws among its children has the pair
(0, 0) at the slot it names, as before.

**§5 What stays as declared.** `Stack`, `Grid`, `Flow` and a custom layout delegate place each child where the
author says, and which order that shows is a judgement: the author ranks the children. Paint order, hit testing and
the build order do not change.

**§6 A reversed scroll view is not decided here.** `ListView::reverse(true)` and its kind are read by index, as
today. Their slivers grow both ways from a centre, their constraints do not say how text reads, and what a chat
should read first is a question of its own. It takes a record of its own, over the hook of §2.

### Consequences

- Good, because the five layouts are read as they are shown, with no work for an author.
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
  order and `reading_place` agree; when only the rank given to a child changes, the order does and the child stays kept.
- `flui-widgets`, `tests/tab_order.rs`, `a_reversed_layout_is_read_as_it_is_shown`: the four public layouts by Tab and
  in the published tree, both forms of the bar, both axes of the wrap, a ranked child in a reversed column.
- `flui-widgets`: a wrap with an indicator, on both axes; an expanded toolbar in the published tree; a bar whose width
  turns it from a row into a column between two frames; Tab between an update of a bar and its layout; a reversed
  horizontal body whose text turns round so that no child moves.
- The `instructions` count of the semantics scenarios of `Perf` does not rise by more than 1 %.

## Pros and cons of the options

### 1. The container gives a rank

- Good, because the order is asked of what laid the children out, when it is needed, and stored nowhere else.
- Good, because it extends the comparison of ADR-0575 and leaves its two readers.
- Bad, because a third number decides the order of siblings, and a layout that forgets to answer is silent.

### 2. The widget wraps each child

- Good, because it needs no new hook.
- Bad, because the widget does not know the runs or the form, so it covers two of the five rows.
- Bad, because a wrapper hides the parent data of an `Expanded` child, and overwrites the rank an author gave.

### 3. Rectangles inside the container

- Good, because it covers any delegate and `Stack` too. Flutter orders a screen reader's siblings like this
  (`packages/flutter/lib/src/semantics/semantics.dart:4932`, `_childrenInDefaultOrder`) and Tab by a second sort of
  rectangles (`packages/flutter/lib/src/widgets/focus_traversal.dart:1620`, `ReadingOrderTraversalPolicy`).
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
  `order`: "Authors must use order only for spatial, not logical, reordering of content".
- Good, because for `Column` and `ListBody` the parameter does no more than a reversed list of children and the
  opposite alignment would.
- Bad, because an `OverflowBar` that puts the last button on top when it overflows cannot be written that way: whether
  it overflows is known after the layout. The same holds for the runs of a `Wrap`.
- Bad, because the hook is then needed for three layouts anyway, and removing the parameter from the other two saves one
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
