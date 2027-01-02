# flui-view

`flui-view` is FLUI's declarative tree layer: immutable `View` values are
mounted into mutable `Element` nodes, which in turn own or connect to render
objects.

The crate uses Rust-native storage and dispatch:

- public view identity is `TypeId + Option<&dyn ViewKey>`;
- element storage is the closed `ElementKind` enum;
- `ElementId` is a generational key (the 0-based slot plus a generation) and `ViewId` a 1-based `NonZeroUsize`;
- widget-author code returns `impl IntoView`, not `Box<dyn View>`;
- multi-child slots accept `ViewSeq` (`()` / tuples up to 16 places, each a view, an `Option`, a
  `Vec` or an array / `Vec<V>` /
  `Vec<BoxedView>`);
- variable-arity reconciliation uses the keyed linear algorithm and emits
  `ReconcileEvent`s for tests and diagnostics.

## Authoring Shape

Most widget authors import the prelude, derive the `View` boilerplate, and
write the typed authoring trait implementation:

```rust,ignore
use flui_view::prelude::*;

#[derive(Clone, StatelessView)]
struct Greeting {
    name: String,
}

impl StatelessView for Greeting {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new(self.name.clone())
    }
}
```

The derive is re-exported from `flui_view::prelude`, so there is no separate
`flui_macros` import. `StatelessView::build` and `ViewState::build` both return
`impl IntoView`; the framework normalizes that into a `View` at the build call
site.

Stateful widgets use the same derive for the object-safe `View` boilerplate and
keep state in a separate `ViewState` type:

```rust,ignore
use flui_view::prelude::*;

#[derive(Clone, StatefulView)]
struct Counter {
    initial: u32,
}

struct CounterState {
    count: u32,
}

impl StatefulView for Counter {
    type State = CounterState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        CounterState { count: self.initial }
    }
}

impl ViewState<Counter> for CounterState {
    fn build(&self, _view: &Counter, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new(format!("count: {}", self.count))
    }
}
```

## Dynamic Returns

`impl IntoView` requires every branch of a `build` expression to have one hidden
return type. When branches naturally return different concrete views, box each
branch explicitly:

```rust,ignore
impl StatelessView for MaybePadded {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        if self.padded {
            Padding::new(self.child.clone()).boxed()
        } else {
            self.child.clone().boxed()
        }
    }
}
```

This is the intentional dynamic boundary. `BoxedView` implements `View`, so it
also satisfies `IntoView` through the blanket implementation.

## Children

Static heterogeneous children are a tuple-backed `ViewSeq` value, passed to the widget
directly:

```rust,ignore
let children = (
    Header::new("Inbox"),
    MessageRow::new(first),
    Footer::default(),
);
```

A one-child tuple keeps its comma, `(a,)`, and children of one type can be an array
`[a, b]`. A place holds a view, or an `Option`, a `Vec` or an array of views: what comes and goes
there leaves the state of its siblings alone. Tuple `ViewSeq` implementations are generated for arities `0..=16`. At 17+
children, `ViewSeq`'s diagnostic points to the dynamic fallback:

```rust,ignore
let children: Vec<BoxedView> = items
    .into_iter()
    .map(|item| MessageRow::new(item).boxed())
    .collect();
```

Use `Vec<V>` for homogeneous dynamic children and `Vec<BoxedView>` for
heterogeneous dynamic children.

## Keys And Reconciliation

An `ObjectKey`, `ValueKey`, `UniqueKey` or `GlobalKey` stays in the view its
element holds (`ElementNode::key`); the tree also keeps the `GlobalKey` an
element is registered under (`ElementTree::registered_global_key`). A mounted element is
updated in place only when the new view has the same type and a semantically
equal key.

The variable-arity reconciler preserves `ElementId` and state on keyed
reorders, tears down mismatched types, and emits structured `ReconcileEvent`s.
`GlobalKey` moves are routed through the same tree/reconciler machinery and
preserve state across inactive retake and active-to-active reparent paths.

## Important Modules

- `view/` - public `View`, `StatelessView`, `StatefulView`, `ViewState`,
  `RenderView`, `ConfiguredView`, `InheritedView`, `ProxyView`, `ParentDataView`, `IntoView`,
  `BoxedView`.
- `element/` - `ElementKind`, arity markers, generic element core, behavior
  dispatch, lifecycle, and render-object element adapters.
- `tree/` - slab-backed element tree, keyed reconciliation, global-key
  reparenting, and `ReconcileEvent`.
- `seq/` - `ViewSeq` tuple and `Vec` implementations.
- `key/` - `ObjectKey`, `GlobalKey`, and the lookup handle `GlobalKey` reads,
  which belongs to one binding and is active only while its UI runtime is entered.
- `binding.rs` and `owner/` - `WidgetsBinding` (build-frame coordination for
  one UI runtime), `BuildOwner`, the per-tree global-key registry, and split-borrow
  owner handles.

## Verification

For focused work in this crate:

```bash
cargo test -p flui-view --features testing --all-targets
cargo clippy -p flui-view --features testing --all-targets -- -D warnings
```
