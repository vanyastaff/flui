//! A recomputation reassembles a tree in process: a scenario over any connection, which a device
//! runs too, has no frame to compute whole.

use flui_protocol::client::Connection;
use flui_testing::scenario::Tester;

fn recomputes<C: Connection>(t: &mut Tester<C>) {
    let _held = t.recompute();
    let _answered = t.try_recompute();
}

fn main() {}
