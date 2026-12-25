---
name: flui-views
description: Write FLUI views in the forms the framework expects, with StatelessView and StatefulView, signals created in create_state, Text, layout widgets, navigation through Router and PageHandle, and semantics labels. Use when adding or changing a screen, a widget, state, navigation or a dialog in a FLUI application.
---

# Writing FLUI views

A FLUI view is a struct with a `build` method, as a Flutter widget is. The framework turns
views into elements and render objects; an application writes views only.

## Stateless and stateful views

```rust
use flui::prelude::*;

#[derive(Clone, StatelessView)]
struct Greeting {
    name: String,
}

impl StatelessView for Greeting {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new(format!("Hello, {}", self.name))
    }
}

#[derive(Clone, StatefulView)]
struct Counter;

struct CounterState {
    count: Signal<u32>,
}

impl StatefulView for Counter {
    type State = CounterState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> CounterState {
        CounterState { count: ctx.signal(0) }
    }
}

impl ViewState<Counter> for CounterState {
    fn build(&self, _view: &Counter, ctx: &dyn BuildContext) -> impl IntoView {
        let count = self.count;
        RawButton::new(Text::new(format!("Pressed {} times", count.get(ctx))))
            .on_pressed(move |ctx| count.update(ctx, |n| *n += 1))
    }
}
```

## Rules

- **State is born bound.** Signals and capability handles are created in `create_state`
  through its `ctx`. Do not keep an `Option` field that a later hook fills.
- **`build` reads, callbacks write.** `count.get(ctx)` in `build` subscribes the element; a
  write in `build` is refused, by the compiler in the usual shape and at run time otherwise. A
  callback writes through the `ctx` it receives. A write rebuilds only the elements that read
  the signal.
- **A view that derives `PartialEq` compares everything its `build` reads.** A shared cell
  (`Rc<RefCell<_>>`) in a view shows stale content; read such a value through a signal.
- **Text.** `Text::new` and `Text::rich` take the ambient text style, the text scale and
  selection. A `RichText` takes none of them: do not build one yourself.
- **Navigation.** Screens are a `#[derive(Routable)]` enum, and a `Router` over it is handed to
  `WidgetsApp::router` (or `MaterialApp::router`). A page resolves `Router::<R>::of(ctx)` or `PageHandle::of(ctx)`
  in `build` and moves the handle into the callback. A dialog or a menu is a `PopupRoute`
  pushed with `PageHandle::push_popup`.
- **Platform conventions** come from `PlatformConvention::of(ctx)`, never from the build
  machine's platform.
- **Name every control** a user or a test acts on: a button's text is its name; an icon
  button or a custom control gets `Semantics::label`. An unnamed control cannot be found by a
  test, an agent or a screen reader.
- **No bare `unwrap()`.** Use `expect("BUG: <invariant>")` for an invariant and `?` with a
  typed error for a failure.
- Check a view with a scenario (the `flui-tests` skill) and, in an application, while it
  runs (the `flui-drive` skill).

More: the [FLUI book](https://github.com/vanyastaff/flui/tree/main/book/src), its
[state](https://github.com/vanyastaff/flui/blob/main/book/src/concepts/state.md) and
[navigation](https://github.com/vanyastaff/flui/blob/main/book/src/tutorial/navigation.md)
chapters, and the [widget catalog](https://github.com/vanyastaff/flui/blob/main/book/src/widgets/catalog.md).
