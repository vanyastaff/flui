# Adding state

Flutter counterpart: `StatefulWidget`, `State`, `setState`.

A view whose content changes keeps its changing part in a state: a parameter marked
`#[state(..)]`, whose expression makes the value once, when the view first appears. The notes
screen keeps its notes in a signal and adds one each time the button is pressed:

```rust
use flui::prelude::*;

#[component]
fn NotesScreen(
    ctx: &dyn BuildContext,
    #[state(ctx.signal(Vec::new()))] notes: Signal<Vec<String>>,
) -> impl IntoView {
    let titles = notes.get(ctx);
    Column::new((
        Text::new(format!("Notes: {}", titles.len())),
        Column::new(titles.into_iter().map(Text::new).collect::<Vec<Text>>()),
        RawButton::new(Text::new("Add note")).on_pressed(move |ctx| {
            notes.update(ctx, |list| {
                let title = format!("Note {}", list.len() + 1);
                list.push(title);
            })
        }),
    ))
}

# use flui::testing::{Tester, find, matcher::exists};
# let mut t = Tester::mount(NotesScreen);
# t.expect(&find::text("Notes: 0"), exists());
# t.tap(&find::button("Add note"));
# t.tap(&find::button("Add note"));
# t.expect(&find::text("Notes: 2"), exists());
# t.expect(&find::text("Note 2"), exists());
```

- The state is the view's own, so whoever shows the screen writes `NotesScreen` and passes nothing.
  The expression makes the signal through `ctx`; `ctx.signal` is not available in the body.
- The body reads the signal with `get(ctx)`. The read subscribes this view, so a write rebuilds
  it and nothing else.
- The button's callback receives a `ctx` and writes through it with `update`, returning the
  write's `Result`, so the button logs a refused write. The body gets no context a write
  accepts, so a write there does not compile.
- A `Signal` is a `Copy` handle, so the callback captures its own copy with `move`.

[State](../concepts/state.md) covers the other forms of state: data shared down the tree with an
`InheritedView`, and a `ValueNotifier` that code outside the tree listens to.

Next, [Handling input](input.md) lets the user name each note.
