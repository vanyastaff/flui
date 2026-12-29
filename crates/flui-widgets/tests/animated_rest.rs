//! Where an implicit animation of a length comes to rest: within half a
//! device pixel of the presentation it moves on (ADR-0415 §2, §3).

use std::time::Duration;

use flui_animation::SpringDescription;
use flui_objects::RenderContainer;
use flui_rendering::layout::Mounted;
use flui_testing::scenario::{FRAME, TestWindow, Tester, WindowSpec};
use flui_view::IntoView;
use flui_widgets::{AnimatedContainer, Center, MotionBuilder};

/// A critically damped spring at `ω = 10`.
fn spring() -> SpringDescription {
    SpringDescription::with_damping_ratio(1.0, 100.0, 1.0).expect("admitted spring")
}

fn container(width: f64) -> impl IntoView {
    Center::new().child(
        AnimatedContainer::new()
            .width(width)
            .height(10.0)
            .spring(spring()),
    )
}

/// An `AnimatedContainer`'s width springs from 0 to 100 on a presentation at
/// three device pixels per logical pixel, with no widget passing the ratio.
/// It rests within `0.5 / 3` logical pixels: its Hermite transition starts at
/// about 0.867 s, where `100 · (1 + 10t) · e^(-10t) = 1/6`, and reaches the
/// exact target 0.1 s later. Measured in 16 ms frames, the width reaches 100
/// after 976 ms at ratio 3, 928 ms at ratio 2 and 864 ms at ratio 1, so the
/// window below holds only the ratio-3 rest.
#[test]
fn an_animated_width_rests_within_half_a_device_pixel_of_its_presentation() {
    let mut t = Tester::mount_in(container(0.0), TestWindow::new(WindowSpec::phone()));
    t.replace_root(container(100.0));
    let mut elapsed = Duration::ZERO;
    let width = |t: &mut Tester<_>| {
        t.frame()
            .only::<Mounted<RenderContainer>>()
            .expect("one box")
            .size
            .expect("laid out")
            .width
    };
    while width(&mut t) != 100.0 {
        assert!(elapsed < Duration::from_secs(3), "the spring comes to rest");
        t.pump();
        elapsed += FRAME;
    }
    assert!(
        (Duration::from_millis(950)..=Duration::from_millis(1000)).contains(&elapsed),
        "the width reaches its target {elapsed:?} after the change"
    );
    t.finish();
}
