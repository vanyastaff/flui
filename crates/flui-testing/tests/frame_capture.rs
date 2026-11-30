//! A frame's capture (ADR-0406 §2).

use flui_testing::frame::Seam;
use flui_testing::scenario::Tester;
use flui_widgets::{Center, Opacity, Padding, RepaintBoundary, SizedBox, Text};

#[test]
fn show_a_capture() {
    let mut t = Tester::mount(
        Center::new().child(
            Opacity::new(0.5)
                .child(RepaintBoundary::new().child(Padding::all(10.0).child(Text::new("Hello")))),
        ),
    );
    let capture = t.frame().capture();
    for seam in capture.seams() {
        println!("== {seam}\n{}", capture.record(*seam).unwrap());
    }
    let _ = (SizedBox::new(1.0, 1.0), Seam::Build);
}
