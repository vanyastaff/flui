//! Rows of the wrappers of one child whose every field takes one mark: what a change of each
//! field asks the pipeline for, and that an equal configuration asks for nothing. The
//! wrappers whose mark depends on a pair of values have tables of their own beside their
//! rows: `RenderOpacity`, `RenderVisibility`, and `RenderImageFiltered` below.

use std::rc::Rc;
use std::sync::Arc;

use flui_animation::ConstantAnimation;
use flui_foundation::ChangeNotifier;
use flui_foundation::geometry::{AxisDirection, EdgeInsets, Offset, Point, Rect, Size};
use flui_interaction::events::CursorIcon;
use flui_interaction::pointer::{
    CursorRequest, HitMetadata, HitTestBehavior, InteractionLane, MouseRegionCallbacks,
    MouseRegionTarget, PathClipTarget, PointerTarget, ShaderMaskTarget, TapRegionRegistry,
};
use flui_interaction::testing::ScriptedTapRegion;
use flui_layer::{BackdropGroupKey, LayerLink, LeaderClip, LeaderPart, LensTrack};
use flui_objects::{
    ClipSourceToken, DecorationPosition, GatedCustomAction, HitShape, LinkClaims, OvalClip,
    PathClip, RRectClip, RSuperellipseClip, RectClip, RenderAbsorbPointer,
    RenderAnimatedBackdropBlur, RenderAnnotatedRegion, RenderBackdropFilter, RenderClipOval,
    RenderClipPath, RenderClipRRect, RenderClipRSuperellipse, RenderClipRect, RenderColorFiltered,
    RenderContentShape, RenderDecoratedBox, RenderExcludeSemantics, RenderFollowerLayer,
    RenderHitSlop, RenderIgnoreBaseline, RenderIgnorePointer, RenderImageFiltered,
    RenderIndexedSemantics, RenderInputRegion, RenderLeaderLayer, RenderListener,
    RenderMergeSemantics, RenderMetadata, RenderMouseRegion, RenderNativeView, RenderPaintAnchor,
    RenderPopup, RenderPressPassThrough, RenderRepaintBoundary, RenderSemanticsAnnotations,
    RenderShaderMask, RenderSliverSemanticsAnnotations, RenderSubtreeAnchor, RenderTapRegion,
    RenderTapRegionScope, RenderVideo, RenderVisibility, RoutedActions, ScrollItems, ScrolledItem,
    SemanticsActionRoute, SubtreeAnchor,
};
use flui_painting::paint::{
    BlendMode, Clip, ColorFilter, FilterLength, GlassLens, ImageFilter, Path, Shader,
};
use flui_painting::styling::{BorderRadius, BorderRadiusExt, BoxDecoration, Color};
use flui_painting::{Alignment, BoxFit};
use flui_rendering::RenderUpdateImpact as Impact;
use flui_rendering::input_regions::InputRegionKind;
use flui_rendering::layout::{Mounted, Render, Targets};
use flui_rendering::view::ScrollPosition;
use flui_semantics::arguments::{ArgumentForm, ArgumentKind};
use flui_semantics::{SemanticsAction, SemanticsActionHandler};

#[derive(Debug)]
struct NoItems;

impl ScrollItems for NoItems {
    fn item_at(&self, _offset: f64) -> Option<ScrolledItem> {
        None
    }
}

fn video() -> RenderVideo {
    RenderVideo::new(SubtreeAnchor::new(), BoxFit::Contain, Alignment::CENTER)
}

/// What going from `shown` to `next` asks for.
fn change<T: Render>(shown: T, mut next: T) -> Impact {
    Mounted::new(shown).update(&mut next)
}

