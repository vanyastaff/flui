---
name: flui-views
description: Write FLUI views in the forms the framework expects, with #[component] functions, signals created in #[state(..)], Text, layout widgets, navigation through Router and PageHandle, and semantics labels. Use when adding or changing a screen, a widget, state, navigation or a dialog in a FLUI application.
---

# Writing FLUI views

A FLUI view is a function marked `#[component]`: its parameters are the view's fields. The
framework turns views into elements and render objects; an application writes views only.

## Views and their state

```rust
use flui::prelude::*;

#[component]
fn Greeting(name: &str) -> impl IntoView {
    Text::new(format!("Hello, {name}"))
}

#[component]
fn Counter(ctx: &dyn BuildContext, #[state(ctx.signal(0))] count: Signal<u32>) -> impl IntoView {
    Column::new((
        Greeting { name: "FLUI".to_owned() },
        RawButton::new(Text::new(format!("Pressed {} times", count.get(ctx))))
            .on_pressed(move |ctx| count.update(ctx, |n| *n += 1)),
    ))
}
```

The attribute makes a struct of the function: show a view as `Counter` or
`Greeting { name: .. }`. A `&str` parameter is a `String` field, `&[T]` a `Vec<T>`, `&T` a `T`. A
parameter marked `#[state(..)]` is state, made once when the view mounts; the parent does not give
it. Mark a list row's key `#[view(key)]`. For `did_update_view` or `dispose`, write the traits by
hand: `StatefulView` with `create_state`, and `ViewState`.

## Rules

- **State is born bound.** Signals and capability handles are created in `#[state(..)]`, or in
  `create_state`, through `ctx`. Do not keep an `Option` field that a later hook fills.
- **The body reads, callbacks write.** `count.get(ctx)` in the body subscribes the element; a
  write in the body is refused, by the compiler in the usual shape and at run time otherwise. A
  callback writes through the `ctx` it receives. A write rebuilds only the elements that read
  the signal.
- **A view that derives `PartialEq` compares everything its `build` reads.** A shared cell
  (`Rc<RefCell<_>>`) in a view shows stale content; read such a value through a signal.
- **Children are a tuple.** A place of it holds a view, `show.then(|| view)`, an `Option` or a
  `Vec`: `Column::new((header, error.map(Text::new), rows))`. Do not fill a `Vec<BoxedView>` by
  hand. An item that moves within a list has a key.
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
