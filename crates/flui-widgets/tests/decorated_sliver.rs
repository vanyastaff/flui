//! `DecoratedSliver` in a scroll view: the decoration it builds covers the whole sliver, a box
//! shadow that reaches past the viewport is cut by the scroll view's clip while the content
//! overflows, and a configuration that replaces the root reaches what it draws.

use flui_foundation::geometry::{Offset, Rect, Size};
use flui_objects::{DecorationPosition, RenderDecoratedSliver};
use flui_painting::DrawOp;
use flui_painting::paint::Clip;
use flui_painting::styling::{BoxDecoration, BoxShadow, Color};
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_view::{IntoView, ViewExt};
use flui_widgets::{
    ColoredBox, CustomScrollView, DecoratedSliver, ScrollController, ScrollView, SizedBox,
    SliverToBoxAdapter,
};

/// The window the scroll view fills.
const WINDOW: Size = Size::new(300.0, 400.0);
/// How far the shadow spreads past the decorated content on every side.
const SPREAD: f64 = 10.0;

/// A blue decoration casting a black shadow `SPREAD` past it.
fn shadowed() -> BoxDecoration {
    BoxDecoration::with_color(Color::BLUE).set_box_shadow(Some(vec![BoxShadow::new(
        Color::BLACK,
        Offset::ZERO,
        0.0,
        SPREAD,
    )]))
}

/// A scroll view at `clip` around a decorated sliver of a box `extent` long, scrolled by
/// `controller`.
fn scroll_view(
    controller: &ScrollController,
    clip: Clip,
    decoration: BoxDecoration,
    foreground: bool,
    extent: f64,
) -> Constrain {
    let content = SliverToBoxAdapter::new()
        .child(SizedBox::new(WINDOW.width, extent).child(ColoredBox::new(Color::RED)));
    let decorated = DecoratedSliver::new(decoration, content);
    let decorated = if foreground {
        decorated.foreground()
    } else {
        decorated
    };
    Constrain::tight(WINDOW).child(
        CustomScrollView::new(vec![decorated.into_view().boxed()])
            .controller(controller.clone())
            .clip_behavior(clip),
    )
}

/// The silhouette of every shadow drawn, in the window.
fn shadows(t: &mut Tester) -> Vec<Rect> {
    t.frame()
        .draw_list()
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::Shadow { path, .. } => Some(
                command
                    .transform
                    .transform_rect(&command.payload(*path).rrect_hint()?.rect),
            ),
            _ => None,
        })
        .collect()
}

/// How many rectangular clip layers the frame presented.
fn clip_layers(t: &mut Tester) -> usize {
    t.frame()
        .layers()
        .kinds()
        .filter(|kind| *kind == "ClipRect")
        .count()
}

/// A shadow that reaches past the viewport is drawn around the whole decorated content, and the
/// scroll view's hard-edged clip cuts it while the content overflows the viewport; at
/// `Clip::None` no clip is pushed and the shadow shows past the viewport. Content that fits
/// leaves nothing to clip, so its shadow shows at either clip. The decorated sliver itself
/// pushes no clip.
#[test]
fn a_decorated_slivers_shadow_is_cut_by_the_viewport_clip() {
    // (the content's extent, the scroll offset, the scroll view's clip, the clips expected)
    let cases = [
        (1000.0, 100.0, Clip::HardEdge, 1),
        (1000.0, 100.0, Clip::None, 0),
        (200.0, 0.0, Clip::HardEdge, 0),
        (200.0, 0.0, Clip::None, 0),
    ];
    for (extent, pixels, clip, clips) in cases {
        let case = format!("{extent} long at {pixels}, {clip:?}");
        let controller = ScrollController::new();
        let mut t = Tester::mount(scroll_view(&controller, clip, shadowed(), false, extent));
        controller.jump_to(pixels).expect("not during a build");
        t.pump();
        let whole = Rect::from_ltwh(0.0, -pixels, WINDOW.width, extent);
        assert_eq!(
            shadows(&mut t),
            vec![whole.inflate(SPREAD, SPREAD)],
            "{case}: the shadow is cast by the whole content"
        );
        assert_eq!(clip_layers(&mut t), clips, "{case}: the viewport's clip");
        t.finish();
    }
}

/// What a widget configured, read off the render object it built.
type Configured = (BoxDecoration, DecorationPosition);

/// The configuration of the one decorated sliver.
fn configured(t: &mut Tester) -> Configured {
    let mut frame = t.frame();
    let [(_, configured)] = <[_; 1]>::try_from(
        frame.read_all::<RenderDecoratedSliver, Configured>(|sliver| {
            (sliver.decoration().clone(), sliver.position())
        }),
    )
    .expect("one decorated sliver");
    configured
}

/// The colour of every rectangle drawn, in paint order.
fn colors(t: &mut Tester) -> Vec<Color> {
    t.frame()
        .draw_list()
        .rects()
        .into_iter()
        .map(|(_, color)| color)
        .collect()
}

/// A decorated sliver widget hands its decoration and its position to the render object it
/// builds, and again to the one it updates when the root is replaced, and the update reaches
/// what it draws: the new decoration's colour replaces the old one's, and a decoration moved in
/// front paints after the content.
#[test]
fn a_decorated_sliver_widget_configures_its_render_object() {
    let controller = ScrollController::new();
    let green = BoxDecoration::with_color(Color::GREEN);
    let mut t = Tester::mount(scroll_view(
        &controller,
        Clip::HardEdge,
        BoxDecoration::with_color(Color::BLUE),
        false,
        200.0,
    ));
    assert_eq!(
        configured(&mut t),
        (
            BoxDecoration::with_color(Color::BLUE),
            DecorationPosition::Background
        ),
        "built with the defaults"
    );
    assert_eq!(colors(&mut t), vec![Color::BLUE, Color::RED], "behind");

    t.replace_root(scroll_view(
        &controller,
        Clip::HardEdge,
        green.clone(),
        true,
        200.0,
    ));
    assert_eq!(
        configured(&mut t),
        (green.clone(), DecorationPosition::Foreground),
        "updated"
    );
    assert_eq!(
        colors(&mut t),
        vec![Color::RED, Color::GREEN],
        "the new decoration, in front"
    );

    t.replace_root(scroll_view(
        &controller,
        Clip::HardEdge,
        green.clone(),
        false,
        200.0,
    ));
    assert_eq!(
        configured(&mut t),
        (green, DecorationPosition::Background),
        "moved back behind"
    );
    assert_eq!(
        colors(&mut t),
        vec![Color::GREEN, Color::RED],
        "behind again"
    );
    t.finish();
}
