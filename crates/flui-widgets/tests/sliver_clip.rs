//! `SliverClipRect` and `SliverClipRRect` behind a pinned header: the clip a scroll view's
//! content gets keeps its leading edge at the header's trailing edge as the content scrolls
//! under the header, whichever kind of pinned header it follows.

use flui_foundation::geometry::{RRect, Radius, Rect, Size};
use flui_objects::{
    ClipOverlapBehavior, RenderSliverClip, RenderSliverClipRRect, RenderSliverClipRect,
    SliverClipGeometry,
};
use flui_painting::paint::Clip;
use flui_painting::styling::{BorderRadius, Color};
use flui_rendering::layout::Mounted;
use flui_rendering::protocol::SliverProtocol;
use flui_rendering::traits::RenderObject;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{Tester, find};
use flui_view::element::SliverPersistentHeaderDelegate;
use flui_view::{BoxedView, IntoView, ViewExt};
use flui_widgets::{
    ColoredBox, CustomScrollView, PinnedHeaderSliver, ScrollController, ScrollView, SizedBox,
    SliverClipRRect, SliverClipRect, SliverPersistentHeader, SliverToBoxAdapter, Text,
};

/// The window the scroll view fills.
const WINDOW: Size = Size::new(300.0, 400.0);
/// The header's extent.
const HEADER: f64 = 40.0;
/// The extent of the clipped content.
const CONTENT: f64 = 200.0;

/// A pinned persistent header [`HEADER`] long at both extents.
struct FixedHeader;

impl SliverPersistentHeaderDelegate for FixedHeader {
    fn build(
        &self,
        _ctx: &dyn flui_view::BuildContext,
        _shrink_offset: f64,
        _overlaps_content: bool,
    ) -> BoxedView {
        header_box()
    }

    fn min_extent(&self) -> f64 {
        HEADER
    }

    fn max_extent(&self) -> f64 {
        HEADER
    }
}

/// The box a header shows, [`HEADER`] long and labelled `Header`.
fn header_box() -> BoxedView {
    SizedBox::new(WINDOW.width, HEADER)
        .child(Text::new("Header"))
        .into_view()
        .boxed()
}

/// A pinned header under test.
#[derive(Clone, Copy, Debug)]
enum Header {
    /// A `SliverPersistentHeader` pinned, its extents from its delegate.
    Persistent,
    /// A `PinnedHeaderSliver`, its extent its child's.
    ChildSized,
}

impl Header {
    fn sliver(self) -> BoxedView {
        match self {
            Self::Persistent => SliverPersistentHeader::new(FixedHeader)
                .pinned(true)
                .into_view()
                .boxed(),
            Self::ChildSized => PinnedHeaderSliver::new(header_box()).into_view().boxed(),
        }
    }
}

/// The clipped sliver: a box [`CONTENT`] long labelled `Clipped`, filled, so that whatever part
/// of it a clip shows is drawn: a paint leaves out a clip that shows nothing (ADR-0490).
fn content() -> BoxedView {
    SliverToBoxAdapter::new()
        .child(
            SizedBox::new(WINDOW.width, CONTENT)
                .child(ColoredBox::new(Color::rgb(0, 0, 255)).child(Text::new("Clipped"))),
        )
        .into_view()
        .boxed()
}

/// `header`, then `clipped`, then a filler long enough to scroll past both.
fn scroll_view(controller: &ScrollController, header: Header, clipped: BoxedView) -> Constrain {
    let filler = SliverToBoxAdapter::new()
        .child(SizedBox::new(WINDOW.width, 1000.0))
        .into_view()
        .boxed();
    Constrain::tight(WINDOW).child(
        CustomScrollView::new(vec![header.sliver(), clipped, filler])
            .controller(controller.clone()),
    )
}

