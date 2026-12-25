//! [`ColorFiltered`] and [`ImageFiltered`] as an application mounts them: what a frame that changes
//! the filter paints, and what the child keeps.

use flui_foundation::TextDirection;
use flui_foundation::geometry::Size;
use flui_objects::{RenderColorFiltered, RenderImageFiltered};
use flui_painting::paint::{ColorFilter, FilterLength, ImageFilter};
use flui_painting::styling::Color;
use flui_painting::{Alignment, AlignmentDirectional};
use flui_rendering::layout::Mounted;
use flui_testing::scenario::Tester;
use flui_view::prelude::*;
use flui_view::{BoxedView, ViewExt};
use flui_widgets::{Center, ColorFiltered, ColoredBox, Directionality, ImageFiltered, SizedBox};

/// A box of ink for a filter to change, in the middle of the window.
fn ink() -> impl IntoView {
    SizedBox::new(40.0, 20.0).child(ColoredBox::new(Color::RED))
}

fn blurred(sigma: f64) -> ImageFiltered {
    ImageFiltered::new(ImageFilter::blur(FilterLength::new(sigma))).child(ink())
}

/// Nodes the last frame painted, and the kinds of its filter layers.
fn drawn(t: &mut Tester) -> (u64, Vec<&'static str>) {
    let frame = t.frame();
    let filters = frame
        .layers()
        .kinds()
        .filter(|kind| kind.ends_with("Filter"))
        .collect();
    (frame.report().pipeline.nodes_painted, filters)
}

/// A new filter is one update of its layer: neither the child nor the filter's own node paints,
/// where a new colour of the child does.
#[test]
fn a_new_filter_is_drawn_without_a_paint() {
    let tinted = |filter: ColorFilter, color: Color| -> BoxedView {
        Center::new()
            .child(ColorFiltered::new(filter).child(ColoredBox::new(color)))
            .boxed()
    };
    let blurred = |sigma: f64, color: Color| -> BoxedView {
        let blur = ImageFilter::blur(FilterLength::new(sigma));
        Center::new()
            .child(ImageFiltered::new(blur).child(ColoredBox::new(color)))
            .boxed()
    };
    let (gray, sepia) = (ColorFilter::grayscale(), ColorFilter::sepia());
    for (case, [first, filtered, recoloured], kind) in [
        (
            "a colour filter",
            [
                tinted(gray, Color::RED),
                tinted(sepia, Color::RED),
                tinted(sepia, Color::BLUE),
            ],
            "ColorFilter",
        ),
        // Both reach within one step.
        (
            "a blur",
            [
                blurred(2.0, Color::RED),
                blurred(2.1, Color::RED),
                blurred(2.1, Color::BLUE),
            ],
            "ImageFilter",
        ),
    ] {
        let mut t = Tester::mount(first);
        assert_eq!(drawn(&mut t).1, [kind], "{case}");
        t.replace_root(filtered);
        assert_eq!(drawn(&mut t), (0, vec![kind]), "{case}: a new filter");
        t.replace_root(recoloured);
        assert!(drawn(&mut t).0 > 0, "{case}: a new colour");
        t.finish();
    }
}

/// Switched off, the filter's layer is gone and its child stays the one it was; switched on, the
/// filter that came meanwhile is the one drawn.
#[test]
fn a_filter_switched_off_leaves_its_child_as_it_is() {
    let shown = |sigma: f64, enabled: bool| Center::new().child(blurred(sigma).enabled(enabled));
    let mut t = Tester::mount(shown(2.0, true));
    assert_eq!(drawn(&mut t).1, ["ImageFilter"]);
    for (sigma, enabled, filters) in [
        (2.0, false, vec![]),
        (5.0, false, vec![]),
        (5.0, true, vec!["ImageFilter"]),
    ] {
        t.replace_root(shown(sigma, enabled));
        let created = t.frame().report().probes.render_objects_created;
        assert_eq!(created, 0, "blur {sigma}, enabled: {enabled}");
        assert_eq!(drawn(&mut t).1, filters, "blur {sigma}, enabled: {enabled}");
    }
    let states = t
        .frame()
        .read_all::<Mounted<RenderImageFiltered>, _>(|filtered| {
            (
                filtered.configuration().filter().clone(),
                filtered.configuration().enabled(),
            )
        });
    let [(_, state)] = &states[..] else {
        panic!("one filter is mounted: {states:?}");
    };
    assert_eq!(*state, (ImageFilter::blur(FilterLength::new(5.0)), true));
    t.finish();
}

/// A rebuild that says the filter anew, with an equal value, keeps the one the layers share.
#[test]
fn an_equal_filter_is_kept_across_a_rebuild() {
    let held = |t: &mut Tester| {
        let image = t
            .frame()
            .read_all::<Mounted<RenderImageFiltered>, _>(|filtered| {
                std::ptr::from_ref(filtered.configuration().filter()).addr()
            });
        let color = t
            .frame()
            .read_all::<Mounted<RenderColorFiltered>, _>(|filtered| {
                std::ptr::from_ref(filtered.configuration().filter()).addr()
            });
        (image[0].1, color[0].1)
    };
    let shown = |sigma: f64, filter: ColorFilter, enabled: bool| {
        Center::new().child(
            ColorFiltered::new(filter).child(
                ImageFiltered::new(ImageFilter::blur(FilterLength::new(sigma)))
                    .enabled(enabled)
                    .child(ink()),
            ),
        )
    };
    let mut t = Tester::mount(shown(2.0, ColorFilter::sepia(), true));
    let first = held(&mut t);
    t.replace_root(shown(2.0, ColorFilter::sepia(), false));
    assert_eq!(held(&mut t), first, "equal filters");
    t.replace_root(shown(3.0, ColorFilter::invert(), false));
    let other = held(&mut t);
    assert!(
        other.0 != first.0 && other.1 != first.1,
        "filters of another value"
    );
    t.finish();
}

/// A filter takes the size of its child, not of what it spills, and a directional alignment is the
/// side the ambient direction names.
#[test]
fn a_filter_takes_the_box_of_its_child_and_the_ambient_direction() {
    let shown = |direction: TextDirection| {
        Center::new().child(Directionality::new(
            direction,
            ColorFiltered::new(ColorFilter::grayscale())
                .child(blurred(3.0).alignment(AlignmentDirectional::TOP_START)),
        ))
    };
    let mut t = Tester::mount(shown(TextDirection::Ltr));
    for (direction, start) in [
        (TextDirection::Ltr, Alignment::TOP_LEFT),
        (TextDirection::Rtl, Alignment::TOP_RIGHT),
    ] {
        t.replace_root(shown(direction));
        let mut frame = t.frame();
        let tinted = frame
            .only::<Mounted<RenderColorFiltered>>()
            .expect("one colour filter is mounted");
        assert_eq!(tinted.size, Some(Size::new(40.0, 20.0)), "{direction:?}");
        let [(geometry, alignment)] = &frame
            .read_all::<Mounted<RenderImageFiltered>, _>(|node| node.configuration().alignment())[..]
        else {
            panic!("one image filter is mounted");
        };
        assert_eq!(geometry.size, Some(Size::new(40.0, 20.0)), "{direction:?}");
        assert_eq!(*alignment, start, "{direction:?}");
    }
    t.finish();
}
