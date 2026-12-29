# ADR-0575: Tab visits the controls in the order the screen is read

- **Status:** Implemented (2026-12-29)
- **Date:** 2026-12-29
- **Supersedes:** [ADR-0160](ADR-0160-focus-reading-order.md) in full (rows of rectangles, a scope's text
  direction and the direction parameter of a policy);
  [ADR-0226](ADR-0226-semantics-reading-order-and-sibling-barriers.md)'s keyed order of siblings only;
  [ADR-0483](ADR-0483-an-unchanged-subtree-keeps-its-semantics-nodes-and-a-move-is-its-containers-transform.md)
  §2 only, for its clause that a subtree under a sort key keeps no record;
  [ADR-0026](ADR-0026-focus-traversal-seam.md) §2 only, for the signature of a traversal policy
- **Related:** [ADR-0165](ADR-0165-focus-policy-groups-and-directional-traversal.md) (groups, overrides and
  arrow keys stay),
  [ADR-0452](ADR-0452-a-paragraph-lays-out-the-boxes-its-spans-embed-and-an-editing-value-holds-its-placeholders.md)
  §6 (children read among the words of a paragraph)

## Context and problem statement

FLUI ordered the same controls twice. A screen reader took them in declaration order, with a
`SemanticsSortKey` for what is read elsewhere than it is declared (ADR-0226). Tab sorted their rectangles
into rows and read a row in the text direction of the enclosing `FocusScope` (ADR-0160). WCAG 2.4.3 asks
that the focus order preserve meaning, and a user of a screen reader works with both orders at once.

Compared at the end of 1549 widget, Material, Cupertino, gallery and showcase tests, the two orders
disagreed in 9, and in each the rectangles were what was wrong or arbitrary:

| Case | What the rectangles did |
|------|-------------------------|
| A right-to-left block inside a left-to-right scope (tabs, a data table) | read it left to right: the direction was the scope's |
| A header pinned in a scroll view | visit the rows scrolled off above it before the header, so the order depended on the scroll offset |
| Menus and submenus, each on a surface of its own | mix the items of two surfaces by coordinates that share no plane |
| Faces of a 3D scene | order them by the camera |
| Two columns of buttons | zigzag between the columns |

The sort keys had a defect of their own. A key belonged to an element, and an element is whatever a run of
wrappers folds into, so a key crossed every render object that forms no element of its own: the bar of a
`Scaffold` nested in another `Scaffold`'s body was read before the outer bar.

What gives Tab the order the screen is read in, with semantics off as well as on, and without a second
place where an application states it?

## Decision drivers

- One source: an author who moves a control in the reading order moves it for Tab too.
- A statement about the order of siblings reaches those siblings and nothing else.
- The order does not change while the user scrolls, or while something animates.
- Tab works with no assistive technology attached: the semantics tree is then not assembled.
- A key press may cost a walk; a frame, a mount and a move of a widget may not cost more than before.

## Considered options

1. A rank on a render object among its siblings, read by the semantics walk and by Tab.
2. The place in the render tree with `SemanticsSortKey` on the way to it.
3. Rectangles, with a repair for each case, as Flutter groups them by `Directionality`.
4. The order of the focus tree itself, corrected when an element is inserted or moved.
5. The published semantics tree, assembled on the first Tab when semantics are off.

## Decision

Chosen option: 1, because it is the only one whose one source of order stays between the children of one
parent and costs nothing until Tab is pressed.

**§1 The rank.** `RenderObject::reading_rank` is an `i32`, 0 unless the object says otherwise. Among the
children of one parent a lower rank is read first, and equal ranks are read as they are declared. The rank
compares the direct children of one parent and reaches no further. `Semantics::reading_rank` states it for
the widget it wraps. `SemanticsSortKey`, its names and its floating order are gone: an integer has no
non-finite value to refuse, and a rank needs no group.

**§2 The place.** `flui_foundation::ReadingPlace` is an ordered value: the way from the root of the render
tree down to a node, a rank and a child slot for each step. A node is read before what is inside it.
`PipelineOwner::reading_place(RenderId)` walks up from the node when it is asked, with semantics on or off.
It reads ranks and slots alone, stores nothing and builds no semantics configuration.

**§3 The semantics walk** puts what the children of a node contribute in the same order. What a node draws among its
children, the words around an inline widget, has rank 0 at the slot it names; what it draws before or after all of
them stays there. A subtree it keeps between two assemblies is kept only while its rank is what it was.

**§4 Who asks for a place.** A focus node's `FocusPosition` answers its rectangle, for arrow keys and the
reveal, and its reading place, for Tab. `ReadingOrderPolicy` sorts by the place. A node without one follows the
placed ones in the order of attachment; a position that is a rectangle alone says so by its type, `RectOnly`. A link
stands in its paragraph where the stretch of text is that is its node for a screen reader: a link inside a link comes
before the words of the outer one that follow it. The place is known while the layout is withdrawn, for a link too.

**§5 What names a focus node.** A semantics configuration carries the `FocusNodeId` of the control it describes
(`SemanticsConfiguration::set_focus_node`), so the two orders are compared by identity and not by rectangles.
The id is minted in `flui-foundation`, below both the focus tree and the semantics tree.

**§6 No direction.** `FocusTraversalPolicy::order` takes the candidates alone, and a `FocusScope` holds no
text direction: declaration order is the reading order in both. A policy still permutes the nodes
it is given, keeping each exactly once; one that panics publishes no order, and the first failure is kept while
the candidates retire (ADR-0127).

