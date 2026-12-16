# ADR-0412: A derived view that is `PartialEq` skips the rebuild of an equal view

- **Status:** Accepted (2026-12-02)
- **Date:** 2026-12-02
- **Superseded-by:** [ADR-0448](ADR-0448-a-derived-view-without-partialeq-compares-field-by-field.md) for §1 only (a view without `PartialEq` compares field by field); [ADR-0454](ADR-0454-a-view-comparison-says-when-nothing-could-compare.md) for the method's shape in §1 and §3 (`View::compare -> ViewComparison` replaces `should_skip_rebuild -> bool`)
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
  memoization of its own); `flutter/flutter@ae9b586f` (3.50.1)
  `packages/flutter/lib/src/widgets/framework.dart:3592-3607` (`Widget.operator ==` is
  `@nonVirtual`: an equality that walks a widget's children is paid again at each level)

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
6. Option 1 with a derive that refuses a field it cannot compare soundly.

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

### Option 6: a derive that refuses a shared cell

The derive would not compile a view with a field whose type names `RefCell`, `Cell`, a lock
or an atomic unless the type is marked `#[view(always_rebuild)]`.

- Good, because the commonest unsound comparison would be a compile error where the view is
  written, a rung above prose.
- Bad, because a derive sees tokens, not types: an alias or a struct that holds the cell passes,
  so the rule would hold for the spelling and not for the fact.
- Bad, because a derive does not see the other derives on its type, so it cannot tell a view
  that is `PartialEq` from one that is not, and would refuse the cell in views that never
  compare.
- Bad, because it does nothing for a `PartialEq` written by hand that leaves a field out.

## Decision

Chosen option: 1, because equality belongs to the type and Rust already has the trait that
states it. A `PartialEq` that disagrees with `build` is a defect of that `PartialEq`, as it is
for a key of a map, and the attribute is the way out for a type that keeps such a `PartialEq`
for another use.

Option 2 is the same mechanism asked for by name, and the safer of the two: a type that is
`PartialEq` for a test or a map key changes nothing until it asks. It is not chosen because the
drivers ask that a list of rows skips without a mark on each row type, and an application of
the suite this was measured on writes none. Compose reaches the same default with a compiler
that proves which parameters are stable and compares the rest by instance; FLUI has no such
analysis, so the rule that a view's `PartialEq` sees everything its `build` reads is one a
reader holds (AGENTS.md, "Rules a reader holds"), and option 6 is why no derive holds it.

Flutter refuses equality on widgets because a widget holds its children, so an equality that
walks them is paid at every level of the tree. A FLUI view that holds a child as a `BoxedView`
or a callback is not `PartialEq` and compares nothing. A view that holds another view by its
type, with both deriving `PartialEq`, does pay it: Consequences.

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

A skipped element is not marked dirty; its behavior still hears the update
(`ViewUpdate::Equal`). A signal it read, an inherited value it depends on and its own state
rebuild it as before. The identity check of ADR-0245 runs first and costs no comparison.

The element takes the equal view it was offered when that came in a shared allocation, which
is how a parent offers every child, and drops the one it held. One of the two is dropped either
way, so the skip costs the same, and two things follow. The same value offered again is
answered by ADR-0245's identity check, without a comparison. And when the element next builds
for a reason of its own, it builds from the view it was last offered, so what the comparison
does not see (a field a hand-written `PartialEq` leaves out) is the latest value and not the
one from the element's first build. Dioxus overwrites memoized props for the same reason
(`properties.rs:57`). A view offered by reference alone is not copied for this: the element
keeps the one it has.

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
- Bad, because a view that holds another view by its type, both `PartialEq`, compares the
  inner one twice when the outer differs: once inside the outer comparison, which fails, and
  once when the rebuilt outer offers it. The cost is the size of the data times the depth of
  such nesting, on each update that is not equal, beside the rebuild it accompanies. A child
  held as a `BoxedView` ends the nesting.
- Neutral, because a view with a callback field is not `PartialEq` and rebuilds as before; a
  parent that hands it back as the same `BoxedView` is covered by ADR-0245.

### Confirmation

`a_derived_view_skips_an_equal_rebuild_by_its_partial_eq` in `flui-view`
(the stateless and stateful derives, a type without `PartialEq`, a bounded and an unbounded
parameter), `a_view_marked_always_rebuild_is_taken_though_it_compares_equal` beside it,
`a_pair_compares_by_partial_eq_only_where_the_type_has_it` beside the lookup, and
`a_parent_that_rebuilds_builds_again_only_the_rows_that_changed_or_cannot_compare`,
`a_row_marked_always_rebuild_is_built_again_though_it_compares_equal` and
`a_skipped_row_builds_next_from_the_view_it_was_last_offered` (§2) in `flui-widgets`, which
count builds under a replaced root. The perf baselines of `flui-widgets`
(`crates/flui-widgets/perf/baseline/`) hold the counts at 3 000 rows: `sort_3000_equal_rows`
(a reversed list builds no row), `filter_3000_equal_rows` (a filter builds no kept row) and
`filter_3000_keyed_rows` (rows that do not compare are each built again).
