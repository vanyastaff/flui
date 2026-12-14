//! A spring that is not well formed cannot be written down: SpringDescription has no public literal.

fn main() {
    use flui_animation::SpringDescription;

    let spring = SpringDescription { omega: 10.0, zeta: -1.0 };
}