**§7 The exception is a selectable document.** A node that makes document selections has the text under it read by
where it is laid out, since a selection runs over what is seen (`in_reading_order`). Tab visits the controls
inside it as they are declared. The audit does not judge a step whose nearest common holder is such a node.

**§8 The framework's own layouts.** `Scaffold` declares its body before its app bar and `CupertinoPageScaffold`
its content before its navigation bar, for painting, and each gives the bar a rank below 0. The page of a modal route
is ranked before its barrier. Swipe buttons on the trailing edge are ranked after the row.

**§9 Groups, overrides and arrow keys** stay as ADR-0165 has them. `FocusTraversalGroup` with a policy of its own,
`FocusTraversalOverrides` and `skip_traversal` change Tab alone. The audit rule `focus_order` reports where a policy
makes Tab go back in the reading order. It does not follow the links of `FocusTraversalOverrides`: such a link is one
step an author stated by name, not an order. The rule runs at the end of every `Tester` test.

### Consequences

- Good, because scrolling, a pinned header, a popup, a 3D camera and a reading direction do not change where Tab
  goes next, and none of them needs a rule.
- Good, because a disagreement is left only where an author asked for one, and the audit finds it unless it is a link
  of `FocusTraversalOverrides`.
- Bad, because a layout whose declaration order is not its visual order (a `Stack` declared for painting, a
  column laid out upwards) needs a rank for Tab, where rectangles hid the omission. The screen reader needed one
  before. `focus_order` cannot see the omission: both orders are then wrong together.
- Bad, because columns are visited one after the other, as HTML does. A form laid out in columns and meant to be
  filled by rows declares its rows.
- Bad, because a control cannot be read apart from its parent's other content by a rank of its own: the rank goes on
  the ancestor whose siblings it should pass.
- Neutral, because one Tab costs one walk to the root for each candidate.

### Confirmation

- `flui-foundation`: the unit table of `ReadingPlace`.
- `flui-rendering`, `tests/reading_rank.rs`: the published order and `reading_place` agree on one tree, a rank stays
  inside its parent, content among ranked children keeps its place, and the place is answered with semantics off.
- `flui-interaction`: placed nodes by place, the others after them by attachment.
- `flui-objects`: a link cut by one inside it stands where its first words in sight are.
- `flui-widgets`, `tests/tab_order.rs`: Tab over a `Stack` drawn out of order, ranks, columns, a right-to-left row, a
  scrolled list, reordered keyed children, links between inline widgets and inside a link, and a withdrawn layout.
- `flui-material` and `flui-cupertino`: a nested `Scaffold`, and a page's bar.
- The audit rule `focus_order` at the end of every `Tester` test.

## Pros and cons of the options

### 1. A rank among siblings

- Good, because it is derived when it is needed from the tree the screen reader reads, and both readers compare
  the same two numbers.
- Good, because a rank cannot leak: a nested page keeps its order to itself.
- Bad, because a render object that forwards to one child has to carry the rank for it.

### 2. The place with sort keys

- Good, because applications keep `SemanticsSortKey`.
- Bad, because which nodes are elements would be decided twice, by the walk and by the place, and because the leak through
  wrappers would reach Tab too. Built and run first: 1550 of 1551 tests passed, and the leak is what a reader found.

### 3. Rectangles, repaired case by case

- Good, because a layout declared out of order still tabs in visual order.
- Bad, because each new way to place content (a surface, a transform, a pinned region) needs its own repair, and
  the order still changes with the scroll offset.
- Bad, because the disagreement with the screen reader stays possible, and it is the application that has to find it.

### 4. The order of the focus tree

- Good, because Tab reads a list.
- Bad, because a focus node knows its focus parent, not its place among elements; every move of an element with a
  global key, and every reorder of keyed children, would have to reach the focus tree: a copy of state on the
  build path, to save a walk on a key press.

### 5. The published semantics tree

- Good, because the two orders are one by construction.
- Bad, because the first Tab in an application assembles the whole tree, and every frame after it keeps it up to
  date, for users who have no assistive technology.

## More information

- Browsers: Tab and the accessibility tree follow the DOM; `reading-flow` and `reading-order` change both together, among
  the children of one container, which is the shape of the rank
  (<https://developer.chrome.com/blog/reading-flow>, read 2026-12-29).
- GPUI orders tab stops by the tab indexes of their groups and then by insertion, which is paint order
  (<https://docs.rs/crate/gpui/0.2.2/source/src/tab_stop.rs>).
- Flutter's default is `ReadingOrderTraversalPolicy`, bands of rectangles read in the direction of the enclosing
  group (<https://api.flutter.dev/flutter/widgets/ReadingOrderTraversalPolicy-class.html>); its semantics order is
  computed apart from it.
- Compose documents Tab as following appearance order and has `traversalIndex` for the screen reader and
  `focusProperties` for Tab: two statements
  (<https://developer.android.com/develop/ui/compose/touch-input/focus/change-focus-traversal-order>,
  <https://developer.android.com/develop/ui/compose/accessibility/traversal>).
- WCAG 2.4.3, Focus Order: <https://www.w3.org/WAI/WCAG22/Understanding/focus-order.html>.
- To revisit: a container that lays its children out in another order than they are declared (`row-reverse`, a masonry)
  and is used often enough that a rank on each child is a burden: the container can answer the ranks itself.
