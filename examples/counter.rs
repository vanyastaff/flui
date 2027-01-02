//! Counter — the minimal FLUI "hello world": one piece of state and a button
//! that updates it. This is the exact `CounterView`
//! `flui create` generates for the `counter` template
//! (`crates/flui-cli/src/templates/counter.rs`'s `LIB` constant) — kept in
//! sync deliberately, so this example and the generated project never drift
//! apart.
//!
//! The count is a `Signal`: made once by `#[state(..)]`, read in the body (which
//! rebuilds this view when it changes), and written by the button's press,
//! whose callback receives the `ctx` a write needs. The body has no `ctx` to
//! write with.
//!
//! Run with: cargo run --example counter

use flui::prelude::*;
use flui::widgets::SafeArea;

#[component]
fn CounterView(
    ctx: &dyn BuildContext,
    #[state(ctx.signal(0))] count: Signal<usize>,
) -> impl IntoView {
    SafeArea::new(
        Center::new().child(
            Column::new((
                Text::new("You have pushed the button this many times:"),
                SizedBox::height(16.0),
                Text::new(count.get(ctx).to_string()),
                SizedBox::height(16.0),
                RawButton::new(Text::new("Increment"))
                    .on_pressed(move |ctx| count.update(ctx, |n| *n += 1)),
            ))
            .main_axis_alignment(MainAxisAlignment::Center),
        ),
    )
}

fn main() -> Result<(), LaunchError> {
    run_app(CounterView)
}
