//! A scenario settles, or freezes a frame, on a clock the test moves: over any connection, which
//! a device on the wall's clock runs too, it cannot.

use std::time::Duration;

use flui_protocol::client::Connection;
use flui_testing::scenario::Tester;

fn settles<C: Connection>(t: &mut Tester<C>) {
    let _settled = t.settle();
    let _tried = t.try_settle();
    let _frozen = t.freeze_at(Duration::ZERO);
}

fn main() {}
