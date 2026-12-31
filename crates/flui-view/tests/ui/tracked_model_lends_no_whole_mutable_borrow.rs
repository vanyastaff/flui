//! A model under a write lends a field mutably only through its `FieldOf`, which marks it: there
//! is no `DerefMut`, so no field changes unmarked (ADR-0549 §2).
use flui_view::prelude::*;
use flui_view::{Model, Observable};

#[derive(Clone, PartialEq, Observable)]
struct Form {
    name: String,
}

fn write(form: Model<Form>, ctx: &mut EventContext<'_>) {
    let _ = form.update(ctx, |tracked| tracked.name.push('x'));
}

fn main() {
    let _ = write;
}