/// The clip a sliver clip of shape `S` reports, in the window's logical pixels.
fn window_clip<S: SliverClipGeometry>(t: &mut Tester) -> Rect {
    let mut frame = t.frame();
    let [(geometry, clip)] = <[_; 1]>::try_from(
        frame.read_all::<Mounted<RenderSliverClip<S>>, Option<Rect>>(|clip| {
            RenderObject::<SliverProtocol>::describe_approximate_paint_clip(clip, 0, Size::ZERO)
        }),
    )
    .expect("one sliver clip");
    let clip = clip.expect("a clip that clips reports its rectangle");
    let to_window = geometry.to_window.expect("the clip is laid out");
    let (left, top) = to_window.transform_point(clip.left(), clip.top());
    let (right, bottom) = to_window.transform_point(clip.right(), clip.bottom());
    Rect::from_ltrb(left, top, right, bottom)
}

/// A clip after a pinned header starts at the header's trailing edge while the content scrolls
/// under the header, and ends where the content does, for a persistent header and a child-sized
/// one alike, a rectangle and a rounded rectangle alike.
#[test]
fn a_pinned_header_keeps_a_following_clip_at_its_edge() {
    for header in [Header::Persistent, Header::ChildSized] {
        for rounded in [false, true] {
            let case = format!("{header:?}, rounded: {rounded}");
            let clipped = if rounded {
                SliverClipRRect::new(BorderRadius::default(), content())
                    .into_view()
                    .boxed()
            } else {
                SliverClipRect::new(content()).into_view().boxed()
            };
            let controller = ScrollController::new();
            let mut t = Tester::mount(scroll_view(&controller, header, clipped));
            for pixels in [0.0, 25.0, 100.0] {
                controller.jump_to(pixels).expect("not during a build");
                t.pump();
                let edge = {
                    let header = t.rect(&find::text("Header"));
                    header.y + header.height
                };
                let start = HEADER - pixels;
                assert_eq!(
                    edge, HEADER,
                    "{case} at {pixels}: premise: the header is pinned"
                );
                let clip = if rounded {
                    window_clip::<RRect>(&mut t)
                } else {
                    window_clip::<Rect>(&mut t)
                };
                assert_eq!(
                    (clip.top(), clip.bottom()),
                    (edge, start + CONTENT),
                    "{case} at {pixels}: the clip starts at the header's edge"
                );
                assert_eq!(
                    (clip.left(), clip.right()),
                    (0.0, WINDOW.width),
                    "{case} at {pixels}"
                );
            }
            t.finish();
        }
    }
}

/// What a widget configured, read off the render object it built.
type Configured = (Clip, ClipOverlapBehavior, Option<BorderRadius>);

/// A sliver clip widget hands its clip behaviour, its overlap behaviour and, for the rounded
/// one, its corner radii to the render object it builds, and again to the one it updates when
/// the root is replaced by another configuration.
#[test]
fn a_sliver_clip_widget_configures_its_render_object() {
    let rounded = BorderRadius::all(Radius::circular(12.0));
    let configured = |t: &mut Tester| -> Vec<Configured> {
        let mut frame = t.frame();
        let rects = frame.read_all::<Mounted<RenderSliverClipRect>, Configured>(|clip| {
            let clip = clip.configuration();
            (clip.clip_behavior(), clip.overlap_behavior(), None)
        });
        let rrects = frame.read_all::<Mounted<RenderSliverClipRRect>, Configured>(|clip| {
            let clip = clip.configuration();
            (
                clip.clip_behavior(),
                clip.overlap_behavior(),
                Some(clip.border_radius()),
            )
        });
        rects
            .into_iter()
            .chain(rrects)
            .map(|(_, configured)| configured)
            .collect()
    };
    let view = |clip: Clip, overlap: ClipOverlapBehavior, radius: BorderRadius| {
        Constrain::tight(WINDOW).child(CustomScrollView::new(vec![
            SliverClipRect::new(content())
                .clip_behavior(clip)
                .overlap_behavior(overlap)
                .into_view()
                .boxed(),
            SliverClipRRect::new(radius, content())
                .clip_behavior(clip)
                .overlap_behavior(overlap)
                .into_view()
                .boxed(),
        ]))
    };

    let mut t = Tester::mount(view(
        Clip::AntiAliasWithSaveLayer,
        ClipOverlapBehavior::None,
        rounded,
    ));
    assert_eq!(
        configured(&mut t),
        vec![
            (
                Clip::AntiAliasWithSaveLayer,
                ClipOverlapBehavior::None,
                None
            ),
            (
                Clip::AntiAliasWithSaveLayer,
                ClipOverlapBehavior::None,
                Some(rounded)
            ),
        ],
        "built"
    );

    t.replace_root(view(
        Clip::None,
        ClipOverlapBehavior::PreserveShape,
        BorderRadius::default(),
    ));
    assert_eq!(
        configured(&mut t),
        vec![
            (Clip::None, ClipOverlapBehavior::PreserveShape, None),
            (
                Clip::None,
                ClipOverlapBehavior::PreserveShape,
                Some(BorderRadius::default())
            ),
        ],
        "updated"
    );

    t.replace_root(Constrain::tight(WINDOW).child(CustomScrollView::new(vec![
        SliverClipRect::new(content()).into_view().boxed(),
        SliverClipRRect::new(rounded, content()).into_view().boxed(),
    ])));
    assert_eq!(
        configured(&mut t),
        vec![
            (Clip::HardEdge, ClipOverlapBehavior::FollowEdge, None),
            (
                Clip::AntiAlias,
                ClipOverlapBehavior::FollowEdge,
                Some(rounded)
            ),
        ],
        "the defaults"
    );
    t.finish();
}

