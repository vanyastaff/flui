//! A field opened to a call is of a type a call can write, is bounded by a value of that type, and stands in an
//! intent that can be copied, since a call sets it in a copy.
use flui_sdk::widgets::Intent;

#[derive(Clone)]
struct Product;

#[derive(Clone, Intent)]
struct Replace {
    #[argument]
    product: Product,
}

#[derive(Clone, Intent)]
struct Mute {
    #[argument(least = false)]
    quiet: bool,
}

#[derive(Intent)]
struct Add {
    #[argument]
    count: u32,
}

fn main() {}
