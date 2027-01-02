//! `Never` is genuinely uninhabited: an empty `match` over it is exhaustive, and constructing a
//! value of `Never` fails to compile.

fn exhaustive_empty_match(never: flui_foundation::Never) -> ! {
    match never {}
}

fn main() {
    let _ = exhaustive_empty_match as fn(flui_foundation::Never) -> !;
    let _impossible = flui_foundation::Never;
}