/// A configuration that replaces the root reaches what the clip draws, not only the render
/// object's fields: a new overlap behaviour alone and new radii alone each lay the clip out
/// again, so its edge moves, and a clip behaviour alone repaints it, so a clip at `Clip::None`
/// pushes no clip layer.
#[test]
fn a_sliver_clip_widget_update_reaches_the_shape_it_draws() {
    let rect = |overlap: ClipOverlapBehavior| {
        SliverClipRect::new(content())
            .overlap_behavior(overlap)
            .into_view()
            .boxed()
    };
    let controller = ScrollController::new();
    let mut t = Tester::mount(scroll_view(
        &controller,
        Header::Persistent,
        rect(ClipOverlapBehavior::FollowEdge),
    ));
    controller.jump_to(25.0).expect("not during a build");
    t.pump();
    let clip = window_clip::<Rect>(&mut t);
    assert_eq!(
        clip.top(),
        HEADER,
        "premise: the clip follows the header's edge"
    );
    t.replace_root(scroll_view(
        &controller,
        Header::Persistent,
        rect(ClipOverlapBehavior::None),
    ));
    let clip = window_clip::<Rect>(&mut t);
    assert_eq!(
        clip.top(),
        HEADER - 25.0,
        "a new overlap behaviour moves the edge"
    );
    t.finish();

    // Under `PreserveShape` at 190, 150 of the 200 lie under the header: square corners stop at
    // the header's edge, and corners of 30 leave 140 between them, so the edge moves to -10.
    let rounded = |radius: f64, clip: Clip| {
        SliverClipRRect::new(BorderRadius::all(Radius::circular(radius)), content())
            .overlap_behavior(ClipOverlapBehavior::PreserveShape)
            .clip_behavior(clip)
            .into_view()
            .boxed()
    };
    let controller = ScrollController::new();
    let mut t = Tester::mount(scroll_view(
        &controller,
        Header::Persistent,
        rounded(0.0, Clip::AntiAlias),
    ));
    controller.jump_to(190.0).expect("not during a build");
    t.pump();
    let clip = window_clip::<RRect>(&mut t);
    assert_eq!(
        clip.top(),
        HEADER,
        "premise: square corners stop at the edge"
    );
    t.replace_root(scroll_view(
        &controller,
        Header::Persistent,
        rounded(30.0, Clip::AntiAlias),
    ));
    let clip = window_clip::<RRect>(&mut t);
    assert_eq!(clip.top(), -10.0, "new radii move the edge");
    let rrect_layers = |t: &mut Tester| {
        t.frame()
            .layers()
            .kinds()
            .filter(|kind| *kind == "ClipRRect")
            .count()
    };
    assert_eq!(rrect_layers(&mut t), 1, "premise: the rounded clip's layer");
    t.replace_root(scroll_view(
        &controller,
        Header::Persistent,
        rounded(30.0, Clip::None),
    ));
    assert_eq!(
        rrect_layers(&mut t),
        0,
        "a clip at Clip::None pushes no layer"
    );
    t.finish();
}