/// Every field of every wrapper: the marks of going from one value to another and back, and
/// none for going to the same value. The pointer's next hit test finds a changed hit area,
/// shape or payload with no pass over the tree, so those ask for nothing at all.
pub(crate) fn harness_wrapper_updates_ask_for_the_marks_their_change_needs() {
    const NONE: Impact = Impact::NONE;
    const PAINT: Impact = Impact::PAINT;
    const SEM: Impact = Impact::SEMANTICS;

    let slop = |inset, min| RenderHitSlop::new(EdgeInsets::all(inset), min);
    let payload = |tag: u32, behavior| RenderMetadata::new(Some(HitMetadata::new(tag)), behavior);
    let region = RenderInputRegion::new;
    let named = |name: &str| RenderMergeSemantics::default().with_identifier(Some(Arc::from(name)));
    let sliver = |label| {
        RenderSliverSemanticsAnnotations::from_configuration(super::labelled(label))
            .with_exclude_descendants(false)
    };
    let excluding = |exclude| {
        RenderSliverSemanticsAnnotations::from_configuration(super::labelled("a"))
            .with_exclude_descendants(exclude)
    };
    let (defer, opaque) = (HitTestBehavior::DeferToChild, HitTestBehavior::Opaque);
    let about = RenderSemanticsAnnotations::default;
    let scrolled = |(position, direction): &(ScrollPosition, AxisDirection)| {
        about().with_scroll_source(Some((position.clone(), *direction)))
    };
    let position = ScrollPosition::fixed(0.0);
    let down = (position.clone(), AxisDirection::TopToBottom);
    let up = (position, AxisDirection::BottomToTop);
    let elsewhere = (ScrollPosition::fixed(0.0), AxisDirection::TopToBottom);
    let items: Rc<dyn ScrollItems> = Rc::new(NoItems);
    let other_items: Rc<dyn ScrollItems> = Rc::new(NoItems);
    let handler = SemanticsActionHandler::new(|_| {});
    let offering = |offered: bool| {
        let gate: Rc<dyn Fn() -> bool> = Rc::new(move || offered);
        let action = GatedCustomAction::new("Archive", handler.clone(), Some(gate));
        about().with_custom_actions(0, vec![action])
    };
    let (gate, other_gate) = (ChangeNotifier::new(), ChangeNotifier::new());
    let (moves, content) = (InputRegionKind::WindowMove, InputRegionKind::WindowContent);

    /// The marks of a wrapper's change from the first value to the second, of the way back,
    /// and of staying at each.
    macro_rules! marks {
        ($make:expr, $from:expr, $to:expr) => {{
            let make = $make;
            [
                change(make($from), make($to)),
                change(make($to), make($from)),
                change(make($from), make($from)),
                change(make($to), make($to)),
            ]
        }};
    }

    let lane = InteractionLane::try_new().expect("interaction lane");
    let owner = lane.dispatch_handle();
    let registered = "the lane is entered";
    let table = lane
        .enter(|| owner.register_local_payload(Rc::new(())))
        .expect(registered);
    let routed_by = |handler: SemanticsActionHandler| {
        SemanticsActionRoute::new(table.clone(), handler)
            .with_assistive_focus(Rc::new(|_within| {}))
    };
    let route = routed_by(SemanticsActionHandler::new(|_call| {}));
    let other_route = routed_by(SemanticsActionHandler::new(|_call| {}));
    let heard_elsewhere = route.clone().with_assistive_focus(Rc::new(|_within| {}));
    let name_form = || ArgumentForm::new("name", ArgumentKind::Flag, false.into());
    let clicks = || RoutedActions::new(route.clone(), [SemanticsAction::Click]);
    let routing = |routed: RoutedActions| about().with_routed_actions(Some(routed));
    let outline = |size: Size| Path::rectangle(Rect::from_origin_size(Point::ZERO, size));
    let (
        path_target,
        other_path_target,
        mask_target,
        other_mask_target,
        pointer_target,
        mouse_target,
    ) = lane.enter(|| {
        (
            owner.register_path_clipper(outline).expect(registered),
            owner.register_path_clipper(outline).expect(registered),
            owner
                .register_shader_mask(|_| Shader::solid(Color::WHITE))
                .expect(registered),
            owner
                .register_shader_mask(|_| Shader::solid(Color::WHITE))
                .expect(registered),
            owner.register_pointer(|_| {}).expect(registered),
            owner
                .register_mouse_region(MouseRegionCallbacks::default())
                .expect(registered),
        )
    });
    let (source, other_source) = (ClipSourceToken::fresh(), ClipSourceToken::fresh());
    let path = |(target, source): (&PathClipTarget, &ClipSourceToken)| {
        RenderClipPath::of(
            PathClip::new(target.clone()).with_source(source.clone()),
            Clip::AntiAlias,
        )
    };

    let (first, second) = (LayerLink::new(), LayerLink::new());
    let mint = flui_foundation::IdMint::<flui_foundation::PopupId>::new();
    let popups = [(); 2].map(|()| mint.next().expect("a fresh mint issues"));
    let view = flui_foundation::IdMint::new()
        .next()
        .expect("a fresh mint issues");
    let names = [LinkClaims::new(), LinkClaims::new()];
    let follower = || RenderFollowerLayer::new(first);
    let (blurred, group) = (
        |sigma| ImageFilter::blur(FilterLength::new(sigma)),
        BackdropGroupKey::new(),
    );
    let backdrop = || RenderBackdropFilter::new(blurred(4.0));
    let moving_glass = |track| {
        RenderAnimatedBackdropBlur::new(Rc::new(ConstantAnimation::new(0.0)))
            .with_lens_track(Some(track))
    };
    let red = || RenderDecoratedBox::new(BoxDecoration::with_color(Color::RED));
    let (top, centre) = (Alignment::TOP_LEFT, Alignment::CENTER);
    let (seven, other_seven) = (Arc::new(7), Arc::new(7));
    let annotated = |value: &Arc<u32>| RenderAnnotatedRegion::new(Arc::clone(value));
    let (here, there) = (SubtreeAnchor::new(), SubtreeAnchor::new());
    let named_in = |anchor: &SubtreeAnchor| RenderSubtreeAnchor::new(anchor.clone());
    let regions = TapRegionRegistry::new();
    let tapped = ScriptedTapRegion::register(&regions);
    let other_tapped = ScriptedTapRegion::register(&regions);
    let tapped_named_in =
        |anchor: &SubtreeAnchor| RenderTapRegion::new(tapped.id(), anchor.clone());

    let table: [(&str, [Impact; 4], Impact); 83] = [
        (
            "RenderAbsorbPointer",
            marks!(RenderAbsorbPointer::new, false, true),
            SEM,
        ),
        (
            "RenderIgnorePointer",
            marks!(RenderIgnorePointer::new, false, true),
            SEM | PAINT,
        ),
        (
            "RenderContentShape",
            marks!(RenderContentShape::new, HitShape::Oval, HitShape::Rect),
            NONE,
        ),
        (
            "RenderHitSlop insets",
            marks!(|inset| slop(inset, 0.0), 1.0, 2.0),
            NONE,
        ),
        (
            "RenderHitSlop target",
            marks!(|min| slop(1.0, min), 10.0, 44.0),
            NONE,
        ),
        (
            "RenderMetadata payload",
            marks!(|tag| payload(tag, defer), 1, 2),
            NONE,
        ),
        (
            "RenderMetadata behavior",
            marks!(|behavior| payload(1, behavior), defer, opaque),
            NONE,
        ),
        (
            "RenderPressPassThrough",
            marks!(RenderPressPassThrough::new, false, true),
            PAINT,
        ),
        (
            "RenderInputRegion kind",
            marks!(region, moves, content),
            PAINT,
        ),
        (
            "RenderInputRegion enabled",
            marks!(|enabled| region(moves).with_enabled(enabled), false, true),
            PAINT,
        ),
        (
            "RenderIndexedSemantics",
            marks!(RenderIndexedSemantics::new, 1, 2),
            SEM,
        ),
        ("RenderMergeSemantics", marks!(named, "a", "b"), SEM),
        (
            "RenderExcludeSemantics",
            marks!(RenderExcludeSemantics::new, false, true),
            SEM,
        ),
        (
            "RenderSemanticsAnnotations.configuration",
            marks!(
                |label| RenderSemanticsAnnotations::from_configuration(super::labelled(label)),
                "a",
                "b"
            ),
            SEM,
        ),
        (
            "RenderSemanticsAnnotations.container",
            marks!(|is| about().with_container(is), false, true),
            SEM,
        ),
        (
            "RenderSemanticsAnnotations.explicit_child_nodes",
            marks!(|is| about().with_explicit_child_nodes(is), false, true),
            SEM,
        ),
        (
            "RenderSemanticsAnnotations.exclude_semantics",
            marks!(|is| about().with_exclude_semantics(is), false, true),
            SEM,
        ),
        (
            "RenderSemanticsAnnotations.block_user_actions",
            marks!(|is| about().with_block_user_actions(is), false, true),
            SEM,
        ),
        (
            "RenderSemanticsAnnotations.scroll position",
            marks!(scrolled, &down, &elsewhere),
            SEM,
        ),
        (
            "RenderSemanticsAnnotations.scroll direction",
            marks!(scrolled, &down, &up),
            SEM,
        ),
        (
            "RenderSemanticsAnnotations.scroll_items",
            marks!(
                |items: &Rc<dyn ScrollItems>| about().with_scroll_items(Some(Rc::clone(items))),
                &items,
                &other_items
            ),
            SEM,
        ),
        (
            "RenderSemanticsAnnotations.silent_while_it_fits",
            marks!(|is| about().with_silence_while_it_fits(is), false, true),
            SEM,
        ),
        (
            "RenderSemanticsAnnotations.custom_actions",
            marks!(offering, false, true),
            SEM,
        ),
        (
            "RenderSemanticsAnnotations.routed_actions, offered",
            marks!(
                |routed: Option<RoutedActions>| about().with_routed_actions(routed),
                None,
                Some(clicks())
            ),
            SEM,
        ),
        (
            "RenderSemanticsAnnotations.routed_actions, another action",
            marks!(
                routing,
                clicks(),
                RoutedActions::new(route.clone(), [SemanticsAction::Focus])
            ),
            SEM,
        ),
        (
            "RenderSemanticsAnnotations.routed_actions, another handler",
            marks!(
                |route: &SemanticsActionRoute| {
                    routing(RoutedActions::new(route.clone(), [SemanticsAction::Click]))
                },
                &route,
                &other_route
            ),
            SEM,
        ),
        (
            "RenderSemanticsAnnotations.routed_actions, the click's arguments",
            marks!(
                routing,
                clicks(),
                clicks().with_click_arguments(vec![name_form()].into())
            ),
            SEM,
        ),
        (
            "RenderSemanticsAnnotations.routed_actions, registered in another order",
            marks!(
                |actions: [SemanticsAction; 2]| routing(RoutedActions::new(route.clone(), actions)),
                [SemanticsAction::Click, SemanticsAction::Focus],
                [SemanticsAction::Focus, SemanticsAction::Click]
            ),
            NONE,
        ),
        (
            "RenderSemanticsAnnotations.routed_actions, another assistive handler",
            marks!(
                |route: &SemanticsActionRoute| {
                    routing(RoutedActions::new(route.clone(), []).hearing_assistive_focus(true))
                },
                &route,
                &heard_elsewhere
            ),
            SEM,
        ),
        (
            "RenderSemanticsAnnotations.routed_actions, the assistive cursor",
            marks!(routing, clicks(), clicks().hearing_assistive_focus(true)),
            SEM,
        ),
        (
            "RenderSemanticsAnnotations.routed_actions, a route that offers none",
            marks!(
                |routed: Option<RoutedActions>| about().with_routed_actions(routed),
                None,
                Some(RoutedActions::new(route.clone(), []))
            ),
            NONE,
        ),
        (
            "RenderSemanticsAnnotations.refresh_sources",
            marks!(
                |source: &ChangeNotifier| about().with_refresh_sources([source.clone()]),
                &gate,
                &other_gate
            ),
            SEM,
        ),
        (
            "RenderSliverSemanticsAnnotations configuration",
            marks!(sliver, "a", "b"),
            SEM,
        ),
        (
            "RenderSliverSemanticsAnnotations exclude",
            marks!(excluding, false, true),
            SEM,
        ),
        (
            "RenderVisibility maintain, shown",
            marks!(
                |maintain| RenderVisibility::new(true).with_maintain_semantics(maintain),
                false,
                true
            ),
            NONE,
        ),
        (
            "RenderVisibility maintain, hidden",
            marks!(
                |maintain| RenderVisibility::new(false).with_maintain_semantics(maintain),
                false,
                true
            ),
            SEM,
        ),
        (
            "RenderAnnotatedRegion, an equal value of another Arc",
            marks!(annotated, &seven, &other_seven),
            PAINT,
        ),
        (
            "RenderLeaderLayer",
            marks!(RenderLeaderLayer::new, first, second),
            PAINT,
        ),
        (
            "RenderPopup",
            marks!(RenderPopup::new, popups[0], popups[1]),
            PAINT,
        ),
        (
            "RenderNativeView",
            marks!(
                |view| RenderNativeView::new(SubtreeAnchor::new()).showing(view),
                None,
                Some(view)
            ),
            PAINT | SEM,
        ),
        (
            "RenderNativeView seen",
            marks!(
                |is_seen| RenderNativeView::new(SubtreeAnchor::new())
                    .showing(Some(view))
                    .seen(is_seen),
                false,
                true
            ),
            PAINT | SEM,
        ),
        (
            "RenderVideo",
            marks!(|view| video().showing(view), None, Some(view)),
            PAINT | SEM,
        ),
        (
            "RenderVideo seen",
            marks!(
                |is_seen| video().showing(Some(view)).seen(is_seen),
                false,
                true
            ),
            SEM,
        ),
        (
            "RenderVideo picture",
            marks!(
                |size| video().picture(size),
                None,
                Some(Size::new(4.0, 3.0))
            ),
            Impact::LAYOUT,
        ),
        (
            "RenderFollowerLayer link",
            marks!(RenderFollowerLayer::new, first, second),
            PAINT,
        ),
        (
            "RenderFollowerLayer claims",
            marks!(
                |claims: &LinkClaims| RenderFollowerLayer::of_claims(claims.clone()),
                &names[0],
                &names[1]
            ),
            PAINT,
        ),
        (
            "RenderFollowerLayer part",
            marks!(
                |part| follower().with_leader_part(part),
                LeaderPart::Whole,
                LeaderPart::End
            ),
            PAINT,
        ),
        (
            "RenderFollowerLayer unlinked",
            marks!(
                |shown| follower().with_show_when_unlinked(shown),
                true,
                false
            ),
            PAINT,
        ),
        (
            "RenderFollowerLayer offset",
            marks!(|dx| follower().with_offset(Offset::new(dx, 0.0)), 0.0, 5.0),
            PAINT,
        ),
        (
            "RenderFollowerLayer leader anchor",
            marks!(|at| follower().with_leader_anchor(at), top, centre),
            PAINT,
        ),
        (
            "RenderFollowerLayer follower anchor",
            marks!(|at| follower().with_follower_anchor(at), top, centre),
            PAINT,
        ),
        (
            "RenderFollowerLayer clip",
            marks!(
                |clip| follower().with_leader_clip(clip),
                LeaderClip::Escape,
                LeaderClip::Hide
            ),
            PAINT,
        ),
        (
            "RenderBackdropFilter lens",
            marks!(
                |radius| backdrop().with_lens(Some(GlassLens::new(radius))),
                4.0,
                6.0
            ),
            PAINT,
        ),
        (
            "RenderAnimatedBackdropBlur lens track",
            marks!(
                |radius| moving_glass(LensTrack::still(GlassLens::new(radius))),
                4.0,
                6.0
            ),
            PAINT,
        ),
        (
            "RenderBackdropFilter filter",
            marks!(|sigma| RenderBackdropFilter::new(blurred(sigma)), 4.0, 6.0),
            PAINT,
        ),
        (
            "RenderBackdropFilter blend mode",
            marks!(
                |mode| backdrop().with_blend_mode(mode),
                BlendMode::SrcOver,
                BlendMode::Multiply
            ),
            PAINT,
        ),
        (
            "RenderBackdropFilter enabled",
            marks!(|enabled| backdrop().with_enabled(enabled), true, false),
            PAINT,
        ),
        (
            "RenderBackdropFilter group",
            marks!(
                |grouped: bool| backdrop().with_group(grouped.then(|| group.clone())),
                false,
                true
            ),
            PAINT,
        ),
        (
            "RenderColorFiltered",
            marks!(
                RenderColorFiltered::new,
                ColorFilter::grayscale(),
                ColorFilter::sepia()
            ),
            Impact::COMPOSITED_LAYER_UPDATE,
        ),
        (
            "RenderDecoratedBox decoration",
            marks!(
                |color| RenderDecoratedBox::new(BoxDecoration::with_color(color)),
                Color::RED,
                Color::BLUE
            ),
            PAINT,
        ),
        (
            "RenderDecoratedBox position",
            marks!(
                |position| red().with_position(position),
                DecorationPosition::Background,
                DecorationPosition::Foreground
            ),
            PAINT,
        ),
        (
            "RenderDecoratedBox anti-aliasing",
            marks!(|smooth| red().with_anti_alias(smooth), true, false),
            PAINT,
        ),
        (
            "RenderClipRect.shape",
            marks!(
                |width| RenderClipRect::of(
                    RectClip(Some(Rect::from_xywh(0.0, 0.0, width, 9.0))),
                    Clip::HardEdge
                ),
                1.0,
                2.0
            ),
            Impact::COMPOSITED_LAYER_UPDATE | SEM,
        ),
        (
            "RenderClipRSuperellipse.shape",
            marks!(
                |radius| RenderClipRSuperellipse::of(
                    RSuperellipseClip(BorderRadius::circular(radius)),
                    Clip::AntiAlias
                ),
                1.0,
                2.0
            ),
            Impact::COMPOSITED_LAYER_UPDATE | SEM,
        ),
        (
            "RenderClipRRect.shape",
            marks!(
                |radius| RenderClipRRect::of(
                    RRectClip(BorderRadius::circular(radius)),
                    Clip::AntiAlias
                ),
                1.0,
                2.0
            ),
            Impact::COMPOSITED_LAYER_UPDATE | SEM,
        ),
        (
            "RenderClipOval.shape",
            marks!(
                |width| RenderClipOval::of(
                    OvalClip(Some(Rect::from_xywh(0.0, 0.0, width, 9.0))),
                    Clip::AntiAlias
                ),
                1.0,
                2.0
            ),
            Impact::COMPOSITED_LAYER_UPDATE | SEM,
        ),
        (
            "RenderClipPath.shape, the function",
            marks!(path, (&path_target, &source), (&other_path_target, &source)),
            Impact::COMPOSITED_LAYER_UPDATE | SEM,
        ),
        (
            "RenderClipPath.shape, the identity of its path",
            marks!(path, (&path_target, &source), (&path_target, &other_source)),
            Impact::COMPOSITED_LAYER_UPDATE | SEM,
        ),
        (
            "RenderClip.clip_behavior, both cut",
            marks!(RenderClipRRect::new, Clip::HardEdge, Clip::AntiAlias),
            Impact::COMPOSITED_LAYER_UPDATE,
        ),
        (
            "RenderClip.clip_behavior, one cuts",
            marks!(RenderClipOval::new, Clip::None, Clip::AntiAlias),
            Impact::COMPOSITED_LAYER_UPDATE | SEM,
        ),
        (
            "RenderShaderMask.shader",
            marks!(
                |color| RenderShaderMask::new(Shader::solid(color)),
                Color::WHITE,
                Color::BLACK
            ),
            PAINT,
        ),
        (
            "RenderShaderMask.target",
            marks!(
                |target: &ShaderMaskTarget| RenderShaderMask::new(Shader::solid(Color::WHITE))
                    .with_shader_target(target.clone()),
                &mask_target,
                &other_mask_target
            ),
            PAINT,
        ),
        (
            "RenderListener.targets",
            marks!(
                |pointer: Option<&PointerTarget>| RenderListener::new(opaque)
                    .with_targets(Targets::NONE.with_pointer(pointer.cloned())),
                None,
                Some(&pointer_target)
            ),
            NONE,
        ),
        (
            "RenderListener.behavior",
            marks!(RenderListener::new, defer, opaque),
            NONE,
        ),
        (
            "RenderListener.claims_presses",
            marks!(
                |claims| RenderListener::new(opaque).with_claims_presses(claims),
                false,
                true
            ),
            PAINT,
        ),
        (
            "RenderMouseRegion.target",
            marks!(
                |target: Option<&MouseRegionTarget>| RenderMouseRegion::new()
                    .with_target(target.cloned()),
                None,
                Some(&mouse_target)
            ),
            NONE,
        ),
        (
            "RenderMouseRegion.cursor",
            marks!(
                |cursor| RenderMouseRegion::new().with_cursor(cursor),
                CursorRequest::Defer,
                CursorRequest::Show(CursorIcon::Pointer.into())
            ),
            NONE,
        ),
        (
            "RenderMouseRegion.opaque",
            marks!(
                |opaque| RenderMouseRegion::new().with_opaque(opaque),
                true,
                false
            ),
            NONE,
        ),
        (
            "RenderMouseRegion.behavior",
            marks!(
                |behavior| RenderMouseRegion::new().with_behavior(behavior),
                opaque,
                HitTestBehavior::DeferToChild
            ),
            NONE,
        ),
        (
            "RenderSubtreeAnchor.anchor",
            marks!(named_in, &here, &there),
            NONE,
        ),
        (
            "RenderTapRegion.region",
            marks!(
                |region: &ScriptedTapRegion| RenderTapRegion::new(region.id(), here.clone()),
                &tapped,
                &other_tapped
            ),
            NONE,
        ),
        (
            "RenderTapRegion.anchor",
            marks!(tapped_named_in, &here, &there),
            NONE,
        ),
        (
            "RenderShaderMask.blend_mode",
            marks!(
                |mode| RenderShaderMask::new(Shader::solid(Color::WHITE)).with_blend_mode(mode),
                BlendMode::Modulate,
                BlendMode::SrcOver
            ),
            PAINT,
        ),
    ];
    for (what, marks, expected) in table {
        assert_eq!(marks, [expected, expected, NONE, NONE], "{what}");
    }

    // Nothing to configure, so nothing to ask for.
    assert_eq!(change(RenderRepaintBoundary, RenderRepaintBoundary), NONE);
    assert_eq!(change(RenderPaintAnchor, RenderPaintAnchor), NONE);
    assert_eq!(
        change(RenderTapRegionScope::new(), RenderTapRegionScope::new()),
        NONE
    );
    assert_eq!(change(RenderIgnoreBaseline, RenderIgnoreBaseline), NONE);

    // What a node declares with them is its own configuration and the actions, and its own stays
    // as it was.
    let named = RenderSemanticsAnnotations::from_configuration(super::labelled("Save"));
    let offering = named
        .clone()
        .with_routed_actions(Some(clicks().hearing_assistive_focus(true)));
    let declared = offering.configuration();
    assert_eq!(declared.label(), Some("Save"));
    assert!(declared.has_action(SemanticsAction::Click));
    assert!(!declared.has_action(SemanticsAction::Focus));
    assert_ne!(*declared, *named.configuration());
    assert!(!named.configuration().has_action(SemanticsAction::Click));
}

