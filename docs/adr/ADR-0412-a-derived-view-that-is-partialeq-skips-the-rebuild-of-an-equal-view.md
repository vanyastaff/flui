# ADR-0412: A derived view that is `PartialEq` skips the rebuild of an equal view

- **Status:** Accepted (2026-12-02)
- **Date:** 2026-12-02
- **Related:** [ADR-0245](ADR-0245-a-view-handed-back-unchanged-is-not-built-again.md) (the
  same view handed back is not built again; this record covers an equal view that is another
  value), [ADR-0074](ADR-0074-realm-scoped-signals.md) (what a `build` reads besides its view
  reaches it by its own schedule),
  [ADR-0405](ADR-0405-an-elements-view-independent-code-is-compiled-once.md) (what the update
  path compiles per view type)
- **Sources:** Jetpack Compose, "Strong skipping mode" (the default since Kotlin 2.0.20);
  Dioxus 0.7 `#[derive(Props)]`, which requires `PartialEq` and skips a component whose props
  compare equal; React Compiler 1.0 (automatic memoization); zortax/gui-bench `IDIOMS.md`

## Context and problem statement

A parent that rebuilds makes its children's views again. A child view that is the same
allocation is skipped (ADR-0245), but a list builds its rows from data on every build, so each
row is a new value, its element takes it, and the row's whole subtree is built again. On the
gui-bench workbench app a click on the sort header rebuilt 99 663 elements for 3 000 rows whose
contents had not changed: 237 ms on the headless profile (`examples/gui_bench_profile.rs`),
where reordering the same rows needs none of it.

`View::should_skip_rebuild` already lets a view type say that two of its values are
interchangeable, and `Memo<V>` says it by `PartialEq` for a view wrapped at the call site. A
view an author derives had no way to get this except writing the method or wrapping every use.

How does an authored view skip the rebuild of an equal view, without a wrapper at each use and
without a `PartialEq` bound on `View`?

## Decision drivers

- A list of 3 000 rows re-sorted or filtered costs the rows that changed: under 20 ms on the
  profile for a sort that changes none.
- `View` stays object-safe and carries no `PartialEq` bound: a view holding a callback or a
  child view cannot compare, and must still be a view.
- The comparison is one the author can see and state: no reflection over fields, no
  comparison the author did not write or derive.
- A skip is sound only when `build` is a function of the view and of what the framework tracks
  (signals, inherited values, state). That holds for FLUI's views by ADR-0074.

## Considered options

1. The view derives write `should_skip_rebuild` from the type's own `PartialEq`, when it has
   one.
2. An attribute on the type, `#[view(memo)]`, that asks for it.
3. `Memo::new(view)` at each use, as before.
4. A `PartialEq` bound on every view, as Dioxus puts on props.

### Option 1: from the type's `PartialEq`

- Good, because the author states equality the way Rust states it, once, on the type, and every
  use of the view skips.
- Good, because a type that cannot compare is unaffected: it does not implement `PartialEq`.
- Bad, because deriving `PartialEq` now has a second effect, and a hand-written `PartialEq`
  that ignores a field `build` reads skips a rebuild that would have differed.

### Option 2: an attribute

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

## Decision

Chosen option: 1, because equality belongs to the type and Rust already has the trait that
states it. A `PartialEq` that disagrees with `build` is a defect of that `PartialEq`, as it is
for a key of a map.

### §1 The derives resolve the comparison at the type

`#[derive(StatelessView)]` and `#[derive(StatefulView)]` write

```rust
fn should_skip_rebuild(&self, prev: &Self) -> bool {
    use flui_view::__equal::{Always as _, ByPartialEq as _};
    (&flui_view::__equal::Pair(self, prev)).equal()
}
```

`ByPartialEq` is implemented for `Pair<V>` where `V: PartialEq` and compares the two views;
`Always` is implemented for `&Pair<V>` for every `V` and answers `false`. Method lookup finds
the first before the second, so the choice is made by the compiler at the derive's type and
costs nothing where the type is not `PartialEq` (`crates/flui-view/src/view/equal.rs`). A type
with parameters compares only when its own bounds make it `PartialEq`, since the derived impl
is written for every parameter those bounds admit.

### §2 What a skip leaves alone

A skipped element keeps the view it holds and is not marked dirty; its behavior still hears
the update (`ViewUpdate::Equal`). A signal it read, an inherited value it depends on and its
own state rebuild it as before. The identity check of ADR-0245 runs first and costs no
comparison.

### §3 `Memo` and a hand-written view

`Memo<V>` stays for a view type the author does not own. A view that implements `View` by hand
writes `should_skip_rebuild` itself.

### Consequences

- Good, because the sort of 3 000 unchanged rows takes 12 to 17 ms on the profile (237 ms
  before) and a filter change 45 to 91 ms (215 to 270 ms before), once the app's row views
  derive `PartialEq`.
- Bad, because an `Rc<T>` field compares its contents, not its address, unless `T: Eq`; a row
  holding a large `Rc` of a type that is only `PartialEq` pays a deep comparison per update.
- Neutral, because a view with a callback field is not `PartialEq` and rebuilds as before; a
  parent that hands it back as the same `BoxedView` is covered by ADR-0245.

### Confirmation

`a_derived_view_skips_an_equal_rebuild_only_where_its_type_is_partial_eq` in `flui-view`
(the stateless and stateful derives, a type without `PartialEq`, a bounded and an unbounded
parameter), `a_pair_compares_by_partial_eq_only_where_the_type_has_it` beside the lookup, and
`a_parent_that_rebuilds_builds_again_only_the_rows_that_changed_or_cannot_compare` in
`flui-widgets`, which counts builds under a replaced root.
