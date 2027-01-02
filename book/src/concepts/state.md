# State: signals, InheritedView, ValueNotifier

Flutter counterpart: `State.setState`, `InheritedWidget`, `ValueNotifier`.

FLUI has three ways state enters the tree. Application and element-local state is a
presentation-scoped signal; scope-wide data is an `InheritedView`; a controller that lives
outside the tree is a `ValueNotifier` or another `Listenable`.

## Signals

`Signal<T>` (ADR-0074) is a `Copy` handle to a value in the presentation's reactive graph. A
component makes its signals in the `#[state(..)]` of a parameter, once for the life of its element;
the body reads them, which subscribes the element; an event callback writes them through the `ctx` it
receives (ADR-0086):

```rust
use flui::prelude::*;

#[component]
fn Counter(ctx: &dyn BuildContext, #[state(ctx.signal(0))] count: Signal<u32>) -> impl IntoView {
    RawButton::new(Text::new(format!("Pressed {} times", count.get(ctx))))
        .on_pressed(move |ctx| count.update(ctx, |n| *n += 1))
}
```

The body reads signals but never writes them: its `BuildContext` is not a context a write accepts,
so a write there does not compile, and a write opened through a `WriterSource` while a build runs
is refused at run time (`SignalError::WrittenDuringBuild`). A write rebuilds exactly the elements
that read the signal. A widget that has to write from a callback with no `ctx` (one shaped `Fn()`
or `Fn(&str)`) takes a `WriterSource` from `#[state(ctx.writer_source())]`
and moves a clone into the callback, which writes through it:
`source.write(|ctx| count.set(ctx, 0))`.

A state that needs more of its life than its creation, such as `did_update_view` when the parent
gives new parameters or `dispose`, is written with the traits `#[component]` writes for you: see
[View, Element, RenderObject](view-element-render.md#view).

## `InheritedView`

Data placed higher in the tree and read from below. A descendant reads it with
`ctx.depend_on::<T, _>(…)`, which also registers the dependency, and `update_should_notify`
decides whether dependents rebuild when the data changes:

```rust
use flui::prelude::*;
use flui::view::{BoxedView, InheritedView, impl_inherited_view};

#[derive(Clone)]
struct Accent {
    color: Color,
    child: BoxedView,
}

impl InheritedView for Accent {
    type Data = Color;

    fn data(&self) -> &Color {
        &self.color
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        self.color != old.color
    }
}

impl_inherited_view!(Accent);

#[component]
fn Swatch(ctx: &dyn BuildContext) -> impl IntoView {
    let color = ctx.depend_on::<Accent, _>(|accent| *accent.data()).unwrap_or(Color::BLACK);
    Text::new(format!("{color:?}"))
}

let tree = Accent { color: Color::rgb(0, 120, 215), child: BoxedView::new(Swatch.into_view()) };
# let _ = tree;
```

## `ValueNotifier`

A `ChangeNotifier` that holds a single value and notifies its listeners when the value changes.
It suits state observed from outside the view tree, or shared across more than one subtree
without an `InheritedView`:

```rust
use std::cell::Cell;
use std::rc::Rc;
use flui::foundation::ValueNotifier;

let mut volume = ValueNotifier::new(50_u8);
let heard = Rc::new(Cell::new(0));
let seen = Rc::clone(&heard);
let _subscription = volume.listen(Rc::new(move || seen.set(seen.get() + 1)));

volume.set_value(60);
assert_eq!(*volume, 60);
assert_eq!(heard.get(), 1);
```
