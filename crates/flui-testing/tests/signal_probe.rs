//! [`SignalProbe`] reads the signal of the window its view is mounted in now.

use flui_painting::styling::Color;
use flui_protocol::geometry::LogicalPoint;
use flui_testing::fixture::{ProbeSignals, SignalProbe};
use flui_testing::scenario::gesture::tap_at;
use flui_testing::scenario::{TestWindow, Tester};
use flui_view::prelude::*;
use flui_widgets::{ColoredBox, GestureDetector};

/// A probe mounted a second time reads and writes the signal of the second window, not the one the
/// first window released.
#[test]
fn a_probe_mounted_again_follows_its_new_window() {
    let probe = SignalProbe::new(|ProbeSignals { count, .. }| {
        GestureDetector::new()
            .on_tap(move |ctx| count.update(ctx, |value| *value += 1))
            .child(ColoredBox::new(Color::WHITE))
    });
    for mount in 1..=2 {
        let mut t = Tester::mount_unobserved(probe.view(), TestWindow::default());
        assert_eq!(probe.value(), Ok(0), "mount {mount}: a signal of its own");
        t.perform(&tap_at(LogicalPoint::new(50.0, 50.0)));
        t.pump();
        assert_eq!(probe.value(), Ok(1), "mount {mount}");
        t.finish();
    }
}
