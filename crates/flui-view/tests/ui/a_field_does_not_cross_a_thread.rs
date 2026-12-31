//! A `Model`, a `Field` and a `ReadSignal` stay on the thread of their graph: a worker writes a
//! model through its `ModelSender` (ADR-0549 §2).
use flui_view::{Field, Model, Observable, ReadSignal};

#[derive(Clone, PartialEq, Observable)]
struct Form {
    name: String,
}

fn crosses<T: Send>(_: T) {}

fn check(model: Model<Form>, field: Field<Form, String>, read: ReadSignal<String>) {
    crosses(model);
    crosses(field);
    crosses(read);
    crosses(model.detach());
}

fn main() {
    let _ = check;
}
