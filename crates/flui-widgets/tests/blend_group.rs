//! [`BlendGroup`] and [`Mask`] as an application mounts them: what a frame that changes the group
//! paints, and what the mask is laid out as.

use flui_foundation::geometry::Size;
use flui_objects::{RenderBlendGroup, RenderDecoratedBox, RenderMask};
use flui_painting::paint::BlendMode;
use flui_painting::styling::Color;
use flui_rendering::layout::Mounted;
use flui_testing::scenario::Tester;
use flui_view::prelude::*;
use flui_widgets::{BlendGroup, Center, ColoredBox, Mask, SizedBox};

fn ink(color: Color) -> impl IntoView {
    SizedBox::new(40.0, 20.0).child(ColoredBox::new(color))
}

fn painted(t: &mut Tester) -> u64 {
    t.frame().report().pipeline.nodes_painted
}

fn opacity_layers(t: &mut Tester) -> usize {
    let frame = t.frame();
    frame
        .layers()
        .kinds()
        .filter(|kind| *kind == "Opacity")
        .count()
}

/// Another mode or opacity is one update of the group's layer: neither the child nor the group's own
/// node paints, where a new colour of the child does.
#[test]
fn a_blend_mode_change_does_not_repaint_the_child() {
    let shown = |mode: BlendMode, opacity: f64, color: Color| {
        Center::new().child(BlendGroup::new(mode).opacity(opacity).child(ink(color)))
    };
    let mut t = Tester::mount(shown(BlendMode::Multiply, 1.0, Color::RED));
    assert_eq!(opacity_layers(&mut t), 1);
    for (mode, opacity) in [
        (BlendMode::Screen, 1.0),
        (BlendMode::Screen, 0.5),
        (BlendMode::SrcOver, 1.0),
        (BlendMode::Overlay, 0.25),
    ] {
        t.replace_root(shown(mode, opacity, Color::RED));
        assert_eq!(painted(&mut t), 0, "{mode:?} at {opacity}");
        assert_eq!(opacity_layers(&mut t), 1, "{mode:?} at {opacity}");
        let states = t.frame().read_all::<Mounted<RenderBlendGroup>, _>(|group| {
            (
                group.configuration().blend_mode(),
                group.configuration().opacity(),
            )
        });
        let [(_, state)] = &states[..] else {
            panic!("one group is mounted: {states:?}");
        };
        assert_eq!(*state, (mode, opacity));
    }
    t.replace_root(shown(BlendMode::Overlay, 0.25, Color::BLUE));
    assert!(painted(&mut t) > 0, "a new colour");
    t.finish();
}

/// The mask is laid out at the content's size, whatever its own is; a mask of nothing to show mounts
/// neither of the two.
#[test]
fn a_mask_is_laid_out_at_the_size_of_its_child() {
    let mut t = Tester::mount(
        Center::new().child(
            Mask::new(SizedBox::new(500.0, 1.0).child(ColoredBox::new(Color::BLACK)))
                .child(ink(Color::RED)),
        ),
    );
    let mut frame = t.frame();
    let size = Some(Size::new(40.0, 20.0));
    let mask = frame
        .only::<Mounted<RenderMask>>()
        .expect("one mask is mounted");
    assert_eq!(mask.size, size);
    let boxes = frame.read_all::<Mounted<RenderDecoratedBox>, _>(|_| ());
    assert_eq!(boxes.len(), 2, "the content and the mask");
    for (geometry, ()) in boxes {
        assert_eq!(geometry.size, size);
    }
    t.replace_root(Center::new().child(Mask::new(ink(Color::BLACK))));
    let mut frame = t.frame();
    assert_eq!(
        frame
            .read_all::<Mounted<RenderDecoratedBox>, _>(|_| ())
            .len(),
        0
    );
    t.finish();
}
