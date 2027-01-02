# ADR-0650: A keyless child of a tuple is told from its siblings by the place it stands in

- **Status:** Implemented (2027-01-02)
- **Date:** 2027-01-02
- **Related:** [ADR-0649](ADR-0649-a-view-is-written-as-one-function-and-its-state-stands-in-the-signature.md) (the
  rest of what an author writes for a screen), [ADR-0245](ADR-0245-a-view-handed-back-unchanged-is-not-built-again.md)
  (what sharing a `BoxedView` is for)
- **Sources:** `linebender/xilem@1d2effb`, `DioxusLabs/dioxus@31b7755`, read for how they hold optional children

## Context and problem statement

Children written as a tuple keep their types and need no boxing, but every place held exactly one
view. One child that is there only sometimes turned the whole list into a `Vec<BoxedView>` built by
hand, with a `.boxed()` on every other child: about 125 `push` and `extend` calls in the examples and
the gallery.

That list also lost state. The reconciler matches keyless children from both ends by index and type.
A child between two changes is reached from neither end: when a banner above it goes and a button
below it comes in one build, its element is removed and a new one made, and what the user typed there
is gone. Two children that change their type around a third did the same in a plain tuple.

What can stand at a place of a tuple, and how is a child with no key recognised after the number of
its siblings changed?

## Decision drivers

- An optional child is written where it stands, and costs its siblings nothing.
- A child keeps its state while the author's line for it is there.
- The parent sees a flat list: a gap of a `Row`, the index of an `IndexedStack` and the count of a
  `ListView` are those of the children that exist.
- No element, allocation or hash for the common build, where nothing came or went.

## Considered options

1. The child remembers its place in the tuple, and a keyless child matches one of the same place.
2. A part that varies becomes one child, an element without a render object that holds the run.
3. A part that varies wraps each of its children in an element with a key made of the place.
4. An absent child leaves an empty box or a placeholder at its index.
5. An `if` and a `for` in a macro of children.

## Decision

Chosen option: 1, because it alone keeps the list flat and adds no element.

### §1 What a place holds

`TuplePart` is implemented for a view, `Vec<V>`, `[V; N]` and an `Option` of any of them. Each place of a tuple of
children holds one:

```rust
Column::new((
    Header { title },
    error.map(|error| Banner { error }),
    rows.iter().map(|row| Line { row: row.clone() }).collect::<Vec<_>>(),
    Footer,
))
```

`Option<V>` is not a view, so a widget with one child does not take a list by mistake.

### §2 The place

The tuple marks each `BoxedView` with the index of its place, one byte beside the shared pointer.
The element keeps the place of the view it was last given, in five bits of the word of its depth, so
an element stays as large as it was and a tree is at most 2^27 levels deep.

### §3 Matching

Two keyless siblings match when their type and their place are equal. The scans from both ends ask
that too, and what they leave is claimed by place and type as keyed children are claimed by key,
children of one place in order. The scan from the end stops at a place that holds several keyless
children: from the back they would match shifted when the list grew or shrank. A key says more than a
place: a keyed item that leaves one list of the tuple for another keeps its state, so keys are unique
among all children of the tuple.

A child given to a parent by another way has no place and matches by index as before. The mark stays on
a `BoxedView` until another tuple takes it, or a component, a `Child` or a render view of one child holds it: these
have no sibling to tell it from. So a `Vec` filled by `into_boxed_vec` of one tuple keeps the places, and
the children of two tuples joined in one `Vec` share them.

A list that builds its rows as they scroll in (`ListView`, `GridView`, the slivers) matches rows without
a key by index, as those of its builder. It holds only some of the rows, so the order within a place is
not known there, and a row with state takes a key.

### §4 Wrappers

A parent that puts each child into a view of its own (`IndexedStack`, `Wrap`, the repaint boundaries
of a `PageView`) gives the wrapper the place of the child with `BoxedView::in_place_of`. A wrapper without
it is matched by index, as all were.

## Consequences

- Good: a conditional child is `show.then(|| view)` and a list is a `Vec` among the others.
- Good: a tuple whose children change their type keeps the state of the ones between them.
- Good: a tuple that changes nothing is matched by the same scan, with one comparison more a child.
- Bad: `BoxedView` takes 24 bytes where it took 16. A `Child` stays at 16, as it keeps no place.
- Bad: a `Vec<BoxedView>` built child by child has no places. It keeps the old matching.
- Bad: the rule does not reach the rows of a lazy list.
- Neutral: an `if` with two types still needs `.boxed()` on both arms.

### Confirmation

`crates/flui-widgets/tests/tuple_places.rs`; the size of a node is asserted in `tree/element_tree/slab.rs`.

## Pros and cons of the options

### 1. The child remembers its place

- Good: flat children, no extra element, and it mends the tuple without optional children too.
- Bad: a wrapper has to hand the place on.

### 2. One child for the run

- Good: no change of the reconciler.
- Bad: an element more for each part, and the parent counts the run as one: `IndexedStack`, `ListView`
  and the run limit of `Wrap` would be wrong, and a slot of a lazy list would hold several boxes.

### 3. A keyed wrapper for each child

- Good: flat, and the reconciler stays.
- Bad: an element more for each child of a list, and for each fixed child after the first part that
  varies.

### 4. A placeholder

- Good: indexes do not move.
- Bad: a gap of a `Row` on both sides of nothing. A list among the children still moves them.

Dioxus keeps an empty `Fragment` at the place of a dynamic node (`packages/vdom/src/nodes.rs:338`),
which suits a list that has no gaps and no indexes of its own.

### 5. A macro of children

- Good: `if` and `for` read as in `rsx!`.
- Bad: a syntax rustfmt does not format, for what `bool::then` and `Iterator::map` say.

Xilem holds `Option` and `Vec` in a tuple as option 1 does (`xilem_core/src/view_sequences/`), with a
sequence state beside each part and ids of index and generation. It has no keys, so an item of a `Vec`
is its index (`impl_vec.rs`), and a list that reorders moves the state to other items.