/// Another filter or another pivot of an image filter reaches the layer only while the shown
/// filter applies, and turning the filter on or off is a paint whatever else changes.
pub(crate) fn harness_image_filtered_impact_holds_for_every_pair_of_configurations() {
    const NONE: Impact = Impact::NONE;
    const PAINT: Impact = Impact::PAINT;
    const LAYER: Impact = Impact::COMPOSITED_LAYER_UPDATE;

    let values = [
        (4.0, Alignment::TOP_LEFT),
        (6.0, Alignment::TOP_LEFT),
        (4.0, Alignment::CENTER),
        (6.0, Alignment::CENTER),
    ];
    let node = |(sigma, alignment), enabled| {
        RenderImageFiltered::new(ImageFilter::blur(FilterLength::new(sigma)))
            .with_alignment(alignment)
            .with_enabled(enabled)
    };
    // (enabled before, enabled after, the impact of the same value, of another one)
    let table = [
        (false, false, NONE, NONE),
        (false, true, PAINT, PAINT),
        (true, false, PAINT, LAYER | PAINT),
        (true, true, NONE, LAYER),
    ];
    for (was, is, same, other) in table {
        for from in values {
            for to in values {
                assert_eq!(
                    change(node(from, was), node(to, is)),
                    if from == to { same } else { other },
                    "{from:?}, {was} -> {to:?}, {is}"
                );
            }
        }
    }
}

/// A filter equal to the shown one is held through the shown allocation, which the layer of the
/// scene shares; another is one of its own.
pub(crate) fn harness_an_equal_filter_is_held_once_with_the_shown_one() {
    let blurred = |sigma| ImageFilter::blur(FilterLength::new(sigma));
    let shown = RenderImageFiltered::new(blurred(4.0)).with_enabled(false);
    let next = RenderImageFiltered::updating(Some(&shown), &blurred(4.0));
    assert!(std::ptr::eq(next.filter(), shown.filter()));
    assert!(next.enabled(), "only the filter is the shown node's");
    let next = RenderImageFiltered::updating(Some(&shown), &blurred(6.0));
    assert_eq!(*next.filter(), blurred(6.0));

    let (gray, sepia) = (ColorFilter::grayscale(), ColorFilter::sepia());
    let shown = RenderColorFiltered::new(gray);
    let next = RenderColorFiltered::updating(Some(&shown), &gray);
    assert!(std::ptr::eq(next.filter(), shown.filter()));
    let next = RenderColorFiltered::updating(Some(&shown), &sepia);
    assert_eq!(*next.filter(), sepia);
}
