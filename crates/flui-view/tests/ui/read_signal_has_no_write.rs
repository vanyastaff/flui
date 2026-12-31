//! A `ReadSignal` reads a value and has no write: a widget given one cannot change it
//! (ADR-0549 §2).
use flui_view::prelude::*;
use flui_view::{Observable, ReadSignal, Reactive};

#[derive(Clone, PartialEq, Observable)]
struct Form {
    name: String,
}

fn write(input: ReadSignal<String>, ctx: &mut EventContext<'_>) {
    let _ = input.set(ctx, String::new());
}

fn main() {
    let graph = Reactive::new();
    let form = graph.model(Form { name: String::new() });
    let _ = write;
    let _: ReadSignal<String> = form.name().into();
}
