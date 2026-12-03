# ADR-0412: A derived view that is `PartialEq` skips the rebuild of an equal view

- **Status:** Accepted (2026-12-02)
- **Date:** 2026-12-02
- **Related:** [ADR-0245](ADR-0245-a-view-handed-back-unchanged-is-not-built-again.md) (the
  same view handed back is not built again; this record covers an equal view that is another
  value), [ADR-0074](ADR-0074-realm-scoped-signals.md) (§5.7: `build` is a function of the
  view, the state and what it reads through the framework),
  [ADR-0405](ADR-0405-an-elements-view-independent-code-is-compiled-once.md) (what the update
  path compiles per view type)
- **Sources:** Jetpack Compose,
  [Strong skipping mode](https://developer.android.com/develop/ui/compose/performance/stability/strongskipping)
  (on by default since Kotlin 2.0.20: a composable whose parameters are equal is skipped);
  `DioxusLabs/dioxus@ee25fcb5` (v0.7.0) `packages/core/src/properties.rs:9` and `:57`
  (props are `PartialEq`, and `Properties::memoize` skips a component whose props compare
  equal); `zortax/gui-bench@09e4a1f2` `IDIOMS.md:17-18` (an app of the suite adds no
  memoization of its own)

## Context and problem statement

A parent that rebuilds makes its children's views again. A child view that is the same
allocation is skipped (ADR-0245), but a list builds its rows from data on every build, so each
row is a new value, its element takes it, and the row's whole subtree is built again. On a port
of the gui-bench workbench app to FLUI (3 000 eager rows, mounted headless on a 4-core VM; the
port is not in this repository) a click on the sort header rebuilt 99 663 elements for 3 000
rows whose contents had not changed, in 237 ms, where reordering the same rows needs none of
it.

`View::should_skip_rebuild` already lets a view type say that two of its values are
interchangeable, and `Memo<V>` says it by `PartialEq` for a view wrapped at the call site. A
view an author derives had no way to get this except writing the method or wrapping every use.

How does an authored view skip the rebuild of an equal view, without a wrapper at each use and
without a `PartialEq` bound on `View`?

## Decision drivers

- A list of 3 000 rows re-sorted or filtered builds the rows that changed and none of the
  others: under 20 ms on the port for a sort that changes none.
- `View` stays object-safe and carries no `PartialEq` bound: a view holding a callback or a
  child view cannot compare, and must still be a view.
- The comparison is one the author can see and state: no reflection over fields, no
  comparison the author did not write or derive.
- A skip is sound only when `build` is a function of the view and of what the framework tracks
  (signals, inherited values, state), which ADR-0074 §5.7 asks of every `build`. A view that
  reads something else has a way to decline.

## Considered options

1. The view derives write `should_skip_rebuild` from the type's own `PartialEq`, when it has
   one, and an attribute declines it.
2. An attribute on the type, `#[view(memo)]`, that asks for it.
3. `Memo::new(view)` at each use, as before.
4. A `PartialEq` bound on every view, as Dioxus puts on props.
5. Option 1 with fields compared by identity where they are shared pointers.

### Option 1: from the type's `PartialEq`, with a way to decline

- Good, because the author states equality the way Rust states it, once, on the type, and every
  use of the view skips.
- Good, because a type that cannot compare is unaffected: it does not implement `PartialEq`.
- Bad, because deriving `PartialEq` now has a second effect, and a `PartialEq` that does not
  see something `build` reads skips a rebuild that would have differed. Two shapes do that: a
  hand-written `PartialEq` that ignores a field, and a field that is a shared cell
  (`Rc<RefCell<T>>`, `Rc<Cell<T>>`), which compares equal to itself after a write. Such a view
  takes `#[view(always_rebuild)]`, or reads the value through a signal, which rebuilds it by
  its own schedule.
- Bad, because the comparison runs user code where there was none: a `RefCell` field compared
  while it is mutably borrowed panics, as any borrow of it would.

### Option 2: an attribute that asks

- Good, because the skip is asked for by name.
- Bad, because it is the opt-in cache every other framework's users forget: the default path
  stays the slow one, and Compose made skipping the default for that reason.

### Option 3: `Memo` at each use

- Good, because nothing changes.
- Bad, because the parent decides what the child knows, at every call site, and one site
  without it rebuilds the subtree.

### Option 4: a bound on every view

- Good, because every view skips.
- Bad, because a view that holds a closure or a `BoxedView` has no honest `PartialEq`.

### Option 5: shared pointers by identity

- Good, because an `Rc` field costs one pointer comparison, and two rows built from one shared
  record compare without reading it.
- Bad, because it is a comparison the author did not write: the derive would have to know
  field types by name, and a row built from freshly allocated data would never skip.
- Bad, because it does not help the shared cell: the cell is the same pointer before and after
  the write.

## Decision

Chosen option: 1, because equality belongs to the type and Rust already has the trait that
states it. A `PartialEq` that disagrees with `build` is a defect of that `PartialEq`, as it is
for a key of a map, and the attribute is the way out for a type that keeps such a `PartialEq`
for another use.

### §1 The derives resolve the comparison at the type

`#[derive(StatelessView)]` and `#[derive(StatefulView)]` write, with `flui_view` named by the
path the view's crate reaches it through,

```rust
fn should_skip_rebuild(&self, prev: &Self) -> bool {
    use flui_view::__equal::{ByPartialEq as _, Uncompared as _};
    (&flui_view::__equal::Pair(self, prev)).equal()
}
```

`ByPartialEq` is implemented for `Pair<V>` where `V: PartialEq` and compares the two views;
`Uncompared` is implemented for `&Pair<V>` for every `V` and answers `false`. Method lookup
finds the first before the second, so the choice is made by the compiler at the derive's type
and costs nothing where the type is not `PartialEq` (`crates/flui-view/src/view/equal.rs`). A
type with parameters compares only when its own bounds make it `PartialEq`, since the derived
impl is written for every parameter those bounds admit; a generic view that is to skip states
`T: PartialEq` on the type.

`#[view(always_rebuild)]` on the type writes no `should_skip_rebuild`, which leaves the trait's
default: the offered view is taken each time.

### §2 What a skip leaves alone

A skipped element keeps the view it holds and is not marked dirty; its behavior still hears
the update (`ViewUpdate::Equal`). A signal it read, an inherited value it depends on and its
own state rebuild it as before. The identity check of ADR-0245 runs first and costs no
comparison.

The element keeps the view it holds and does not take the equal one it was offered. Taking it
would let ADR-0245's identity check answer the next time the parent offers that same value, at
the price of a write to every skipped element on every update. A parent that keeps one value
to offer hands back the `BoxedView` it holds, which the identity check already serves, and a
parent that builds its rows from data offers a new value each time, which no identity check
serves.

### §3 `Memo` and a hand-written view

`Memo<V>` stays for a view type the author does not own. A view that implements `View` by hand
writes `should_skip_rebuild` itself.

### Consequences

- Good, because the sort of 3 000 unchanged rows takes 12 to 17 ms on the port (237 ms
  before) and a filter change 45 to 91 ms (215 to 270 ms before), with its row views deriving
  `PartialEq`.
- Bad, because a view that is `PartialEq` over a shared cell, or by a `PartialEq` narrower
  than its fields, stops rebuilding when its parent does until it is marked
  `#[view(always_rebuild)]`. No lint finds such a field.
- Bad, because the comparison is paid on every update that is not skipped by identity. An
  `Rc<T>` field compares the values behind it unless both sides are one allocation and
  `T: Eq`, so a row holding a large value pays a deep comparison when it is offered an equal
  copy. Float fields compare as `PartialEq` does: `0.0` equals `-0.0`, and a `NaN` field never
  skips.
- Neutral, because a view with a callback field is not `PartialEq` and rebuilds as before; a
  parent that hands it back as the same `BoxedView` is covered by ADR-0245.

### Confirmation

`a_derived_view_skips_an_equal_rebuild_only_where_its_type_is_partial_eq` in `flui-view`
(the stateless and stateful derives, a type without `PartialEq`, a bounded and an unbounded
parameter), `a_view_marked_always_rebuild_is_taken_though_it_compares_equal` beside it,
`a_pair_compares_by_partial_eq_only_where_the_type_has_it` beside the lookup, and
`a_parent_that_rebuilds_builds_again_only_the_rows_that_changed_or_cannot_compare` in
`flui-widgets`, which counts builds under a replaced root. The perf baselines of `flui-widgets`
(`crates/flui-widgets/perf/baseline/`) hold the counts at 3 000 rows: `sort_3000_equal_rows`
(a reversed list builds no row), `filter_3000_equal_rows` (a filter builds no kept row) and
`filter_3000_keyed_rows` (rows that do not compare are each built again).
