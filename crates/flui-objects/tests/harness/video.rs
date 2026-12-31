//! Rows of [`RenderVideo`]: the place of a picture the system shows, over a stand-in that a frame
//! shows where it cannot show the picture (ADR-0604 §6).

use flui_foundation::geometry::{Rect, Size};
use flui_foundation::{IdMint, NativeViewId};
use flui_layer::Layer;
use flui_objects::{RenderColoredBox, RenderSemanticsAnnotations, RenderVideo, SubtreeAnchor};
use flui_painting::{Alignment, BoxFit, DrawOp};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::layout::Mounted;
use flui_rendering::testing::{FrameRun, Probe, RenderTester, box_node};

use super::{annotated, configure, labelled, loose};

/// Twice as wide as it is high.
const FILM: Size = Size::new(400.0, 200.0);

fn a_view() -> NativeViewId {
    IdMint::new().next().expect("a fresh mint issues")
}

fn video(fit: BoxFit, alignment: Alignment) -> RenderVideo {
    RenderVideo::new(SubtreeAnchor::new(), fit, alignment).picture(Some(FILM))
}

fn plain() -> RenderVideo {
    video(BoxFit::Contain, Alignment::CENTER)
}

fn mounted(video: RenderVideo, room: BoxConstraints) -> FrameRun {
    let stand_in = RenderSemanticsAnnotations::from_configuration(labelled("stand-in"));
    let stand_in = annotated(stand_in.with_container(true)).label("stand-in");
    let ink = box_node(RenderColoredBox::red(10.0, 10.0)).label("ink");
    let video = box_node(Mounted::new(video)).label("video");
    RenderTester::mount(video.child(stand_in.child(ink)))
        .with_constraints(room)
        .with_semantics_enabled()
        .run_frame()
}

fn size_in(video: RenderVideo, room: BoxConstraints) -> Size {
    let run = mounted(video, room);
    let size = run.owner().box_size(run.id("video"));
    size.expect("the video is laid out")
}

/// The box has the proportion of the picture wherever its room lets it, before the size of the
/// picture is known that of most films, and a size in any room.
pub(super) fn harness_video_has_the_proportion_of_its_picture() {
    assert_eq!(size_in(plain(), loose(200.0)), Size::new(200.0, 100.0));
    let low = BoxConstraints::new(0.0, 200.0, 0.0, 40.0);
    assert_eq!(size_in(plain(), low), Size::new(80.0, 40.0));
    let open = BoxConstraints::new(0.0, f64::INFINITY, 0.0, f64::INFINITY);
    assert_eq!(size_in(plain(), open), FILM);
    let square = BoxConstraints::tight(Size::new(90.0, 90.0));
    assert_eq!(size_in(plain(), square), Size::new(90.0, 90.0));

    let unknown = || plain().picture(None);
    assert_eq!(size_in(unknown(), loose(160.0)), Size::new(160.0, 90.0));
    assert_eq!(size_in(unknown(), open), Size::new(320.0, 180.0));
    let nothing = plain().picture(Some(Size::ZERO));
    assert_eq!(size_in(nothing, loose(160.0)), Size::ZERO);
}

/// What the frame draws, in order: the stand-in, and the view with its place and what cuts both.
fn drawn(run: &FrameRun) -> Vec<(bool, Rect)> {
    let tree = run.layer_tree().expect("a painted frame");
    let mut drawn = Vec::new();
    for (_, node) in tree.iter() {
        let Layer::Picture(picture) = node.layer() else {
            continue;
        };
        for command in picture.picture() {
            match &command.op {
                DrawOp::Rect { rect, .. } => drawn.push((false, *rect)),
                DrawOp::NativeView { dst, .. } => drawn.push((true, *dst)),
                _ => {}
            }
        }
    }
    drawn
}

/// In a box of another proportion the picture is whole or fills it, and lies where it is told to.
pub(super) fn harness_video_puts_its_picture_where_the_fit_says() {
    let square = || BoxConstraints::tight(Size::new(100.0, 100.0));
    let stand_in = (false, Rect::from_xywh(0.0, 0.0, 100.0, 100.0));
    assert_eq!(
        drawn(&mounted(plain(), square())),
        [stand_in],
        "no view yet"
    );
    for (fit, alignment, place) in [
        (
            BoxFit::Contain,
            Alignment::CENTER,
            Rect::from_xywh(0.0, 25.0, 100.0, 50.0),
        ),
        (
            BoxFit::Contain,
            Alignment::TOP_LEFT,
            Rect::from_xywh(0.0, 0.0, 100.0, 50.0),
        ),
        (
            BoxFit::Cover,
            Alignment::CENTER,
            Rect::from_xywh(-50.0, 0.0, 200.0, 100.0),
        ),
        (
            BoxFit::Cover,
            Alignment::TOP_LEFT,
            Rect::from_xywh(0.0, 0.0, 200.0, 100.0),
        ),
        (
            BoxFit::Fill,
            Alignment::CENTER,
            Rect::from_xywh(0.0, 0.0, 100.0, 100.0),
        ),
        (
            BoxFit::None,
            Alignment::CENTER,
            Rect::from_xywh(-150.0, -50.0, 400.0, 200.0),
        ),
    ] {
        let run = mounted(video(fit, alignment).showing(Some(a_view())), square());
        assert_eq!(
            drawn(&run),
            [stand_in, (true, place)],
            "{fit:?} {alignment:?}"
        );
        let holes = run.owner().input_regions().len();
        assert_eq!(holes, 0, "a picture takes no press");
    }
}

/// The stand-in takes a press and speaks until the user sees the picture, and the box is hit as a
/// whole all the time.
pub(super) fn harness_video_hides_its_stand_in_as_it_is_seen() {
    let mut run = mounted(plain(), loose(200.0));
    let (id, ink) = (run.id("video"), run.id("ink"));
    let speaks = |run: &FrameRun| {
        let owner = run.owner().semantics_owner().expect("semantics is enabled");
        let stand_in = run.id("stand-in").into();
        owner.tree().find_by_accessibility_id(stand_in).is_some()
    };
    assert_eq!((run.hit_first(5.0, 5.0), speaks(&run)), (Some(ink), true));
    configure(&mut run, id, plain().showing(Some(a_view())));
    run.pump();
    assert_eq!((run.hit_first(5.0, 5.0), speaks(&run)), (Some(ink), true));
    configure(&mut run, id, plain().showing(Some(a_view())).seen(true));
    run.pump();
    assert_eq!((run.hit_first(5.0, 5.0), speaks(&run)), (Some(id), false));
}
