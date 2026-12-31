//! `Observable` compares each field of the old value with the new one: a field whose type has no
//! `PartialEq` is reported at that field, unless it is marked `#[observable(uncompared)]`.
use flui_view::Observable;

#[derive(Clone)]
struct Handle;

#[derive(Clone, Observable)]
struct Shared {
    count: u32,
    handle: Handle,
}

#[derive(Clone, Observable)]
struct Marked {
    count: u32,
    #[observable(uncompared)]
    handle: Handle,
}

fn main() {}
