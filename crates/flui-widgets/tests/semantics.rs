//! Widget-level coverage for the accessibility semantics wrappers, on the scenario tester. On
//! `lay_out` stay the tests that read each update as the window hands it to the platform, the alpha of
//! an opacity layer, and a build owner or a pipeline set up by hand: the tester has no word for these.

use crate::common::{lay_out, loose};
use flui_foundation::geometry::Size;
use flui_objects::{
    RenderOpacity, RenderParagraph, RenderSemanticsAnnotations, RenderSliverSemanticsAnnotations,
    RenderVisibility,
};
use flui_rendering::layout::Mounted;
use flui_semantics::SemanticsRole;
use flui_semantics::{ActionDecodeError, SemanticsAction};
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{AuditRule, Tester};
use flui_widgets::ScrollView;
use flui_widgets::{MergeSemantics, Semantics, SizedBox};

/// `root` alone in a window, as large as `within` lets it be.
fn mounted(root: impl View, within: Constrain) -> Tester {
    Tester::mount(within.child(root))
}

/// Show `root` in place of what `t` shows, as large as `within` lets it be.
fn replace(t: &mut Tester, within: Constrain, root: impl View) {
    t.replace_root(within.child(root));
}

/// Room for a view of at most `side` by `side`.
fn up_to(side: f64) -> Constrain {
    Constrain::loose(Size::new(side, side))
}

/// Room for a view of exactly `width` by `height`.
fn exactly(width: f64, height: f64) -> Constrain {
    Constrain::tight(Size::new(width, height))
}

struct CollectionChanges;
impl accesskit_consumer::TreeChangeHandler for CollectionChanges {
    fn node_added(&mut self, _: &accesskit_consumer::NodeRef<'_>) {}
    fn node_updated(
        &mut self,
        _: &accesskit_consumer::NodeRef<'_>,
        _: &accesskit_consumer::NodeRef<'_>,
    ) {
    }
    fn focus_moved(
        &mut self,
        _: Option<&accesskit_consumer::NodeRef<'_>>,
        _: Option<&accesskit_consumer::NodeRef<'_>>,
    ) {
    }
    fn node_removed(&mut self, _: &accesskit_consumer::NodeRef<'_>) {}
}

fn collection_consumer(
    laid: &mut crate::common::LaidOut,
) -> Rc<std::cell::RefCell<accesskit_consumer::Tree>> {
    use std::cell::RefCell;
    let consumer = Rc::new(RefCell::new(accesskit_consumer::Tree::new(
        laid.a11y_tree().expect("semantics enabled").raw().clone(),
        true,
    )));
    let delivered = Rc::clone(&consumer);
    laid.pipeline_owner().with_mut(|owner| {
        owner.set_semantics_update_callback(Rc::new(move |packet| {
            delivered
                .borrow_mut()
                .update_and_process_changes(packet.clone(), &mut CollectionChanges);
        }));
    });
    consumer
}

#[test]
pub(crate) fn lazy_collection_totals_reach_the_real_consumer_after_incremental_updates() {
    use accesskit_consumer::common_filter;
    use flui_view::ViewExt;
    use flui_widgets::ListView;
    let content = |count, offset| {
        ListView::builder(count, 20.0, |index| {
            Some(
                Semantics::new()
                    .container(true)
                    .role(SemanticsRole::ListItem)
                    .label(format!("member {index}"))
                    .child(SizedBox::new(100.0, 20.0))
                    .boxed(),
            )
        })
        .controller(flui_widgets::ScrollController::with_initial_scroll_offset(
            offset,
        ))
        .repaint_boundaries(false)
    };
    let mut laid = lay_out(content(100, 0.0), crate::common::tight(100.0, 100.0));
    laid.enable_semantics();
    laid.tick();
    let consumer = collection_consumer(&mut laid);
    for (count, offset, index) in [
        (100, 0.0, 0),
        (100, 600.0, 30),
        (7, 0.0, 0),
        (0, 0.0, 0),
        (20, 100.0, 5),
    ] {
        laid.pump_widget(content(count, offset));
        let published = laid.a11y_tree().expect("semantics enabled");
        if count == 0 {
            assert!(!published.nodes().any(|node| {
                node.label()
                    .is_some_and(|label| label.starts_with("member "))
            }));
            continue;
        }
        let member = published
            .find_by_label(&format!("member {index}"))
            .expect("real lazy row is published");
        let consumer = consumer.borrow();
        let member = consumer
            .state()
            .node_by_tree_local_id(member.id(), TreeId::ROOT)
            .expect("the delivered consumer holds this row");
        assert_eq!(member.position_in_set(), Some(index));
        assert_eq!(
            member.size_of_set_from_container(&common_filter),
            Some(count),
            "declared total must belong to an included container, not the member or resident band"
        );
    }
}

#[test]
pub(crate) fn collection_consumer_preserves_unknown_and_explicit_nested_sets() {
    use accesskit_consumer::common_filter;
    use flui_view::{ViewExt, element::ItemCount};
    use flui_widgets::{IndexedSemantics, SliverList, Viewport};

    let content = |known_inner: bool, explicit: bool| {
        Viewport::new(
            flui_rendering::view::ScrollPosition::fixed(0.0),
            (SliverList::new(
                3,
                100.0,
                Rc::new(move |index| {
                    let body = if index == 0 && explicit {
                        IndexedSemantics::new(7)
                            .child(SizedBox::new(100.0, 100.0))
                            .boxed()
                    } else if index == 0 {
                        let count = if known_inner {
                            ItemCount::Exact(2)
                        } else {
                            ItemCount::Unknown
                        };
                        SizedBox::new(100.0, 100.0)
                            .child(Viewport::new(
                                flui_rendering::view::ScrollPosition::fixed(0.0),
                                (SliverList::new(
                                    count,
                                    20.0,
                                    Rc::new(|inner| {
                                        (inner < 2).then(|| {
                                            Semantics::new()
                                                .container(true)
                                                .role(SemanticsRole::ListItem)
                                                .label(format!("inner member {inner}"))
                                                .child(SizedBox::new(100.0, 20.0))
                                                .boxed()
                                        })
                                    }),
                                ),),
                            ))
                            .boxed()
                    } else {
                        SizedBox::new(100.0, 100.0).boxed()
                    };
                    Some(
                        Semantics::new()
                            .container(true)
                            .role(SemanticsRole::ListItem)
                            .label(format!("outer member {index}"))
                            .child(body)
                            .boxed(),
                    )
                }),
            ),),
        )
    };
    let mut laid = lay_out(content(true, false), crate::common::tight(100.0, 300.0));
    laid.enable_semantics();
    laid.tick();
    let consumer = collection_consumer(&mut laid);
    for (known_inner, explicit) in [
        (true, false),
        (false, false),
        (true, false),
        (true, true),
        (true, false),
    ] {
        laid.pump_widget(content(known_inner, explicit));
        let published = laid.a11y_tree().expect("semantics enabled");
        let tree = consumer.borrow();
        let member = |label: &str| {
            let id = published
                .find_by_label(label)
                .expect("member published")
                .id();
            let node = tree
                .state()
                .node_by_tree_local_id(id, TreeId::ROOT)
                .expect("delivered member");
            (
                node.position_in_set(),
                node.size_of_set_from_container(&common_filter),
            )
        };
        assert_eq!(
            member("outer member 0"),
            (
                Some(if explicit { 7 } else { 0 }),
                (known_inner && !explicit).then_some(3)
            )
        );
        assert_eq!(
            member("outer member 1"),
            (Some(1), (known_inner && !explicit).then_some(3))
        );
        if !explicit {
            assert_eq!(
                member("inner member 0"),
                (Some(0), known_inner.then_some(2))
            );
        }
    }

    use flui_semantics::{SemanticsCollection, SemanticsCollectionKind, SemanticsConfiguration};
    let mut authored = SemanticsConfiguration::new();
    authored.set_collection(SemanticsCollection::new(
        SemanticsCollectionKind::List,
        Some(10),
    ));
    laid.pump_widget(
        Semantics::from_configuration(authored).child(
            Semantics::new()
                .container(true)
                .role(SemanticsRole::ListItem)
                .label("authored member")
                .child(IndexedSemantics::new(7).child(SizedBox::new(100.0, 20.0))),
        ),
    );
    let published = laid.a11y_tree().expect("semantics enabled");
    let id = published
        .find_by_label("authored member")
        .expect("authored member published")
        .id();
    let tree = consumer.borrow();
    let node = tree
        .state()
        .node_by_tree_local_id(id, TreeId::ROOT)
        .expect("authored member delivered");
    assert_eq!(
        (
            node.position_in_set(),
            node.size_of_set_from_container(&common_filter)
        ),
        (Some(7), Some(10))
    );
}

#[test]
pub(crate) fn collection_consumer_uses_member_totals_for_separated_and_composed_delegates() {
    use accesskit_consumer::common_filter;
    use flui_view::{
        ViewExt,
        element::{ItemCount, SemanticSetMapping},
    };
    use flui_widgets::{SliverList, Viewport};
    let row = |label| {
        Semantics::new()
            .container(true)
            .role(SemanticsRole::ListItem)
            .label(label)
            .child(SizedBox::new(100.0, 10.0))
            .boxed()
    };
    let content = move |composed| {
        let mut first = SliverList::separated(
            3,
            10.0,
            Rc::new(move |index| Some(row(format!("first {index}")))),
            Rc::new(|index| {
                Some(
                    Semantics::new()
                        .container(true)
                        .label(format!("separator {index}"))
                        .child(SizedBox::new(100.0, 10.0))
                        .boxed(),
                )
            }),
        );
        let mut second = SliverList::new(
            2,
            10.0,
            Rc::new(move |index| Some(row(format!("second {index}")))),
        );
        if composed {
            first = first.semantics(
                SemanticSetMapping::interleaved(
                    Rc::new(|index| index.is_multiple_of(2).then_some(index / 2)),
                    3,
                )
                .composed_at(0, flui_semantics::SetSize::Known(5)),
            );
            second = second.semantics(
                SemanticSetMapping::one_to_one(ItemCount::Exact(2))
                    .composed_at(3, flui_semantics::SetSize::Known(5)),
            );
        }
        Viewport::new(
            flui_rendering::view::ScrollPosition::fixed(0.0),
            (first, second),
        )
    };
    let mut laid = lay_out(content(false), crate::common::tight(100.0, 100.0));
    laid.enable_semantics();
    laid.tick();
    let consumer = collection_consumer(&mut laid);
    for composed in [false, true, false] {
        laid.pump_widget(content(composed));
        let published = laid.a11y_tree().expect("semantics enabled");
        let tree = consumer.borrow();
        let member = |label: &str| {
            let id = published
                .find_by_label(label)
                .expect("member published")
                .id();
            let node = tree
                .state()
                .node_by_tree_local_id(id, TreeId::ROOT)
                .expect("member delivered");
            (
                node.position_in_set(),
                node.size_of_set_from_container(&common_filter),
            )
        };
        assert_eq!(
            member("first 2"),
            (Some(2), Some(if composed { 5 } else { 3 }))
        );
        assert_eq!(
            member("second 0"),
            (
                Some(if composed { 3 } else { 0 }),
                Some(if composed { 5 } else { 2 })
            )
        );
        assert_eq!(
            member("separator 0").0,
            None,
            "logical slots are not all members"
        );
    }
}

#[test]
pub(crate) fn rich_text_accessible_labels_follow_span_overrides_and_replacement() {
    use flui_painting::typography::TextSpan;
    use flui_widgets::Text;

    let content = |label: &str| {
        Text::rich(
            TextSpan::new("Dr.")
                .with_semantics_label(label)
                .with_child(TextSpan::new(" A.").with_semantics_label(" Alice")),
        )
    };
    let mut t = mounted(content("Doctor"), up_to(300.0));
    let paragraph = |t: &mut Tester| {
        let paragraph = t.frame().only::<RenderParagraph>().expect("one");
        (paragraph.render, paragraph.size)
    };
    let original = paragraph(&mut t);
    for label in ["Doctor", "Professor", "", "Doctor"] {
        replace(&mut t, up_to(300.0), content(label));
        let expected = format!("{label} Alice");
        let tree = t.platform().accessibility_tree();
        assert!(
            tree.find_by_label(&expected).is_ok(),
            "authored span labels must reach the published tree: {}",
            tree.describe()
        );
        assert!(tree.find_by_label("Dr. A.").is_err());
        assert_eq!(
            paragraph(&mut t),
            original,
            "labels do not change glyph geometry"
        );
    }
    t.finish();
}

#[test]
pub(crate) fn a_semantics_barrier_crosses_proxies_but_stops_at_its_boundary() {
    use flui_widgets::Column;

    let calls = Rc::new(Cell::new(0));
    let content = |blocking| {
        let calls = calls.clone();
        let label = |text| {
            Semantics::new()
                .container(true)
                .label(text)
                .child(SizedBox::new(20.0, 20.0))
        };
        Column::new((
            label("outside boundary"),
            Semantics::new().container(true).child(Column::new((
                Semantics::new()
                    .container(true)
                    .label("covered sibling")
                    .on_click(move |_| calls.set(calls.get() + 1))
                    .child(SizedBox::new(20.0, 20.0)),
                SizedBox::new(20.0, 20.0).child(
                    Semantics::new()
                        .block_previous_siblings(blocking)
                        .child(label("barrier child")),
                ),
                label("later sibling"),
            ))),
        ))
    };
    let mut t = mounted(content(false), up_to(200.0));
    t.pump();
    let covered = t
        .platform()
        .accessibility_tree()
        .find_by_label("covered sibling")
        .expect("premise: background is published")
        .id();
    for blocking in [false, true, false, true] {
        replace(&mut t, up_to(200.0), content(blocking));
        let tree = t.platform().accessibility_tree();
        assert_eq!(
            tree.find_by_label("covered sibling").is_ok(),
            !blocking,
            "{}",
            tree.describe()
        );
        for label in ["outside boundary", "barrier child", "later sibling"] {
            assert!(
                tree.find_by_label(label).is_ok(),
                "must retain {label}: {}",
                tree.describe()
            );
        }
        let before = calls.get();
        let result = t
            .platform()
            .accessibility_action(request(Action::Click, covered, None));
        assert_eq!(
            result.is_ok(),
            !blocking,
            "covered actions must lose authority"
        );
        assert_eq!(calls.get(), before + usize::from(!blocking));
    }
    t.finish();
}

#[test]
pub(crate) fn reading_ranks_reorder_published_siblings_after_local_updates() {
    use flui_widgets::Row;

    let item = |label: &str, rank: i32| {
        Semantics::new()
            .label(label)
            .reading_rank(rank)
            .container(true)
            .child(SizedBox::new(20.0, 20.0))
    };
    let content = |a, b| {
        Semantics::new()
            .container(true)
            .child(Row::new((item("A", a), item("B", b))))
    };
    let mut t = mounted(content(2, 1), up_to(100.0));
    t.pump();
    for (a, b, expected) in [
        (2, 1, ["B", "A"]),
        (0, 1, ["A", "B"]),
        (3, 1, ["B", "A"]),
        (1, 1, ["A", "B"]),
    ] {
        replace(&mut t, up_to(100.0), content(a, b));
        let tree = t.platform().accessibility_tree();
        let labels: Vec<_> = tree.nodes().filter_map(|node| node.label()).collect();
        assert_eq!(labels, expected, "published reading order for A={a}, B={b}");
    }
    t.finish();
}

#[test]
pub(crate) fn sliver_fade_keeps_geometry_and_retargets_paint_and_semantics() {
    use flui_animation::{Animation, AnimationController};
    use flui_widgets::{SliverFadeTransition, SliverToBoxAdapter, Viewport};
    use std::time::Duration;
    let first = Rc::new(AnimationController::builder(Duration::from_millis(100)).build());
    let view = |opacity: Rc<dyn Animation<f64>>| {
        Viewport::new(
            flui_rendering::view::ScrollPosition::fixed(0.0),
            (SliverFadeTransition::new(opacity).sliver(
                SliverToBoxAdapter::new().child(
                    Semantics::new()
                        .container(true)
                        .label("fading sliver")
                        .child(SizedBox::new(100.0, 50.0)),
                ),
            ),),
        )
    };
    let mut laid = lay_out(view(first.clone()), crate::common::tight(100.0, 100.0));
    laid.enable_semantics();
    laid.tick();
    let nodes = laid.find_all_by_render_type("RenderAnimatedOpacity");
    assert_eq!(nodes.len(), 1);
    let fade = nodes[0];
    let alpha = |laid: &crate::common::LaidOut| {
        laid.layer_tree().and_then(|tree| {
            tree.iter().find_map(|(_, node)| {
                if let flui_layer::Layer::Opacity(opacity) = node.layer() {
                    Some(opacity.alpha())
                } else {
                    None
                }
            })
        })
    };
    for value in [0.0, 0.5, 1.0, 0.0] {
        first.set_value(value).expect("no build is running");
        laid.tick();
        assert_eq!(
            laid.sliver_geometry(fade).scroll_extent,
            50.0,
            "fading must preserve scroll geometry"
        );
        assert_eq!(alpha(&laid), (value > 0.0 && value < 1.0).then_some(value));
        assert_eq!(
            laid.a11y_tree()
                .expect("semantics enabled")
                .find_by_label("fading sliver")
                .is_ok(),
            value > 0.0
        );
    }
    let second = Rc::new(AnimationController::builder(Duration::from_millis(100)).build());
    second.set_value(0.25).expect("no build is running");
    let second_witness = Rc::downgrade(&second);
    laid.pump_widget(view(second.clone()));
    assert_eq!(
        laid.find_all_by_render_type("RenderAnimatedOpacity"),
        [fade],
        "replacement preserves the render object"
    );
    assert_eq!(alpha(&laid), Some(0.25));
    first.set_value(0.75).expect("no build is running");
    laid.tick();
    assert_eq!(
        alpha(&laid),
        Some(0.25),
        "retired animation cannot update this presentation"
    );
    let first_witness = Rc::downgrade(&first);
    drop(first);
    assert!(
        first_witness.upgrade().is_none(),
        "replaced source ownership is released"
    );
    second.set_value(0.75).expect("no build is running");
    laid.tick();
    assert_eq!(alpha(&laid), Some(0.75));
    drop(laid);
    drop(second);
    assert!(
        second_witness.upgrade().is_none(),
        "unmounted fade releases its source without a proxy cycle"
    );
}

#[test]
pub(crate) fn sliver_annotations_update_and_exclude_without_adapting_geometry() {
    use flui_widgets::{SliverSemantics, SliverToBoxAdapter, Viewport};
    let content = |label: &str, excluding| {
        Viewport::new(
            flui_rendering::view::ScrollPosition::fixed(0.0),
            (SliverSemantics::new()
                .container(true)
                .explicit_child_nodes(true)
                .label(label)
                .exclude_semantics(excluding)
                .child(
                    SliverToBoxAdapter::new().child(
                        Semantics::new()
                            .container(true)
                            .label("section member")
                            .child(SizedBox::new(40.0, 30.0)),
                    ),
                ),),
        )
    };
    let mut t = mounted(content("section A", false), exactly(100.0, 100.0));
    let annotation = |t: &mut Tester| {
        let mut frame = t.frame();
        let annotation = frame.only::<Mounted<RenderSliverSemanticsAnnotations>>();
        annotation.expect("one")
    };
    let first = annotation(&mut t).render;
    for (label, excluding) in [
        ("section A", false),
        ("section B", true),
        ("section C", false),
    ] {
        replace(&mut t, exactly(100.0, 100.0), content(label, excluding));
        let tree = t.platform().accessibility_tree();
        assert!(tree.find_by_label(label).is_ok(), "{}", tree.describe());
        assert_eq!(tree.find_by_label("section member").is_ok(), !excluding);
        let annotation = annotation(&mut t);
        assert_eq!(annotation.render, first);
        let sliver = annotation.sliver.expect("it is laid out");
        assert_eq!(sliver.scroll_extent, 30.0);
    }
    t.finish();
}

#[test]
pub(crate) fn flow_repaint_and_delegate_replacement_update_accessible_children() {
    use flui_foundation::{
        ChangeNotifier, Listenable,
        geometry::{Matrix4, Size},
    };
    use flui_rendering::{
        constraints::BoxConstraints,
        delegates::{FlowDelegate, FlowPaintingContext},
    };
    use flui_widgets::Flow;
    use std::cell::Cell;

    #[derive(Debug)]
    struct Delegate {
        selected: Rc<Cell<usize>>,
        opacity: Rc<Cell<f64>>,
        notifier: Rc<ChangeNotifier>,
    }
    impl FlowDelegate for Delegate {
        fn size(&self, constraints: BoxConstraints) -> Size {
            constraints.biggest()
        }
        fn constraints_for_child(
            &self,
            _index: usize,
            constraints: BoxConstraints,
        ) -> BoxConstraints {
            BoxConstraints::loose(constraints.biggest())
        }
        fn paint_children(&self, context: &mut FlowPaintingContext<'_, '_>) {
            context.paint_child_with_opacity(
                self.selected.get(),
                Matrix4::IDENTITY,
                flui_rendering::traits::PaintOpacity::new(self.opacity.get()),
            );
        }
        fn should_relayout(&self, _old: &dyn FlowDelegate) -> bool {
            false
        }
        fn should_repaint(&self, _old: &dyn FlowDelegate) -> bool {
            true
        }
        fn repaint(&self) -> Option<Rc<dyn Listenable>> {
            Some(self.notifier.clone())
        }
    }
    let selected = Rc::new(Cell::new(0));
    let opacity = Rc::new(Cell::new(1.0));
    let notifier = Rc::new(ChangeNotifier::new());
    let view = |delegate: Delegate| {
        Flow::new(
            delegate,
            (
                Semantics::new()
                    .container(true)
                    .label("first flow child")
                    .child(SizedBox::new(20.0, 20.0)),
                Semantics::new()
                    .container(true)
                    .label("second flow child")
                    .child(SizedBox::new(20.0, 20.0)),
            ),
        )
    };
    let mut t = mounted(
        view(Delegate {
            selected: selected.clone(),
            opacity: opacity.clone(),
            notifier: notifier.clone(),
        }),
        up_to(100.0),
    );
    t.pump();
    for index in [0, 1, 0] {
        selected.set(index);
        notifier.notify_listeners();
        t.pump();
        let tree = t.platform().accessibility_tree();
        assert_eq!(tree.find_by_label("first flow child").is_ok(), index == 0);
        assert_eq!(tree.find_by_label("second flow child").is_ok(), index == 1);
    }
    for alpha in [0.0, 0.234_567_89, 1.0] {
        opacity.set(alpha);
        notifier.notify_listeners();
        t.pump();
        let tree = t.platform().accessibility_tree();
        assert_eq!(tree.find_by_label("first flow child").is_ok(), alpha > 0.0);
        assert!(tree.find_by_label("second flow child").is_err());
    }
    replace(
        &mut t,
        up_to(100.0),
        view(Delegate {
            selected: Rc::new(Cell::new(1)),
            opacity: Rc::new(Cell::new(1.0)),
            notifier: Rc::new(ChangeNotifier::new()),
        }),
    );
    assert_eq!(
        notifier.len(),
        0,
        "replacement cancels the old repaint source"
    );
    let tree = t.platform().accessibility_tree();
    assert!(tree.find_by_label("first flow child").is_err());
    assert!(tree.find_by_label("second flow child").is_ok());
    t.finish();
}

/// An agent reaches a custom painter's region on the hit rects it gave, where
/// the painter sits and where a clip leaves them: under padding, with a clip
/// that hides its first rect, the tap aims at its second and the region gets
/// it, through the window's input and as assistive technology alike.
///
/// Red-check: leave the hit rects in the painter's own coordinates (the clip
/// leaves none of them where the painter sits, so the region is not visible
/// and the tap is refused).
/// ```diff
/// /crates/flui-rendering/src/pipeline/owner/semantics.rs
/// -                    transformed_rect(to_root, hit_rect)?
/// +                    hit_rect
/// ```
#[test]
pub(crate) fn an_agent_reaches_a_painted_region_on_the_hit_rects_a_clip_leaves() {
    use std::cell::Cell;
    use std::rc::Rc;

    use flui_foundation::geometry::{EdgeInsets, Point, Rect, Size};
    use flui_protocol::input::{GestureOptions, InputPath, InputPolicy};
    use flui_rendering::delegates::{CustomPaintContext, CustomPainter};
    use flui_semantics::{SemanticsConfiguration, SemanticsRegion, SemanticsRegionKey};
    use flui_testing::fixture::Constrain;
    use flui_testing::scenario::{Tester, find};
    use flui_widgets::{ClipRect, CustomPaint, Padding, UnconstrainedBox};

    /// A 200×60 drawing whose control is drawn as two pieces: one at the top
    /// right, one at the bottom left.
    #[derive(Debug)]
    struct Split(Rc<Cell<u32>>);
    impl CustomPainter for Split {
        fn paint(&self, _ctx: &mut CustomPaintContext<'_>) {}
        fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
            false
        }
        fn semantics_regions(&self, size: Size) -> Vec<SemanticsRegion> {
            let taps = Rc::clone(&self.0);
            let mut config = SemanticsConfiguration::new();
            config.set_role(SemanticsRole::Button);
            config.set_label("split");
            config.add_action(
                SemanticsAction::Click,
                flui_semantics::SemanticsActionHandler::new(move |_| taps.set(taps.get() + 1)),
            );
            let mut region = SemanticsRegion::new(
                SemanticsRegionKey(1),
                Rect::from_origin_size(Point::ZERO, size),
                config,
            );
            region.hit_rects = Some(vec![
                Rect::from_ltwh(150.0, 0.0, 50.0, 20.0),
                Rect::from_ltwh(0.0, 40.0, 50.0, 20.0),
            ]);
            vec![region]
        }
    }

    let taps = Rc::new(Cell::new(0));
    // The clip shows the drawing's left 120 points: the top-right piece is cut.
    let mut t = Tester::mount(
        Constrain::loose(Size::new(400.0, 300.0)).child(
            Padding::new(EdgeInsets::new(100.0, 0.0, 0.0, 100.0)).child(
                SizedBox::new(120.0, 60.0).child(
                    ClipRect::new().child(
                        UnconstrainedBox::new()
                            .alignment(flui_painting::Alignment::TOP_LEFT)
                            .child(
                                CustomPaint::new()
                                    .size(Size::new(200.0, 60.0))
                                    .painter(Split(Rc::clone(&taps))),
                            ),
                    ),
                ),
            ),
        ),
    );
    let split = find::button("split");
    let mut assistive_technology = GestureOptions::default();
    assistive_technology.via = Some(InputPolicy::require(InputPath::Semantic));
    t.with(assistive_technology).tap(&split);
    assert_eq!(taps.get(), 1, "the region's click runs");
    t.tap(&split);
    t.expect_finding(
        flui_protocol::audit::AuditRule::NoKeyboard,
        "its detector stands alone, with no focus of its own",
    );
    t.finish();
}

#[test]
pub(crate) fn custom_painter_regions_follow_semantics_only_updates_and_layout_size() {
    use flui_foundation::geometry::{Point, Rect, Size};
    use flui_rendering::delegates::{CustomPaintContext, CustomPainter};
    use flui_semantics::{SemanticsConfiguration, SemanticsRegion, SemanticsRegionKey};
    use flui_widgets::CustomPaint;

    #[derive(Debug)]
    struct Painter {
        label: &'static str,
        rebuild_semantics: bool,
    }
    impl CustomPainter for Painter {
        fn paint(&self, _ctx: &mut CustomPaintContext<'_>) {}
        fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
            false
        }
        fn should_rebuild_semantics(&self, _old: &dyn CustomPainter) -> bool {
            self.rebuild_semantics
        }
        fn semantics_regions(&self, size: Size) -> Vec<SemanticsRegion> {
            let mut config = SemanticsConfiguration::new();
            config.set_label(self.label);
            vec![SemanticsRegion::new(
                SemanticsRegionKey(1),
                Rect::from_origin_size(Point::ZERO, Size::new(size.width / 2.0, size.height)),
                config,
            )]
        }
    }
    let view = |width, label, rebuild_semantics| {
        CustomPaint::new()
            .size(Size::new(width, 20.0))
            .painter(Painter {
                label,
                rebuild_semantics,
            })
    };
    let mut t = mounted(view(40.0, "first", true), up_to(200.0));
    t.pump();
    let identity = t
        .platform()
        .accessibility_tree()
        .find_by_label("first")
        .expect("initial painter contributes accessible content")
        .id();
    for (width, label, rebuild_semantics) in [(40.0, "relabelled", true), (60.0, "resized", false)]
    {
        replace(&mut t, up_to(200.0), view(width, label, rebuild_semantics));
        let tree = t.platform().accessibility_tree();
        let node = tree
            .find_by_label(label)
            .expect("current painter contributes accessible content");
        assert_eq!(
            node.id(),
            identity,
            "same host/key retains identity across widget updates"
        );
        let bounds = tree
            .window_bounds(&node)
            .expect("region has committed bounds");
        assert_eq!(
            (bounds.x1 - bounds.x0, bounds.y1 - bounds.y0),
            (width / 2.0, 20.0)
        );
    }
    t.finish();
}

/// A field's text runs keep their identities through an edit, a run the edit adds takes a
/// new one, and, once the identity space is exhausted, the
/// field is published without runs or selection rather than with runs it
/// cannot name.
#[test]
pub(crate) fn a_fields_runs_keep_their_identities_through_an_edit() {
    use flui_foundation::geometry::{Point, Rect, Size};
    use flui_rendering::delegates::{CustomPaintContext, CustomPainter};
    use flui_semantics::{
        SemanticsConfiguration, SemanticsRegion, SemanticsRegionKey, TextContent, TextRun,
        TextRunParts, TextRunPosition, TextRunSelection,
    };
    use flui_widgets::CustomPaint;

    /// A custom-drawn field: one run per line, each character ten wide.
    #[derive(Debug)]
    struct Field(&'static str);
    impl CustomPainter for Field {
        fn paint(&self, _ctx: &mut CustomPaintContext<'_>) {}
        fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
            false
        }
        fn should_rebuild_semantics(&self, _old: &dyn CustomPainter) -> bool {
            true
        }
        fn semantics_regions(&self, size: Size) -> Vec<SemanticsRegion> {
            let mut start = 0;
            let runs = self
                .0
                .split_inclusive('\n')
                .enumerate()
                .map(|(line, text)| {
                    let mut parts = TextRunParts::new(
                        text,
                        start,
                        line,
                        flui_foundation::TextDirection::Ltr,
                        Rect::from_origin_size(
                            Point::new(0.0, 10.0 * line as f64),
                            Size::new(10.0 * text.len() as f64, 10.0),
                        ),
                    );
                    for index in 0..text.len() {
                        parts.character_lengths.push(1);
                        parts.character_positions.push(10.0 * index as f32);
                        parts.character_widths.push(10.0);
                    }
                    parts.word_starts.push(0);
                    start += text.len();
                    TextRun::try_new(parts).expect("a fixture run is well formed")
                })
                .collect();
            let content = TextContent::try_new(runs)
                .expect("lines are contiguous")
                .with_selection(TextRunSelection::collapsed(TextRunPosition::new(0, 1)))
                .expect("the caret lies in the first line");
            let mut config = SemanticsConfiguration::new();
            config.set_role(SemanticsRole::TextInput);
            config.set_label("Name");
            config.set_value(self.0);
            config.set_text_content(content);
            vec![SemanticsRegion::new(
                SemanticsRegionKey(1),
                Rect::from_origin_size(Point::ZERO, size),
                config,
            )]
        }
    }
    let view = |text| {
        CustomPaint::new()
            .size(Size::new(100.0, 20.0))
            .painter(Field(text))
    };
    let mut laid = lay_out(view("ab\ncd"), loose(200.0));
    laid.enable_semantics();
    laid.tick();
    let runs = |laid: &crate::common::LaidOut| {
        let tree = laid.a11y_tree().expect("semantics enabled");
        let field = tree.find_by_label("Name").expect("the field is published");
        let selection = field.raw().text_selection().copied();
        (field.child_ids().to_vec(), selection)
    };
    let (first, selection) = runs(&laid);
    assert_eq!(first.len(), 2, "one run per line");
    assert_eq!(
        selection.map(|selection| selection.focus.node),
        Some(first[0]),
        "the caret names its run"
    );

    laid.pump_widget(view("ab\ncd"));
    assert_eq!(runs(&laid).0, first, "the same text keeps its runs");

    laid.pump_widget(view("ab\nce"));
    assert_eq!(runs(&laid).0, first, "an edited line keeps its run");

    laid.pump_widget(view("0\nab\nce"));
    let added = runs(&laid).0;
    assert_eq!(added[1..], first, "the lines an edit moved keep their runs");
    assert!(!first.contains(&added[0]), "a line added is a new run");

    laid.pipeline_owner()
        .with_mut(flui_rendering::pipeline::PipelineOwner::exhaust_semantics_identities);
    laid.pump_widget(view("0\nab\nce\nf"));
    let (withheld, selection) = runs(&laid);
    assert!(
        withheld.is_empty(),
        "no identity for the line added: no runs"
    );
    assert!(
        selection.is_none(),
        "and no selection on a run not published"
    );
}

#[test]
pub(crate) fn retained_visibility_hides_child_semantics_by_default() {
    use flui_widgets::Visibility;

    for (visible, maintain_semantics, announced) in [
        (true, false, true),
        (false, false, false),
        (false, true, true),
        (true, true, true),
    ] {
        let mut t = mounted(
            Visibility::new(
                Semantics::new()
                    .container(true)
                    .label("retained visibility child")
                    .child(SizedBox::new(40.0, 20.0)),
            )
            .visible(visible)
            .maintain_state(true)
            .maintain_animation(true)
            .maintain_size(true)
            .maintain_semantics(maintain_semantics),
            up_to(200.0),
        );
        t.pump();
        let tree = t.platform().accessibility_tree();
        assert_eq!(
            tree.find_by_label("retained visibility child").is_ok(),
            announced,
            "visible={visible}, maintain_semantics={maintain_semantics}: {}",
            tree.describe()
        );
        t.finish();
    }
}

/// A fully transparent `Opacity` or `SliverOpacity` hides its child's
/// semantics unless `always_include_semantics` keeps them; any positive
/// opacity publishes them. The first row mounts with the flag set at `0.0`,
/// and every later row is a rebuild of the same widget.
#[test]
pub(crate) fn transparent_opacity_hides_semantics_unless_always_included() {
    use flui_widgets::{Opacity, SliverOpacity, SliverToBoxAdapter, Viewport};

    const SEQUENCE: [(f64, bool, bool); 8] = [
        (0.0, true, true),
        (0.0, false, false),
        (0.1, false, true),
        (1.0, false, true),
        (0.0, false, false),
        (0.0, true, true),
        (1.0, true, true),
        (0.0, false, false),
    ];
    let labelled = |label: &'static str| {
        Semantics::new()
            .container(true)
            .label(label)
            .child(SizedBox::new(40.0, 20.0))
    };

    let boxed = |alpha, always| {
        Opacity::new(alpha)
            .always_include_semantics(always)
            .child(labelled("faded box"))
    };
    let (first_alpha, first_always, _) = SEQUENCE[0];
    let mut t = mounted(boxed(first_alpha, first_always), up_to(200.0));
    t.pump();
    for (index, (alpha, always, announced)) in SEQUENCE.into_iter().enumerate() {
        if index > 0 {
            replace(&mut t, up_to(200.0), boxed(alpha, always));
        }
        let tree = t.platform().accessibility_tree();
        assert_eq!(
            tree.find_by_label("faded box").is_ok(),
            announced,
            "Opacity({alpha}), always_include_semantics={always}: {}",
            tree.describe()
        );
        assert_eq!(
            t.frame()
                .only::<Mounted<RenderOpacity>>()
                .expect("one")
                .size,
            Some(Size::new(40.0, 20.0)),
            "a transparent child is still laid out"
        );
    }

    let sliver = |alpha, always| {
        Viewport::new(
            flui_rendering::view::ScrollPosition::fixed(0.0),
            (SliverOpacity::new(alpha)
                .always_include_semantics(always)
                .child(SliverToBoxAdapter::new().child(labelled("faded sliver"))),),
        )
    };
    t.finish();

    let mut t = mounted(sliver(first_alpha, first_always), exactly(100.0, 100.0));
    t.pump();
    for (index, (alpha, always, announced)) in SEQUENCE.into_iter().enumerate() {
        if index > 0 {
            replace(&mut t, exactly(100.0, 100.0), sliver(alpha, always));
        }
        let tree = t.platform().accessibility_tree();
        assert_eq!(
            tree.find_by_label("faded sliver").is_ok(),
            announced,
            "SliverOpacity({alpha}), always_include_semantics={always}: {}",
            tree.describe()
        );
    }
    t.finish();
}

#[test]
pub(crate) fn retained_visibility_updates_semantics_without_changing_layout() {
    use flui_widgets::Visibility;

    let view = |visible, maintain_semantics| {
        Visibility::new(
            Semantics::new()
                .container(true)
                .label("retained visibility child")
                .child(SizedBox::new(40.0, 20.0)),
        )
        .visible(visible)
        .maintain_state(true)
        .maintain_animation(true)
        .maintain_size(true)
        .maintain_semantics(maintain_semantics)
    };
    let mut t = mounted(view(true, false), up_to(200.0));
    t.pump();
    for (visible, maintain_semantics, announced) in [
        (true, false, true),
        (false, false, false),
        (false, true, true),
        (false, false, false),
        (true, true, true),
        (false, true, true),
        (true, false, true),
        (false, false, false),
    ] {
        replace(&mut t, up_to(200.0), view(visible, maintain_semantics));
        let tree = t.platform().accessibility_tree();
        assert_eq!(
            tree.find_by_label("retained visibility child").is_ok(),
            announced,
            "visible={visible}, maintain_semantics={maintain_semantics}: {}",
            tree.describe()
        );
        let kept = t.frame().only::<Mounted<RenderVisibility>>();
        assert_eq!(kept.expect("one").size, Some(Size::new(40.0, 20.0)));
    }
    t.finish();
}

// ===========================================================================
// RenderParagraph — plain text publishes its own label
// ===========================================================================

/// Merging collapses its descendants in the **accessibility tree**, not just in
/// the render tree.
///
/// The sibling tests above assert that `RenderMergeSemantics` mounts. That
/// proves the render object exists; it says nothing about what a screen reader
/// is handed, and the two are separated by the whole assemble-and-translate
/// path. This asserts the end product.
///
/// The premise runs first and is load-bearing: without the wrapper both labels
/// must be separately findable. A test that only checked "the children are not
/// findable" would pass just as well against a tree where they never
/// contributed semantics at all — which is the ordinary state of affairs for a
/// bare `SizedBox`, and why the children here carry real `Semantics`.
#[test]
pub(crate) fn merge_semantics_collapses_its_descendants_in_the_a11y_tree() {
    use flui_view::ViewExt as _;
    use flui_widgets::Column;

    let labelled = |text: &'static str| {
        Semantics::new()
            .container(true)
            .label(text)
            .child(SizedBox::new(40.0, 20.0))
    };

    // Premise: unmerged, each child is its own node.
    let mut apart = mounted(
        Column::new((labelled("first").boxed(), labelled("second").boxed())),
        up_to(200.0),
    );
    apart.pump();
    let apart_tree = apart.platform().accessibility_tree();
    assert!(
        apart_tree.find_by_label("first").is_ok() && apart_tree.find_by_label("second").is_ok(),
        "premise: without merging, both labels are separately findable — \
         otherwise the assertion below proves nothing. Tree was:\n{}",
        apart_tree.describe()
    );

    let mut merged = mounted(
        MergeSemantics::new().child(Column::new((
            labelled("first").boxed(),
            labelled("second").boxed(),
        ))),
        up_to(200.0),
    );
    merged.pump();
    let merged_tree = merged.platform().accessibility_tree();

    // The combined label is the assertion that distinguishes merging from
    // DESTROYING. "neither label is findable" plus "fewer nodes" would both
    // hold if the merge path dropped its descendants outright, or kept only
    // one of them — which is exclusion's contract, not merging's.
    assert!(
        merged_tree.find_by_label("first second").is_ok(),
        "merging must carry its descendants' labels into one node, combined \
         and in order. Tree was:\n{}",
        merged_tree.describe()
    );
    assert!(
        merged_tree.find_by_label("first").is_err() && merged_tree.find_by_label("second").is_err(),
        "and neither descendant may remain addressable on its own; a reader \
         should meet one node, not three. Tree was:\n{}",
        merged_tree.describe()
    );
    assert!(
        merged_tree.len() < apart_tree.len(),
        "the merged tree must have strictly fewer nodes than the unmerged one \
         ({} vs {})",
        merged_tree.len(),
        apart_tree.len()
    );
    apart.finish();
    merged.finish();
}

/// A fit change, which relayouts the box, moves the child's published
/// semantics with its pixels: `Contain` scales the 40×40 child to fill the
/// 200×200 box, `None` leaves it at its size, centred.
#[test]
pub(crate) fn a_fitted_child_moved_by_a_fit_change_moves_its_semantics() {
    use flui_painting::BoxFit;
    use flui_widgets::{FittedBox, Semantics};

    let fitted = |fit| {
        FittedBox::new().fit(fit).child(
            Semantics::new()
                .label("fitted")
                .child(SizedBox::new(40.0, 40.0)),
        )
    };
    let mut t = mounted(fitted(BoxFit::Contain), exactly(200.0, 200.0));
    t.pump();
    let bounds = |t: &mut Tester| {
        let tree = t.platform().accessibility_tree();
        let node = tree
            .find_by_label("fitted")
            .expect("the fitted child is published");
        let rect = tree.window_bounds(&node).expect("the node has bounds");
        (rect.x0, rect.x1)
    };
    assert_eq!(
        bounds(&mut t),
        (0.0, 200.0),
        "Contain: the child fills the box"
    );

    replace(&mut t, exactly(200.0, 200.0), fitted(BoxFit::None));
    t.pump();
    assert_eq!(
        bounds(&mut t),
        (80.0, 120.0),
        "None: the child keeps its size, centred"
    );
    t.finish();
}
/// Content painted in a viewport's cache extent, past its paint clip, is hidden
/// only on the node it forms: on its own it forms a hidden node (an annotated
/// node, an unannotated wrapper, a link region), and merged into a node in view
/// it leaves that node visible. A container and its child both past the clip
/// merge into one hidden node, as they merge in view.
#[test]
pub(crate) fn content_past_the_paint_clip_is_hidden_only_on_the_node_it_forms() {
    use flui_rendering::view::ScrollPosition;
    use flui_view::{BoxedView, ViewExt as _};
    use flui_widgets::{Column, SliverToBoxAdapter, Transform, Viewport};

    let labelled = |text: &'static str| {
        Semantics::new()
            .container(true)
            .label(text)
            .child(SizedBox::new(40.0, 20.0))
            .boxed()
    };
    // "outside" is laid out below "inside" but painted 150 lower, past the
    // 100-high viewport and inside its cache extent. The spacer makes the
    // content overflow the viewport, which only then clips what it paints.
    let row = || {
        Column::new((
            labelled("inside"),
            Transform::translate(0.0, 150.0).child(labelled("outside")),
            SizedBox::new(10.0, 300.0).boxed(),
        ))
    };
    let clipped = |content: BoxedView| {
        SizedBox::new(100.0, 100.0)
            .child(Viewport::new(
                ScrollPosition::fixed(0.0),
                (SliverToBoxAdapter::new().child(content),),
            ))
            .boxed()
    };
    // Whether the published node labelled `label` is hidden, read from the
    // whole update: the reachable tree leaves a hidden node out.
    let hidden = |view: BoxedView, label: &str| {
        let mut t = mounted(view, up_to(200.0));
        t.pump();
        let tree = t.platform().accessibility_tree();
        t.finish();
        tree.raw()
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some(label))
            .map_or_else(
                || panic!("no node labelled {label:?}\n{}", tree.describe()),
                |(_, node)| node.is_hidden(),
            )
    };

    assert!(
        hidden(clipped(row().boxed()), "outside"),
        "premise: unmerged, the content past the clip forms a hidden node"
    );
    assert!(
        !hidden(
            clipped(MergeSemantics::new().child(row()).boxed()),
            "inside outside"
        ),
        "the merged node's own rect overlaps the clip, so it is not hidden"
    );

    // An ordinary merge: an annotated child past the clip merges into a
    // labelled container whose own rect is in view, and the container stays
    // visible.
    let holder = || {
        Semantics::new()
            .container(true)
            .label("holder")
            .child(Column::new((
                SizedBox::new(40.0, 20.0).boxed(),
                Transform::translate(0.0, 150.0)
                    .child(Semantics::new().label("x").child(SizedBox::new(40.0, 20.0)))
                    .boxed(),
                SizedBox::new(10.0, 300.0).boxed(),
            )))
    };
    assert!(
        !hidden(clipped(holder().boxed()), "holder x"),
        "the container takes the label of content past the clip and stays visible"
    );

    // The container past the clip too: the child merges into it as it does in
    // view, and the one node they form is hidden.
    let hidden_holder = || {
        Column::new((
            Transform::translate(0.0, 150.0)
                .child(
                    Semantics::new()
                        .container(true)
                        .label("holder")
                        .child(Semantics::new().label("x").child(SizedBox::new(40.0, 20.0))),
                )
                .boxed(),
            SizedBox::new(10.0, 300.0).boxed(),
        ))
    };
    assert!(
        hidden(clipped(hidden_holder().boxed()), "holder x"),
        "a container and its child past the clip form one hidden node"
    );

    // An unannotated wrapper past the clip still forms a node of its own, the
    // node the clip's flag hides; the label inside is moved back into view.
    let wrapper = || {
        Column::new((
            Transform::translate(0.0, 150.0)
                .child(
                    SizedBox::new(40.0, 20.0)
                        .child(Transform::translate(0.0, -150.0).child(labelled("cached"))),
                )
                .boxed(),
            SizedBox::new(10.0, 300.0).boxed(),
        ))
    };
    let hidden_nodes = {
        let mut t = mounted(clipped(wrapper().boxed()), up_to(200.0));
        t.pump();
        let tree = t.platform().accessibility_tree();
        t.finish();
        tree.raw()
            .nodes
            .iter()
            .filter(|(_, node)| node.is_hidden())
            .count()
    };
    assert_eq!(
        hidden_nodes, 1,
        "the wrapper past the clip forms one hidden node"
    );
    assert!(
        !hidden(clipped(wrapper().boxed()), "cached"),
        "the label in view is not hidden"
    );

    // A text region: a link span past the clip forms a node of its own, which
    // the clip hides.
    let linked = || {
        use flui_painting::typography::TextSpan;
        use flui_widgets::Text;
        Column::new((
            Transform::translate(0.0, 150.0)
                .child(
                    Text::rich(TextSpan::new("go").with_link("app://go")).on_link(|_ctx, _link| {}),
                )
                .boxed(),
            SizedBox::new(10.0, 300.0).boxed(),
        ))
    };
    assert!(
        hidden(clipped(linked().boxed()), "go"),
        "a link region past the clip forms a hidden node"
    );
}

// ===========================================================================
// Actions: a platform request, routed back to the widget's own callback
// ===========================================================================

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_testing::a11y::{Action, ActionData, ActionRequest, NodeId, TreeId};
use flui_testing::widgets::LaidOut;
use flui_view::{SignalWriteExt as _, View};

use crate::common::{ProbeSignals, SignalProbe};

/// Retained overlay state remains live while its page is structurally absent
/// from both assembled semantics and the actual delivered update stream.
#[test]
pub(crate) fn a_covered_retained_form_stays_absent_after_a_late_controller_update() {
    use flui_interaction::focus::FocusNode;
    use flui_testing::a11y::A11yTree;
    use flui_testing::a11y::Role;
    use flui_view::ViewExt as _;
    use flui_widgets::{
        Column, Form, InsertPosition, Overlay, OverlayEntry, OverlayHandle, RawTextFormField, Text,
        TextEditingController,
    };
    use std::cell::RefCell;

    let controller = TextEditingController::with_text("retained draft");
    let focus = FocusNode::new();
    let calls = Rc::new(Cell::new(0_u32));
    let lower_controller = controller.clone();
    let lower_focus = Rc::clone(&focus);
    let lower_calls = Rc::clone(&calls);
    let lower = OverlayEntry::new(move |_ctx| {
        let calls = Rc::clone(&lower_calls);
        Form::new(Column::new((
            Text::new("Retained page").boxed(),
            RawTextFormField::new(lower_controller.clone())
                .focus_node(Rc::clone(&lower_focus))
                .boxed(),
            Semantics::new()
                .container(true)
                .role(SemanticsRole::Button)
                .label("Back")
                .on_click(move |_ctx| calls.set(calls.get() + 1))
                .child(SizedBox::new(80.0, 40.0))
                .boxed(),
        )))
        .boxed()
    });
    lower.set_maintain_state(true);
    let upper = OverlayEntry::new(move |_ctx| {
        Column::new((
            Semantics::new()
                .container(true)
                .label("Active page")
                .child(SizedBox::new(80.0, 30.0))
                .boxed(),
            Semantics::new()
                .container(true)
                .role(SemanticsRole::Button)
                .label("Back")
                .on_click(|_ctx| {})
                .child(SizedBox::new(80.0, 40.0))
                .boxed(),
        ))
        .boxed()
    });
    upper.set_opaque(true);
    let overlay = OverlayHandle::new();
    overlay.insert(&lower, &InsertPosition::Top);
    let mut laid = lay_out(Overlay::new(overlay.clone()), loose(300.0));
    laid.enable_semantics();
    laid.tick();
    let delivered = Rc::new(RefCell::new(
        laid.a11y_tree().expect("semantics enabled").raw().clone(),
    ));
    let sink = Rc::clone(&delivered);
    laid.pipeline_owner().with_mut(|owner| {
        owner.set_semantics_update_callback(Rc::new(move |update| {
            let ids: rustc_hash::FxHashSet<_> = update.nodes.iter().map(|(id, _)| *id).collect();
            assert_eq!(
                ids.len(),
                update.nodes.len(),
                "published packet repeats an identity"
            );
            let mut current = sink.borrow_mut();
            if let Some(tree) = &update.tree {
                current.tree = Some(tree.clone());
            }
            for (id, node) in &update.nodes {
                if let Some((_, previous)) = current.nodes.iter_mut().find(|(key, _)| key == id) {
                    previous.clone_from(node);
                } else {
                    current.nodes.push((*id, node.clone()));
                }
            }
            current.focus = update.focus;
            current.tree_id = update.tree_id;
        }));
    });
    let published = || A11yTree::new(delivered.borrow().clone());
    let before = published();
    let field = before
        .find(Role::TextInput)
        .expect("premise: lower Edit published");
    assert_eq!(field.value(), Some("retained draft"));
    assert_eq!(
        before.find_all(Role::Form).len(),
        1,
        "premise: lower Form published"
    );
    let lower_back = before
        .find_by_label("Back")
        .expect("premise: lower Back published")
        .id();
    laid.invoke_semantics_action(request(Action::Click, lower_back, None))
        .expect("lower action initially works");
    assert_eq!(calls.get(), 1);
    let bounds = before.window_bounds(&field).expect("lower editor laid out");
    laid.dispatch_pointer_down(bounds.x0 + 2.0, f64::midpoint(bounds.y0, bounds.y1));
    laid.dispatch_pointer_up(bounds.x0 + 2.0, f64::midpoint(bounds.y0, bounds.y1));
    laid.tick();
    assert!(
        focus.has_primary_focus(),
        "premise: retained editor really focused"
    );

    overlay.insert(&upper, &InsertPosition::Top);
    laid.tick();
    let covered = |laid: &LaidOut| {
        for (source, tree) in [
            ("assembled", laid.a11y_tree().expect("semantics enabled")),
            ("delivered", published()),
        ] {
            assert!(
                tree.find_by_label("Active page").is_ok(),
                "{source}: active page published"
            );
            let back = tree
                .find_by_label("Back")
                .expect("one active Back, no covered duplicate");
            assert_ne!(
                back.id(),
                lower_back,
                "{source}: Back belongs to active page"
            );
            assert!(
                tree.find_all(Role::Form).is_empty(),
                "{source}: covered Form disconnected"
            );
            assert!(
                tree.find_all(Role::TextInput).is_empty(),
                "{source}: covered Edit disconnected"
            );
        }
    };
    covered(&laid);
    assert!(
        laid.invoke_semantics_action(request(Action::Click, lower_back, None))
            .is_err(),
        "covered lower action refused even though its element is retained"
    );
    // This is a real public controller notification to the retained producer,
    // not input evidence or a forced root rebuild. Its old rect must not
    // authorize republishing the covered Form's cached semantic anchor.
    controller.set_text("late retained draft");
    for _ in 0..3 {
        laid.tick();
    }
    covered(&laid);
    assert_eq!(calls.get(), 1, "refused action had no callback effect");
    upper.remove();
    laid.tick();
    for tree in [laid.a11y_tree().expect("semantics enabled"), published()] {
        assert!(
            tree.find_all_by_label("Active page").is_empty(),
            "removed upper page disconnected"
        );
        assert_eq!(
            tree.find(Role::TextInput).expect("restored Edit").value(),
            Some("late retained draft")
        );
        assert_eq!(tree.find_all(Role::Form).len(), 1);
        assert_eq!(
            tree.find_by_label("Back")
                .expect("restored lower Back")
                .id(),
            lower_back
        );
    }
    laid.invoke_semantics_action(request(Action::Click, lower_back, None))
        .expect("restored lower action works");
    assert_eq!(calls.get(), 2);
}

/// Mounts `root` with semantics enabled and returns the single node carrying
/// `label`, together with a live view of the a11y tree.
///
/// The tree is returned alongside its own description so a failing assertion
/// can show what was actually there, matching this file's other a11y tests.
fn pump_labelled(root: impl View) -> (Tester, flui_testing::a11y::A11yTree, NodeId) {
    let mut t = mounted(root, up_to(200.0));
    t.pump();
    let tree = t.platform().accessibility_tree();
    let node_id = labelled_node(&tree);
    (t, tree, node_id)
}

/// The node carrying [`LABEL`] in `tree`.
fn labelled_node(tree: &flui_testing::a11y::A11yTree) -> NodeId {
    tree.find_by_label(LABEL)
        .unwrap_or_else(|error| {
            panic!(
                "expected one node labelled {LABEL:?}: {error}\n{}",
                tree.describe()
            )
        })
        .id()
}

/// A container node labelled [`LABEL`] around a fixed-size box, for the
/// action builders to decorate.
fn host() -> Semantics {
    Semantics::new().container(true).label(LABEL)
}

/// End a test whose handlers stand on [`host`], with no control for a key to reach.
fn finish_bare(mut t: Tester) {
    t.expect_finding(
        AuditRule::NoKeyboard,
        "the test puts its handlers on an annotation, which takes no focus",
    );
    t.finish();
}

/// The label every action test mounts under; unique within its own tree.
const LABEL: &str = "Action Host";

/// Builds an `ActionRequest` addressed at `node_id`.
fn request(action: Action, node_id: NodeId, data: Option<ActionData>) -> ActionRequest {
    ActionRequest {
        action,
        target_tree: TreeId::ROOT,
        target_node: node_id,
        data,
    }
}

/// A tap handler reaches its callback through a platform click request.
///
/// Two halves, and both are necessary: the node must *tell* the platform the
/// action exists, and pressing it must *do* something. A node that passes only
/// the first is the dead control this whole surface exists to rule out — an
/// action advertised outbound that nothing routes inbound.
#[test]
pub(crate) fn a_tap_handler_round_trips_from_a_platform_click_to_the_callback() {
    let activations = Rc::new(Cell::new(0_u32));
    let counted = Rc::clone(&activations);

    let (mut t, tree, node_id) = pump_labelled(
        host()
            .on_click(move |_ctx| counted.set(counted.get() + 1))
            .child(SizedBox::new(40.0, 20.0)),
    );

    assert!(
        tree.find_by_label(LABEL)
            .expect("node was located a moment ago")
            .supports_action(Action::Click),
        "a node with an on_tap handler must advertise a click, or no assistive \
         technology can reach it. Tree was:\n{}",
        tree.describe()
    );

    t.platform()
        .accessibility_action(request(Action::Click, node_id, None))
        .expect("a click on a node advertising one must resolve");

    assert_eq!(
        activations.get(),
        1,
        "the handler must have run exactly once"
    );
    finish_bare(t);
}

/// The screen reader's cursor, moved by the platform, tells the subtrees it
/// enters `true` and those it leaves `false`, once each, at the next frame;
/// moving within a subtree tells it nothing.
#[test]
pub(crate) fn the_assistive_cursor_entering_and_leaving_a_subtree_reaches_its_handler() {
    use flui_widgets::Row;

    let heard = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&heard);
    let item = |label: &'static str| {
        Semantics::new()
            .container(true)
            .label(label)
            .child(SizedBox::new(40.0, 20.0))
    };
    let mut t = mounted(
        Row::new((
            host()
                .on_assistive_focus_within(move |_ctx, within| record.borrow_mut().push(within))
                .child(Row::new((item("first"), item("second")))),
            item("outside"),
        )),
        up_to(400.0),
    );
    t.pump();
    let tree = t.platform().accessibility_tree();
    let node = |label: &str| {
        tree.find_by_label(label)
            .unwrap_or_else(|error| panic!("{label}: {error}\n{}", tree.describe()))
            .id()
    };
    let (first, second, outside) = (node("first"), node("second"), node("outside"));

    let steps: [(&str, Option<NodeId>, &[bool]); 5] = [
        ("onto an item of the group", Some(first), &[true]),
        ("to its sibling", Some(second), &[]),
        ("out of the group", Some(outside), &[false]),
        ("back in", Some(first), &[true]),
        ("off the tree", None, &[false]),
    ];
    for (step, target, expected) in steps {
        t.platform().move_assistive_focus(target);
        assert!(heard.borrow().is_empty(), "{step}: told before the frame");
        t.pump();
        assert_eq!(
            heard.borrow_mut().drain(..).collect::<Vec<_>>(),
            expected,
            "{step}"
        );
    }
    t.finish();
}

/// An action handler receives the dispatch's `EventContext`: its signal write
/// lands, and the signal's reader rebuilds on the next frame.
#[test]
pub(crate) fn an_action_handler_writes_a_signal_and_rebuilds_its_reader() {
    let probe = SignalProbe::new(|ProbeSignals { count, .. }| {
        host()
            .on_increment(move |ctx| count.update(ctx, |n| *n += 1))
            .child(SizedBox::new(40.0, 20.0))
    });
    let (mut t, _tree, node_id) = pump_labelled(probe.view());

    t.platform()
        .accessibility_action(request(Action::Increment, node_id, None))
        .expect("an increment on a node advertising one must resolve");
    assert_eq!(probe.value(), Ok(1), "the handler wrote through its ctx");

    t.pump();
    assert_eq!(
        probe.reads().last(),
        Some(&1),
        "the reader rebuilt with the write"
    );
    t.finish();
}

/// A handler whose write is refused (its signal's slot is released) is
/// reported at the dispatch boundary, and the next action still runs.
#[test]
pub(crate) fn a_refused_write_in_an_action_handler_is_reported_not_panicked() {
    let probe = SignalProbe::new(|ProbeSignals { count, released }| {
        host()
            .on_decrement(move |ctx| released.set(ctx, 1))
            .on_increment(move |ctx| count.set(ctx, 1))
            .child(SizedBox::new(40.0, 20.0))
    });
    let (mut t, _tree, node_id) = pump_labelled(probe.view());

    let (outcome, log) = flui_testing::log_capture::capture(|| {
        t.platform()
            .accessibility_action(request(Action::Decrement, node_id, None))
    });
    outcome.expect("a decrement on a node advertising one must resolve");
    assert!(
        log.contains("an event callback's signal write was refused"),
        "the refusal is logged at the dispatch boundary: {log}"
    );

    t.platform()
        .accessibility_action(request(Action::Increment, node_id, None))
        .expect("the node still resolves after a refused write");
    assert_eq!(probe.value(), Ok(1), "the next action still wrote");
    t.finish();
}

/// A handler is owner-local, so an action invoked with no UI runtime entered — a
/// caller holding a `SemanticsActionInvocation` outside the owner's
/// dispatch — has nowhere to run it: the action is dropped with a warning,
/// and nothing panics.
#[test]
pub(crate) fn an_action_invoked_outside_its_ui_runtime_is_dropped_with_a_warning() {
    let activations = Rc::new(Cell::new(0_u32));
    let counted = Rc::clone(&activations);
    let (mut t, _tree, node_id) = pump_labelled(
        host()
            .on_click(move |_ctx| counted.set(counted.get() + 1))
            .child(SizedBox::new(40.0, 20.0)),
    );

    let invocation = t
        .platform()
        .resolve_accessibility_action(&request(Action::Click, node_id, None))
        .expect("the node advertises a tap");
    let (did, log) = flui_testing::log_capture::capture(|| crate::common::run_here(invocation));

    assert_eq!(did, Ok(flui_widgets::ActionOutcome::NotPerformed));
    assert_eq!(activations.get(), 0, "the handler did not run");
    assert!(
        log.contains("a semantics action was dropped"),
        "the drop is reported: {log}"
    );

    t.platform()
        .accessibility_action(request(Action::Click, node_id, None))
        .expect("the same node resolves inside its ui_runtime");
    assert_eq!(
        activations.get(),
        1,
        "inside the ui_runtime the handler runs"
    );
    finish_bare(t);
}

/// A rebuild that hands the node a fresh closure — the ordinary case, a
/// closure literal in `build` — leaves the mounted configuration equal, so it
/// raises no semantics update, and the action runs the rebuilt closure rather
/// than the first one.
#[test]
pub(crate) fn rebuilding_with_fresh_handlers_keeps_the_configuration_and_runs_the_new_one() {
    let ran = Rc::new(Cell::new(0_u32));
    let tree_for = |version: u32| {
        let ran = Rc::clone(&ran);
        host()
            .on_click(move |_ctx| ran.set(version))
            .child(SizedBox::new(40.0, 20.0))
    };
    let (mut t, _tree, node_id) = pump_labelled(tree_for(1));
    let before = mounted_configuration(&mut t);

    replace(&mut t, up_to(200.0), tree_for(2));
    let after = mounted_configuration(&mut t);
    assert!(
        before == after,
        "a rebuild that changes only the closure must keep the configuration \
         equal, or every rebuild describes this node's semantics again"
    );

    t.platform()
        .accessibility_action(request(Action::Click, node_id, None))
        .expect("the rebuilt node still resolves a click");
    assert_eq!(ran.get(), 2, "the rebuilt closure ran, not the first one");
    finish_bare(t);
}

/// Unmounting a node releases its action table from the owner lane, so the
/// state a handler captures is dropped with the node rather than kept until
/// the UI runtime closes.
#[test]
pub(crate) fn unmounting_a_node_releases_its_action_table() {
    let captured = Rc::new(());
    let witness = Rc::downgrade(&captured);
    let activations = Rc::new(Cell::new(0_u32));
    let counted = Rc::clone(&activations);
    let mut t = Tester::mount(
        host()
            .on_click(move |_ctx| {
                std::hint::black_box(&captured);
                counted.set(counted.get() + 1);
            })
            .child(SizedBox::new(40.0, 20.0)),
    );
    let tree = t.platform().accessibility_tree();
    t.platform()
        .accessibility_action(request(Action::Click, labelled_node(&tree), None))
        .expect("a click on a node advertising one must resolve");
    assert_eq!(
        activations.get(),
        1,
        "the handler ran inside the ui_runtime"
    );

    t.replace_root(SizedBox::shrink());
    assert!(
        witness.upgrade().is_none(),
        "the unmounted node's handler, and what it captured, must leave the \
         owner lane with the node"
    );
    t.finish();
}

/// A node mounted with no owner advertises none of its actions: nothing
/// could run them, and an advertised action nothing runs is a dead control.
#[test]
pub(crate) fn a_detached_mount_advertises_no_actions() {
    use flui_view::RenderView as _;

    let render = host()
        .on_click(|_ctx| {})
        .create_render_object(&flui_view::RenderObjectContext::detached());
    let configuration = render.configuration().configuration();
    assert!(
        configuration.label().is_some(),
        "the detached node still carries its own configuration"
    );
    assert!(
        !configuration.has_action(SemanticsAction::Click),
        "a detached node must not advertise a tap it cannot run"
    );
}

/// The configuration the single `Semantics` wrapper has mounted.
fn mounted_configuration(t: &mut Tester) -> flui_semantics::SemanticsConfiguration {
    let mut wrappers = t
        .frame()
        .read_all::<Mounted<RenderSemanticsAnnotations>, _>(|wrapper| {
            wrapper.configuration().configuration().into_owned()
        });
    wrappers.retain(|(_, configuration)| configuration.label() == Some(LABEL));
    let [(_, configuration)] = &wrappers[..] else {
        panic!("one wrapper is labelled {LABEL}");
    };
    configuration.clone()
}

/// A set-value request that arrives without its text is refused, not emptied.
///
/// `""` is a thing a platform can legitimately mean — clear the field — so
/// synthesizing one for a request that lost its payload would turn a failure to
/// route into a silent erasure of whatever the field held. The request is
/// refused while it is decoded, before it reaches the node.
#[test]
pub(crate) fn a_set_value_request_without_its_text_is_refused_rather_than_emptied() {
    let seen: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&seen);

    let (mut t, _tree, node_id) = pump_labelled(
        host()
            .on_set_value(move |_ctx, text| sink.borrow_mut().push(text.to_owned()))
            .child(SizedBox::new(40.0, 20.0)),
    );

    let refused = t
        .platform()
        .accessibility_action(request(Action::SetValue, node_id, None));
    assert!(
        matches!(
            refused,
            Err(flui_testing::a11y::InvokeActionError::Decode(
                ActionDecodeError::MissingPayload { .. }
            ))
        ),
        "{refused:?}"
    );
    assert!(
        seen.borrow().is_empty(),
        "the handler must not run: an empty string is an edit the platform \
         never asked for",
    );
    t.finish();
}

/// Platform actions preserve direction and exact values across queued delivery.
/// The signal write forces the real frame producer to republish the result.
#[test]
pub(crate) fn queued_directional_actions_and_numeric_values_reach_the_frame_producer() {
    use flui_semantics::NumericRange;

    let state = Rc::new(Cell::new(false));
    let described = Rc::clone(&state);
    let expanded = SignalProbe::new(move |ProbeSignals { count, .. }| {
        let expand = Rc::clone(&described);
        let collapse = Rc::clone(&described);
        let toggle = Rc::clone(&described);
        host()
            .expandable(
                described.get(),
                move |ctx| {
                    expand.set(true);
                    count.set(ctx, 1)
                },
                move |ctx| {
                    collapse.set(false);
                    count.set(ctx, 0)
                },
            )
            .on_click(move |ctx| {
                let next = !toggle.get();
                toggle.set(next);
                count.set(ctx, u32::from(next))
            })
            .child(SizedBox::new(40.0, 20.0))
    });
    let (mut t, _, node_id) = pump_labelled(expanded.view());
    let listener = t.platform().accessibility_listener();
    listener(request(Action::Expand, node_id, None));
    listener(request(Action::Expand, node_id, None));
    t.pump();
    assert_eq!(expanded.value(), Ok(1), "two expands must not toggle twice");
    let tree = t.platform().accessibility_tree();
    let node = tree.find_by_label(LABEL).expect("control remains live");
    assert_eq!(node.raw().is_expanded(), Some(true));
    assert!(node.supports_action(Action::Collapse));
    assert!(!node.supports_action(Action::Expand));
    listener(request(Action::Collapse, node_id, None));
    listener(request(Action::Collapse, node_id, None));
    t.pump();
    assert_eq!(expanded.value(), Ok(0), "two collapses remain collapsed");
    listener(request(Action::Click, node_id, None));
    listener(request(Action::Expand, node_id, None));
    t.pump();
    assert_eq!(
        expanded.value(),
        Ok(1),
        "a pending pointer toggle cannot reverse an explicit expand"
    );

    let value = Rc::new(Cell::new(0.0_f64));
    let current = Rc::clone(&value);
    let numeric = SignalProbe::new(move |ProbeSignals { count, .. }| {
        let changed = Rc::clone(&current);
        host()
            .numeric_range(
                NumericRange::try_new(current.get(), 0.0, 10.0, 1.0).expect("finite fixture"),
            )
            .on_set_numeric_value(move |ctx, exact| {
                changed.set(exact);
                count.update(ctx, |n| *n += 1)
            })
            .child(SizedBox::new(40.0, 20.0))
    });
    let (mut t, _, node_id) = pump_labelled(numeric.view());
    let listener = t.platform().accessibility_listener();
    listener(request(
        Action::SetValue,
        node_id,
        Some(ActionData::NumericValue(2.375)),
    ));
    t.pump();
    assert_eq!(
        value.get(),
        2.375,
        "the step must not round the requested value"
    );
    assert_eq!(numeric.value(), Ok(1));
    let tree = t.platform().accessibility_tree();
    let node = tree
        .find_by_label(LABEL)
        .expect("range control remains live");
    assert_eq!(node.raw().numeric_value(), Some(2.375));
    assert_eq!(node.raw().min_numeric_value(), Some(0.0));
    assert_eq!(node.raw().max_numeric_value(), Some(10.0));
    assert_eq!(node.raw().numeric_value_step(), Some(1.0));
    for rejected in [f64::NAN, f64::INFINITY, -0.5, 10.5] {
        listener(request(
            Action::SetValue,
            node_id,
            Some(ActionData::NumericValue(rejected)),
        ));
        t.pump();
        assert_eq!(
            value.get(),
            2.375,
            "invalid numeric payload reached the callback"
        );
        assert_eq!(
            numeric.value(),
            Ok(1),
            "rejected request must not perform a signal write"
        );
    }
    listener(request(
        Action::SetValue,
        node_id,
        Some(ActionData::NumericValue(10.0)),
    ));
    t.pump();
    assert_eq!(
        value.get(),
        10.0,
        "the next valid request survives rejected values"
    );
    assert_eq!(numeric.value(), Ok(2));
    finish_bare(t);
}

/// Native range metadata cannot admit non-finite values or reversed bounds.
#[test]
pub(crate) fn numeric_range_admission_and_owner_payload_validation() {
    use flui_semantics::{NumericRange, NumericRangeError};
    for (value, min, max, step, error) in [
        (f64::NAN, 0.0, 1.0, 1.0, NumericRangeError::NonFinite),
        (
            0.0,
            f64::NEG_INFINITY,
            1.0,
            1.0,
            NumericRangeError::NonFinite,
        ),
        (0.0, 1.0, 0.0, 1.0, NumericRangeError::ReversedBounds),
        (2.0, 0.0, 1.0, 1.0, NumericRangeError::ValueOutOfRange),
        (0.0, 0.0, 1.0, 0.0, NumericRangeError::NonPositiveStep),
    ] {
        assert_eq!(NumericRange::try_new(value, min, max, step), Err(error));
    }
    let count = Rc::new(Cell::new(0));
    let changed = Rc::clone(&count);
    let (mut t, tree, node_id) = pump_labelled(
        host()
            .numeric_range(
                NumericRange::try_new(4.0, 4.0, 4.0, 1.0).expect("zero-span range is valid"),
            )
            .on_set_numeric_value(move |_ctx, value| {
                assert_eq!(value, 4.0);
                changed.set(changed.get() + 1);
            })
            .child(SizedBox::new(40.0, 20.0)),
    );
    assert!(
        tree.find_by_label(LABEL)
            .expect("range exists")
            .supports_action(Action::SetValue)
    );
    for data in [
        ActionData::NumericValue(4.1),
        ActionData::Value("4.1".into()),
        ActionData::Value("four".into()),
    ] {
        let refused = request(Action::SetValue, node_id, Some(data));
        let refused = t.platform().resolve_accessibility_action(&refused);
        assert!(refused.is_err(), "malformed numeric request was admitted");
    }
    assert_eq!(count.get(), 0);
    t.platform()
        .accessibility_action(request(
            Action::SetValue,
            node_id,
            Some(ActionData::NumericValue(4.0)),
        ))
        .expect("exact zero-span value is admitted");
    assert_eq!(count.get(), 1);
    finish_bare(t);
}

/// A horizontal scrollable's item step is a character, as AccessKit defines
/// it for horizontal scrolling: 16 by default, not the vertical line.
#[test]
pub(crate) fn a_horizontal_item_scroll_moves_one_character() {
    use flui_widgets::{ScrollController, ScrollView, SingleChildScrollView};

    let scroll = ScrollController::new();
    let (mut t, tree, _host) = pump_labelled(
        host().child(
            SingleChildScrollView::new()
                .scroll_direction(flui_foundation::geometry::Axis::Horizontal)
                .controller(scroll.clone())
                .child(SizedBox::new(1000.0, 40.0)),
        ),
    );
    let scroller = tree
        .nodes()
        .find(|node| node.supports_action(Action::ScrollRight))
        .unwrap_or_else(|| {
            panic!(
                "a horizontal scrollable scrolls right:\n{}",
                tree.describe()
            )
        })
        .id();
    t.platform()
        .accessibility_action(request(
            Action::ScrollRight,
            scroller,
            Some(flui_testing::a11y::ActionData::ScrollUnit(
                flui_testing::a11y::ScrollUnit::Item,
            )),
        ))
        .expect("an item scroll-right resolves");
    t.pump();
    assert_eq!(scroll.pixels(), 16.0, "an item step moves one character");
    t.finish();
}

/// `MergeSemantics` over a scroll view folds the viewport into the merged
/// node and keeps the scroll position's slider a child node of its own, as
/// it is outside a merge: a `ScrollView` publishes no numeric range (the
/// harness fails a frame that publishes an inapplicable attribute), and a
/// screen reader still scrolls the merged node.
#[test]
pub(crate) fn merge_semantics_over_a_scroll_view_keeps_its_position_slider() {
    use flui_view::{BoxedView, ViewExt as _};
    use flui_widgets::{ListView, ScrollController, SingleChildScrollView};

    type Build = fn(ScrollController) -> BoxedView;
    let views: [(&str, Build); 2] = [
        ("SingleChildScrollView", |scroll| {
            SingleChildScrollView::new()
                .controller(scroll)
                .child(SizedBox::new(100.0, 1000.0))
                .boxed()
        }),
        ("ListView", |scroll| {
            ListView::builder(20, 50.0, |_| Some(SizedBox::new(100.0, 50.0).boxed()))
                .controller(scroll)
                .boxed()
        }),
    ];
    for (name, view) in views {
        let scroll = ScrollController::new();
        let (mut t, tree, merged) = pump_labelled(
            MergeSemantics::new()
                .child(host().child(SizedBox::new(100.0, 100.0).child(view(scroll.clone())))),
        );
        let node = tree
            .nodes()
            .find(|node| node.id() == merged)
            .expect("the labelled node is in the tree");
        assert_eq!(
            node.raw().role(),
            flui_testing::a11y::Role::ScrollView,
            "{name}: the merged node is the scroll view. Tree was:\n{}",
            tree.describe()
        );
        assert!(
            node.supports_action(Action::ScrollDown),
            "{name}: the merged node scrolls. Tree was:\n{}",
            tree.describe()
        );
        let sliders = tree
            .nodes()
            .filter(|node| node.raw().role() == flui_testing::a11y::Role::Slider)
            .count();
        assert_eq!(
            sliders,
            1,
            "{name}: the position slider keeps its own node. Tree was:\n{}",
            tree.describe()
        );
        t.platform()
            .accessibility_action(request(Action::ScrollDown, merged, None))
            .expect("scroll-down resolves on the merged node");
        t.pump();
        assert!(scroll.pixels() > 0.0, "{name}: scroll-down moved the view");
        t.finish();
    }
}

/// A screen reader scrolls a list through the same position a drag drives:
/// the scrollable advertises scroll-down/up, and each page request moves the
/// offset by most of a viewport and each item request by one line, clamped to
/// the extents.
#[test]
pub(crate) fn assistive_scroll_actions_move_a_scrollable() {
    use flui_widgets::{ScrollController, ScrollView, SingleChildScrollView};

    let scroll = ScrollController::new();
    scroll
        .update_dimensions(100.0, 0.0, 900.0)
        .expect("ordered extents");
    let (mut t, tree, _host) = pump_labelled(
        host().child(
            SingleChildScrollView::new()
                .controller(scroll.clone())
                .child(SizedBox::new(100.0, 1000.0)),
        ),
    );
    let scroller = tree
        .nodes()
        .find(|node| node.supports_action(Action::ScrollDown))
        .unwrap_or_else(|| {
            panic!(
                "a scrollable must advertise scroll-down to assistive technology. \
                 Tree was:\n{}",
                tree.describe()
            )
        });
    assert!(
        !scroller.supports_action(Action::ScrollUp),
        "blocked direction is omitted"
    );
    assert_eq!(scroller.raw().role(), flui_testing::a11y::Role::ScrollView);
    let scroller = scroller.id();

    t.platform()
        .accessibility_action(request(Action::ScrollDown, scroller, None))
        .expect("scroll-down resolves");
    t.pump();
    let after_down = scroll.pixels();
    assert!(
        after_down > 0.0,
        "scroll-down moved the list, got {after_down}"
    );

    t.platform()
        .accessibility_action(request(Action::ScrollUp, scroller, None))
        .expect("scroll-up resolves");
    t.pump();
    assert_eq!(scroll.pixels(), 0.0, "scroll-up returns to the start");

    // An item step moves one wheel line (53 by default), not a page.
    t.platform()
        .accessibility_action(request(
            Action::ScrollDown,
            scroller,
            Some(flui_testing::a11y::ActionData::ScrollUnit(
                flui_testing::a11y::ScrollUnit::Item,
            )),
        ))
        .expect("an item scroll-down resolves");
    t.pump();
    assert!(
        after_down > 53.0,
        "the page step exceeds a line: {after_down}"
    );
    assert_eq!(scroll.pixels(), 53.0, "an item step moves one line");
    t.platform()
        .accessibility_action(request(Action::ScrollUp, scroller, None))
        .expect("scroll-up resolves");
    t.pump();
    let adjustment = t
        .platform()
        .accessibility_tree()
        .nodes()
        .find(|node| node.supports_action(Action::SetValue) && node.raw().numeric_value().is_some())
        .expect("native scroll adjustment")
        .id();
    t.platform()
        .accessibility_action(request(
            Action::SetValue,
            adjustment,
            Some(flui_testing::a11y::ActionData::NumericValue(160.0)),
        ))
        .expect("native range action resolves on the concrete scrollable");
    t.pump();
    assert_eq!(scroll.pixels(), 160.0);
    let republished = t.platform().accessibility_tree();
    let republished = republished
        .nodes()
        .find(|node| node.id() == scroller)
        .expect("same scroll node");
    assert!(republished.supports_action(Action::ScrollUp));
    let published = t.platform().accessibility_tree();
    assert_eq!(
        published
            .nodes()
            .find(|node| node.id() == adjustment)
            .expect("adjuster")
            .raw()
            .numeric_value(),
        Some(160.0)
    );
    t.finish();
}

// ===========================================================================
// Published bounds are physical pixels
// ===========================================================================

/// Running slides publish their current bounds, including unchanged
/// transformed ancestors reconstructed for a partial semantics pass.
#[test]
pub(crate) fn animated_slide_publishes_bounds_at_its_current_sample() {
    use flui_animation::Animatable;
    use flui_animation::{Animation, AnimationController, Tween};
    use flui_foundation::TextDirection;
    use flui_foundation::geometry::Matrix4;
    use flui_objects::TranslationFraction;
    use flui_painting::Alignment;
    use flui_view::ViewExt;
    use flui_widgets::{Align, SlideTransition, Transform};
    use std::rc::Rc;
    use std::time::Duration;

    for (direction, anchored) in [
        (TextDirection::Ltr, false),
        (TextDirection::Rtl, false),
        (TextDirection::Ltr, true),
        (TextDirection::Rtl, true),
    ] {
        let controller = AnimationController::builder(Duration::from_secs(1)).build();
        let scalar: Rc<dyn Animation<f64>> = Rc::new(controller.clone());
        let position = Rc::new(
            Tween::new(
                TranslationFraction::ZERO,
                TranslationFraction::new(2.0, 1.0),
            )
            .animate(scalar),
        );
        let slide = SlideTransition::new(position)
            .child(
                Semantics::new()
                    .container(true)
                    .role(SemanticsRole::Button)
                    .label("Moving control")
                    .child(SizedBox::new(40.0, 40.0)),
            )
            .text_direction(direction);
        // The pass keeps everything beside the nested boundary, whose unchanged
        // ancestors still contribute translation and scale.
        let (content, x, y, sx, sy) = if anchored {
            (
                Transform::new(
                    Matrix4::translation(10.0, 5.0, 0.0) * Matrix4::scaling(1.25, 1.5, 1.0),
                )
                .child(
                    Semantics::new()
                        .container(true)
                        .label("Motion group")
                        .child(slide),
                )
                .boxed(),
                90.0,
                85.0,
                1.25,
                1.5,
            )
        } else {
            (slide.boxed(), 80.0, 80.0, 1.0, 1.0)
        };
        let mut t = mounted(
            Align::new(Alignment::CENTER).child(content),
            exactly(200.0, 200.0),
        );
        t.pump();
        assert_rect_near(
            effective_bounds(&t.platform().accessibility_tree(), "Moving control"),
            (x, y, x + 40.0 * sx, y + 40.0 * sy),
            "initial control",
        );
        for elapsed in [0.25, 0.5] {
            controller.set_value(elapsed).expect("no build runs");
            t.pump();
            let dx = sx
                * 80.0
                * elapsed
                * if direction == TextDirection::Rtl {
                    -1.0
                } else {
                    1.0
                };
            let dy = sy * 40.0 * elapsed;
            assert_rect_near(
                effective_bounds(&t.platform().accessibility_tree(), "Moving control"),
                (x + dx, y + dy, x + 40.0 * sx + dx, y + 40.0 * sy + dy),
                "current animation sample",
            );
        }
        t.finish();
    }
}

#[test]
pub(crate) fn animated_scale_and_rotation_publish_clipped_bounds() {
    use flui_animation::Animatable;
    use flui_animation::{Animation, AnimationController, Tween};
    use flui_painting::Alignment;
    use flui_view::ViewExt;
    use flui_widgets::{Align, ClipRect, RotationTransition, ScaleTransition, Transform};
    use std::rc::Rc;
    use std::time::Duration;

    for (rotation, clipped, expected) in [
        (false, false, (40.0, 70.0, 160.0, 130.0)),
        (false, true, (60.0, 80.0, 140.0, 120.0)),
        (true, false, (80.0, 60.0, 120.0, 140.0)),
        (true, true, (80.0, 80.0, 120.0, 120.0)),
    ] {
        let controller = AnimationController::builder(Duration::from_secs(1)).build();
        let scalar: Rc<dyn Animation<f64>> = Rc::new(controller.clone());
        let child = Semantics::new()
            .container(true)
            .role(SemanticsRole::Button)
            .label("Projected control")
            .child(SizedBox::new(40.0, 20.0));
        let transition = if rotation {
            RotationTransition::new(Rc::new(Tween::new(0.0, 0.5).animate(scalar)))
                .child(child)
                .boxed()
        } else {
            ScaleTransition::new(Rc::new(Tween::new(1.0, 2.0).animate(scalar)))
                .child(child)
                .boxed()
        };
        let content = if clipped {
            ClipRect::new().child(transition).boxed()
        } else {
            transition
        };
        let mut t = mounted(
            Align::new(Alignment::CENTER).child(Transform::scale(2.0, 2.0).child(content)),
            exactly(200.0, 200.0),
        );
        t.pump();
        assert_rect_near(
            effective_bounds(&t.platform().accessibility_tree(), "Projected control"),
            (60.0, 80.0, 140.0, 120.0),
            "scaled ancestor",
        );
        controller.set_value(0.5).expect("no build runs");
        t.pump();
        assert_rect_near(
            effective_bounds(&t.platform().accessibility_tree(), "Projected control"),
            expected,
            "rotated or scaled control under a transformed clip",
        );
        t.finish();
    }
}

#[test]
pub(crate) fn unrepresentable_projected_bounds_are_withdrawn_and_recover() {
    use flui_foundation::geometry::Matrix4;
    use flui_painting::Alignment;
    use flui_widgets::{Align, Transform};

    let view = |scale| {
        Align::new(Alignment::CENTER).child(
            Transform::new(Matrix4::scaling(scale, scale, 1.0)).child(
                Semantics::new()
                    .container(true)
                    .label("Finite projection")
                    .child(SizedBox::new(40.0, 20.0)),
            ),
        )
    };
    let mut t = mounted(view(1.0), exactly(200.0, 200.0));
    t.pump();
    assert_rect_near(
        effective_bounds(&t.platform().accessibility_tree(), "Finite projection"),
        (80.0, 90.0, 120.0, 110.0),
        "initial finite projection",
    );
    replace(&mut t, exactly(200.0, 200.0), view(f64::MAX));
    assert!(
        t.platform()
            .accessibility_tree()
            .find_by_label("Finite projection")
            .is_err(),
        "finite matrix entries whose corner arithmetic overflows cannot publish a bound"
    );
    replace(&mut t, exactly(200.0, 200.0), view(1.0));
    assert_rect_near(
        effective_bounds(&t.platform().accessibility_tree(), "Finite projection"),
        (80.0, 90.0, 120.0, 110.0),
        "recovered finite projection",
    );
    t.finish();
}

/// Where an AccessKit adapter places the labelled node: its bounds under
/// its own transform and every ancestor's, which AccessKit defines as
/// physical pixels relative to the window's client area.
fn effective_bounds(
    tree: &flui_testing::a11y::A11yTree,
    label: &str,
) -> flui_testing::a11y::A11yRect {
    let update = tree.raw();
    let parent_of = |id| {
        update
            .nodes
            .iter()
            .find(|(_, node)| node.children().contains(&id))
            .map(|(key, node)| (*key, node))
    };
    let (target, node) = update
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some(label))
        .expect("the labelled node is published");
    let mut rect = node.bounds().expect("the labelled node has bounds");
    if let Some(transform) = node.transform() {
        rect = transform.transform_rect_bbox(rect);
    }
    let mut current = *target;
    while let Some((parent, parent_node)) = parent_of(current) {
        if let Some(transform) = parent_node.transform() {
            rect = transform.transform_rect_bbox(rect);
        }
        current = parent;
    }
    rect
}

fn assert_rect_near(
    actual: flui_testing::a11y::A11yRect,
    expected: (f64, f64, f64, f64),
    what: &str,
) {
    let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
    assert!(
        close(actual.x0, expected.0)
            && close(actual.y0, expected.1)
            && close(actual.x1, expected.2)
            && close(actual.y1, expected.3),
        "{what}: published {actual:?}, expected {expected:?}"
    );
}

/// A window at 150% publishes physical bounds, and a scale change
/// republishes them.
///
/// The button sits 30 logical pixels down a column inside a scrollable
/// scrolled by 10, so its logical rect starts at y = 20: the
/// scroll offset and the parent offset reach the published rect before the
/// window's scale multiplies it. Assistive technology hit-tests and draws its
/// highlight from these numbers; at the logical size it lands on two thirds
/// of the control.
#[test]
pub(crate) fn published_bounds_are_physical_and_follow_the_scale_factor() {
    use flui_view::ViewExt as _;
    use flui_widgets::{Column, ScrollController, ScrollView, SingleChildScrollView};
    use std::cell::RefCell;

    let controller = ScrollController::new();
    let content = Column::new((
        SizedBox::new(200.0, 30.0).boxed(),
        Semantics::new()
            .container(true)
            .role(SemanticsRole::Button)
            .label("Physical")
            .on_click(|_ctx| {})
            .child(SizedBox::new(200.0, 40.0))
            .boxed(),
        SizedBox::new(200.0, 600.0).boxed(),
    ));
    let mut laid = lay_out(
        SingleChildScrollView::new()
            .controller(controller.clone())
            .child(content.boxed()),
        crate::common::tight(200.0, 200.0),
    );

    let delivered: Rc<RefCell<Option<flui_testing::a11y::A11yTree>>> = Rc::new(RefCell::new(None));
    let sink = Rc::clone(&delivered);
    laid.pipeline_owner().with_mut(|owner| {
        owner.set_device_pixel_ratio(
            flui_foundation::geometry::DevicePixelRatio::try_new(1.5).expect("a ratio in range"),
        );
        owner.set_semantics_update_callback(Rc::new(move |update| {
            let mut mirror = sink.borrow_mut();
            let Some(current) = mirror.as_ref() else {
                *mirror = Some(flui_testing::a11y::A11yTree::new(update.clone()));
                return;
            };
            let mut merged = current.raw().clone();
            for (id, node) in &update.nodes {
                if let Some((_, previous)) = merged.nodes.iter_mut().find(|(key, _)| key == id) {
                    previous.clone_from(node);
                } else {
                    merged.nodes.push((*id, node.clone()));
                }
            }
            *mirror = Some(flui_testing::a11y::A11yTree::new(merged));
        }));
    });
    laid.enable_semantics();
    laid.tick();
    controller.jump_to(10.0).expect("no build is running");
    laid.tick();

    let published = || {
        delivered
            .borrow()
            .clone()
            .expect("the adapter was published to")
    };
    // The column offset (30) less the scroll offset (10) reaches the rect, over the button's 40
    // logical pixels of height; its width is the window's, which has 200 pixels at every ratio.
    let scaled = |ratio: f64| (0.0, 20.0 * ratio, 200.0, 60.0 * ratio);
    assert_rect_near(
        effective_bounds(&published(), "Physical"),
        scaled(1.5),
        "at a ratio of 1.5",
    );

    // Moving the window to a 200% monitor: the adapter must hear the new
    // scale.
    laid.pipeline_owner().with_mut(|owner| {
        owner.set_device_pixel_ratio(
            flui_foundation::geometry::DevicePixelRatio::try_new(2.0).expect("a ratio in range"),
        );
    });
    laid.tick();
    assert_rect_near(
        effective_bounds(&published(), "Physical"),
        scaled(2.0),
        "after the ratio changed to 2.0",
    );
}

/// Custom actions from two `Semantics` sharing one node are both offered, the
/// inner one's after the outer one's, and each request runs the handler its
/// own widget registered, though the merge published the inner action under
/// another id than the one its widget gave it.
#[test]
pub(crate) fn merged_custom_actions_each_reach_their_own_handler() {
    let ran = Rc::new(RefCell::new(Vec::new()));
    let (outer, inner) = (Rc::clone(&ran), Rc::clone(&ran));
    let (mut t, tree, node_id) = pump_labelled(
        host()
            .custom_action("Archive", move |_ctx| outer.borrow_mut().push("archive"))
            .child(
                Semantics::new()
                    .custom_action("Delete", move |_ctx| inner.borrow_mut().push("delete"))
                    .child(SizedBox::new(40.0, 20.0)),
            ),
    );
    let published: Vec<(i32, String)> = tree
        .find_by_label(LABEL)
        .expect("node was located a moment ago")
        .raw()
        .custom_actions()
        .iter()
        .map(|action| (action.id, action.description.clone()))
        .collect();
    assert_eq!(
        published,
        [(1, "Archive".to_owned()), (2, "Delete".to_owned())],
        "both widgets' actions are offered on the one node. Tree was:\n{}",
        tree.describe()
    );

    for id in [2, 1] {
        t.platform()
            .accessibility_action(request(
                Action::CustomAction,
                node_id,
                Some(ActionData::CustomAction(id)),
            ))
            .expect("a published custom action resolves");
    }
    assert_eq!(
        *ran.borrow(),
        ["delete", "archive"],
        "each ran its own handler"
    );
    t.finish();
}

/// A `MergeSemantics` node runs the handler of the control whose state it
/// announces, whichever comes first in reading order, and a plain activation
/// runs the first handler (ADR-0392).
#[test]
pub(crate) fn a_merged_action_runs_the_control_whose_state_it_announces() {
    use flui_widgets::Column;

    type Ran = Rc<RefCell<Vec<&'static str>>>;
    let tapper = |ran: &Ran, name: &'static str, semantics: Semantics| {
        let ran = Rc::clone(ran);
        semantics
            .on_click(move |_ctx| ran.borrow_mut().push(name))
            .child(SizedBox::new(40.0, 20.0))
    };
    // A part by name: a header declares a collapsed disclosure, a switch an
    // off switch, a tab an unselected selectable, any other name a plain tap.
    let part = |ran: &Ran, name: &'static str| {
        let semantics = match name {
            "header" => Semantics::new().expanded(false),
            "switch" => Semantics::new().switch(false),
            "tab" => Semantics::new().selected(false),
            _ => Semantics::new(),
        };
        tapper(ran, name, semantics)
    };

    for (first, second, action, runs, why) in [
        (
            "button",
            "second",
            Action::Click,
            "button",
            "two buttons: the first",
        ),
        (
            "button",
            "header",
            Action::Expand,
            "header",
            "a disclosure after a button",
        ),
        (
            "header",
            "button",
            Action::Expand,
            "header",
            "a disclosure before a button",
        ),
        (
            "button",
            "switch",
            Action::Click,
            "switch",
            "a switch after a tile's tap",
        ),
        (
            "switch",
            "button",
            Action::Click,
            "switch",
            "a switch before a tile's tap",
        ),
        (
            "header",
            "switch",
            Action::Click,
            "switch",
            "a switch owns the click a disclosure would route",
        ),
        (
            "button",
            "tab",
            Action::Click,
            "tab",
            "a selectable after a tap",
        ),
    ] {
        let ran: Ran = Rc::new(RefCell::new(Vec::new()));
        let (first, second) = (part(&ran, first), part(&ran, second));
        let (mut t, tree, node_id) =
            pump_labelled(MergeSemantics::new().child(host().child(Column::new((first, second)))));
        assert!(
            tree.find_by_label(LABEL)
                .expect("node was located a moment ago")
                .supports_action(action),
            "{why}: the merged node offers {action:?}. Tree was:\n{}",
            tree.describe()
        );
        t.platform()
            .accessibility_action(request(action, node_id, None))
            .expect("the merged action resolves");
        assert_eq!(*ran.borrow(), [runs], "{why}");
        t.finish_unchecked(
            "the parts stand on annotations, which no key reaches, a switch excepted",
        );
    }

    // Two scrollables, one at an extent, which offers only the direction it
    // can still move in, as a scrollable's semantics do: the node publishes
    // the first one's metrics, so it offers only the first one's directions
    // and runs only its handlers, never the second's.
    let scrollable = |ran: &Ran, name: &'static str, at_end: bool| {
        let mut config = flui_semantics::SemanticsConfiguration::new();
        config.set_scroll_position(if at_end { 900.0 } else { 0.0 });
        config.set_scroll_extent_min(0.0);
        config.set_scroll_extent_max(900.0);
        let semantics = Semantics::from_configuration(config);
        let ran = Rc::clone(ran);
        if at_end {
            semantics.on_scroll_up(move |_ctx, _unit| ran.borrow_mut().push(name))
        } else {
            semantics.on_scroll_down(move |_ctx, _unit| ran.borrow_mut().push(name))
        }
        .child(SizedBox::new(40.0, 20.0))
    };
    for (first_at_end, offered, refused) in [
        (true, Action::ScrollUp, Action::ScrollDown),
        (false, Action::ScrollDown, Action::ScrollUp),
    ] {
        let ran: Ran = Rc::new(RefCell::new(Vec::new()));
        let (mut t, tree, node_id) =
            pump_labelled(MergeSemantics::new().child(host().child(Column::new((
                scrollable(&ran, "first", first_at_end),
                scrollable(&ran, "second", !first_at_end),
            )))));
        let node = tree
            .find_by_label(LABEL)
            .expect("node was located a moment ago");
        assert!(
            node.supports_action(offered) && !node.supports_action(refused),
            "the first scrollable's directions. Tree was:\n{}",
            tree.describe()
        );
        assert!(
            t.platform()
                .accessibility_action(request(refused, node_id, None))
                .is_err(),
            "a direction the first scrollable cannot move in is refused"
        );
        t.platform()
            .accessibility_action(request(offered, node_id, None))
            .expect("the offered direction resolves");
        assert_eq!(*ran.borrow(), ["first"], "the first scrollable moves");
        t.finish();
    }

    // A text write follows the value's owner: a part that declares the
    // value and takes text writes runs them, and a value nobody writes
    // leaves the text to the range, whose numeric handler reads it as a
    // number, as on a range that is not merged (ADR-0392 §1).
    type Written = Rc<RefCell<Vec<String>>>;
    let range = |written: &Written| {
        let written = Rc::clone(written);
        Semantics::new()
            .numeric_range(
                flui_semantics::NumericRange::try_new(50.0, 0.0, 100.0, 1.0)
                    .expect("ordered range"),
            )
            .on_set_numeric_value(move |_ctx, value| {
                written.borrow_mut().push(format!("range {value}"));
            })
            .child(SizedBox::new(40.0, 20.0))
    };
    for takes_text in [false, true] {
        let written: Written = Rc::new(RefCell::new(Vec::new()));
        let value = Semantics::new().value("Loud");
        let value = if takes_text {
            let written = Rc::clone(&written);
            value.on_set_value(move |_ctx, text| {
                written.borrow_mut().push(format!("value {text}"));
            })
        } else {
            value
        };
        let (mut t, _tree, node_id) = pump_labelled(MergeSemantics::new().child(host().child(
            Column::new((value.child(SizedBox::new(40.0, 20.0)), range(&written))),
        )));
        t.platform()
            .accessibility_action(request(
                Action::SetValue,
                node_id,
                Some(ActionData::Value("70".into())),
            ))
            .expect("the merged node takes a text write");
        let expected = if takes_text { "value 70" } else { "range 70" };
        assert_eq!(
            *written.borrow(),
            [expected],
            "a value part that takes text: {takes_text}"
        );
        finish_bare(t);
    }
}

/// A label names one action of a widget: a second `custom_action` with the
/// same label replaces the first, so the platform is offered one "Delete"
/// and a request for it runs the latest handler.
#[test]
pub(crate) fn a_repeated_custom_action_label_replaces_the_action() {
    let ran = Rc::new(RefCell::new(Vec::new()));
    let (first, second) = (Rc::clone(&ran), Rc::clone(&ran));
    let (mut t, tree, node_id) = pump_labelled(
        host()
            .custom_action("Delete", move |_ctx| first.borrow_mut().push("first"))
            .custom_action("Delete", move |_ctx| second.borrow_mut().push("second"))
            .child(SizedBox::new(40.0, 20.0)),
    );
    let offered = tree
        .find_by_label(LABEL)
        .expect("node was located a moment ago")
        .raw()
        .custom_actions()
        .len();
    assert_eq!(offered, 1, "one action per label");
    t.platform()
        .accessibility_action(request(
            Action::CustomAction,
            node_id,
            Some(ActionData::CustomAction(1)),
        ))
        .expect("the offered action resolves");
    assert_eq!(*ran.borrow(), ["second"]);
    t.finish();
}

/// A gated custom action is offered while its gate holds and withdrawn when
/// the gate closes, each on the refresh signal alone: the widget is never
/// rebuilt. A request that names it after the gate closed, before the
/// platform heard, runs nothing.
#[test]
pub(crate) fn a_gated_custom_action_follows_its_gate_without_a_rebuild() {
    use std::cell::Cell;

    let open = Rc::new(Cell::new(false));
    let signal = flui_foundation::ChangeNotifier::new();
    let ran = Rc::new(Cell::new(0_u32));
    let gate = Rc::clone(&open);
    let counter = Rc::clone(&ran);
    let (mut t, tree, node_id) = pump_labelled(
        host()
            .custom_action_when(
                "Go",
                move || gate.get(),
                move |_ctx| counter.set(counter.get() + 1),
            )
            .refresh_on(signal.clone())
            .child(SizedBox::new(40.0, 20.0)),
    );
    let offered = |t: &mut Tester| {
        t.platform()
            .accessibility_tree()
            .find_by_label(LABEL)
            .expect("the host is published")
            .raw()
            .custom_actions()
            .len()
    };
    let go = |t: &mut Tester| {
        t.platform().accessibility_action(request(
            Action::CustomAction,
            node_id,
            Some(ActionData::CustomAction(1)),
        ))
    };
    assert_eq!(
        tree.find_by_label(LABEL)
            .expect("the host is published")
            .raw()
            .custom_actions()
            .len(),
        0,
        "a closed gate offers nothing"
    );
    assert!(
        go(&mut t).is_err(),
        "and an agent's request does not resolve"
    );

    open.set(true);
    signal.notify_listeners();
    t.pump();
    assert_eq!(offered(&mut t), 1, "the signal alone offers it");
    go(&mut t).expect("the offered action resolves");
    assert_eq!(ran.get(), 1);

    // Closed, but the platform has not heard: the request still resolves to
    // the old offer and the gate refuses it at delivery.
    open.set(false);
    let _ = go(&mut t);
    assert_eq!(ran.get(), 1, "a closed gate runs nothing");

    signal.notify_listeners();
    t.pump();
    assert_eq!(offered(&mut t), 0, "the signal alone withdraws it");
    assert!(go(&mut t).is_err());
    t.finish();
}

/// A semantics diagnostic is reported with the pipeline checkout released: a
/// `tracing` subscriber may read the pipeline through its public handle while
/// it handles one, even disable semantics. A subscriber that panics does not
/// fail the frame, whose layout stays published; it leaves the diagnostic
/// pending, past the owner it disposed, and the next frame reports it again.
#[test]
pub(crate) fn a_diagnostic_is_reported_outside_the_pipeline_checkout() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    thread_local! {
        #[cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local, reason = "Const initializer; Android std macro false positive: https://github.com/rust-lang/rust-clippy/issues/13422"))]
        static PIPELINE: RefCell<Option<flui_rendering::pipeline::PipelineCell>> =
            const { RefCell::new(None) };
    }

    /// Reads the pipeline on each semantics warning, and panics on the first.
    struct Reentrant {
        panicked: AtomicBool,
        reads: AtomicUsize,
    }
    impl tracing::Subscriber for Reentrant {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            if *event.metadata().level() != tracing::Level::WARN
                || !event.metadata().target().starts_with("flui_semantics")
            {
                return;
            }
            PIPELINE.with(|cell| {
                let cell = cell.borrow();
                let pipeline = cell.as_ref().expect("the test stashed its pipeline");
                assert!(pipeline.with(|owner| owner.semantics_owner().is_some()));
                // The first report also disposes the owner, through the same
                // handle, before it panics.
                if !self.panicked.load(Ordering::SeqCst) {
                    pipeline.with_mut(|owner| owner.set_semantics_enabled(false));
                }
            });
            self.reads.fetch_add(1, Ordering::SeqCst);
            assert!(
                self.panicked.swap(true, Ordering::SeqCst),
                "the subscriber panics"
            );
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    let mut laid = lay_out(host().child(SizedBox::new(40.0, 20.0)), loose(200.0));
    laid.enable_semantics();
    laid.pump();
    PIPELINE.with(|cell| *cell.borrow_mut() = Some(laid.pipeline_owner()));
    let subscriber = std::sync::Arc::new(Reentrant {
        panicked: AtomicBool::new(false),
        reads: AtomicUsize::new(0),
    });

    // A button does not carry `selected`: the frame leaves it out and queues
    // a diagnostic, which the subscriber reads the pipeline for, then panics.
    let selected_button = || {
        host()
            .role(SemanticsRole::Button)
            .selected(true)
            .child(SizedBox::new(40.0, 20.0))
    };
    let outcome = tracing::subscriber::with_default(std::sync::Arc::clone(&subscriber), || {
        flui_foundation::panic::catch(|| laid.pump_widget(selected_button()))
    });
    assert!(outcome.is_err(), "the harness fails the frame");
    assert_eq!(
        subscriber.reads.load(Ordering::SeqCst),
        1,
        "it read the pipeline"
    );
    assert!(
        laid.pipeline_owner().try_with_layout(|_| ()).is_some(),
        "the subscriber's panic did not fail the frame"
    );

    // Semantics back on: the next frame reports the finding the panic left,
    // which outlived the disposed owner, and the one the new owner finds. The
    // harness fails every frame that left an attribute out, which this test
    // does on purpose; what it pins is the subscriber's reads.
    laid.enable_semantics();
    let _harness = tracing::subscriber::with_default(std::sync::Arc::clone(&subscriber), || {
        flui_foundation::panic::catch(|| laid.pump())
    });
    assert_eq!(
        subscriber.reads.load(Ordering::SeqCst),
        3,
        "the diagnostic the panic left survives the disposed owner and is reported next"
    );
    PIPELINE.with(|cell| *cell.borrow_mut() = None);
}

// ===========================================================================
// Identifier (ADR-0240): the node a control forms carries its author's id
// ===========================================================================

/// The published node whose `author_id` is `identifier`, if exactly one is.
fn identified_node<'a>(
    tree: &'a flui_testing::a11y::A11yTree,
    identifier: &str,
) -> Option<flui_testing::a11y::A11yNode<'a>> {
    let mut matches = tree
        .nodes()
        .filter(|node| node.raw().author_id() == Some(identifier));
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

/// `root` mounted alone, semantics on, one frame pumped.
fn identifier_tree(root: impl View) -> flui_testing::a11y::A11yTree {
    let mut t = mounted(root, up_to(200.0));
    t.pump();
    let tree = t.platform().accessibility_tree();
    t.finish();
    tree
}

/// Every control that builds its own semantics publishes the identifier its
/// author gave it on the node it forms, under the role it announces, and never
/// in what it announces; a wrapper that forms no node, and a node a merge
/// absorbs, publish none.
#[test]
pub(crate) fn controls_publish_their_identifier_on_the_node_they_form() {
    use flui_view::{BoxedView, ViewExt as _};
    use flui_widgets::{
        Column, Disclosure, ExpansionState, RawButton, RawTextField, Slider, Text,
        TextEditingController,
    };

    struct Row {
        control: &'static str,
        identifier: &'static str,
        role: Option<flui_testing::a11y::Role>,
        view: fn() -> BoxedView,
    }
    let rows = [
        Row {
            control: "Semantics",
            identifier: "panel",
            role: None,
            view: || {
                Semantics::new()
                    .container(true)
                    .label("Panel")
                    .identifier("panel")
                    .child(SizedBox::new(40.0, 20.0))
                    .boxed()
            },
        },
        Row {
            control: "MergeSemantics",
            identifier: "merged",
            role: None,
            view: || {
                MergeSemantics::new()
                    .identifier("merged")
                    .child(
                        Semantics::new()
                            .container(true)
                            .label("Inner")
                            .identifier("absorbed")
                            .child(SizedBox::new(40.0, 20.0)),
                    )
                    .boxed()
            },
        },
        Row {
            control: "RawButton",
            identifier: "send",
            role: Some(flui_testing::a11y::Role::Button),
            view: || {
                RawButton::new(Text::new("Send"))
                    .on_pressed(|_ctx| {})
                    .identifier("send")
                    .boxed()
            },
        },
        Row {
            control: "Disclosure",
            identifier: "details",
            role: Some(flui_testing::a11y::Role::Button),
            view: || {
                Disclosure::new(
                    ExpansionState::Collapsed,
                    Text::new("Details"),
                    Text::new("Body"),
                )
                .on_changed(|_ctx, _state| {})
                .identifier("details")
                .boxed()
            },
        },
        Row {
            control: "RawTextField",
            identifier: "query",
            role: Some(flui_testing::a11y::Role::TextInput),
            view: || {
                Semantics::new()
                    .label("Search")
                    .child(RawTextField::new(TextEditingController::new()).identifier("query"))
                    .boxed()
            },
        },
        Row {
            control: "Slider",
            identifier: "volume",
            role: Some(flui_testing::a11y::Role::Slider),
            view: || {
                let range = flui_semantics::NumericRange::try_new(25.0, 0.0, 100.0, 10.0)
                    .expect("valid range");
                let slider = Slider::new(range)
                    .on_changed(|_ctx, _value| {})
                    .identifier("volume");
                Semantics::new().label("Volume").child(slider).boxed()
            },
        },
    ];

    let mut failed = Vec::new();
    for row in &rows {
        let tree = identifier_tree((row.view)());
        let Some(node) = identified_node(&tree, row.identifier) else {
            failed.push(format!(
                "{}: no one node carries it\n{}",
                row.control,
                tree.describe()
            ));
            continue;
        };
        if row.role.is_some_and(|role| node.role() != role) {
            failed.push(format!("{}: on a {:?} node", row.control, node.role()));
        }
        let announced = [
            node.label(),
            node.value(),
            node.raw().description(),
            node.raw().tooltip(),
        ];
        if announced
            .iter()
            .flatten()
            .any(|text| text.contains(row.identifier))
        {
            failed.push(format!("{}: announced: {announced:?}", row.control));
        }
    }

    // The slider's node is the one its focus folds into: the identified node
    // is also the focusable one with the numeric actions.
    let slider = identifier_tree((rows[5].view)());
    if !identified_node(&slider, "volume").is_some_and(|node| {
        node.supports_action(Action::Focus) && node.supports_action(Action::Increment)
    }) {
        failed.push(format!(
            "Slider: the identifier is not on its focusable numeric node\n{}",
            slider.describe()
        ));
    }

    // A merge keeps its own identifier and drops its descendant's.
    let merged = identifier_tree((rows[1].view)());
    if identified_node(&merged, "absorbed").is_some() {
        failed.push(format!(
            "MergeSemantics: carried a merged descendant's identifier\n{}",
            merged.describe()
        ));
    }

    // A wrapper that forms no node of its own publishes no identifier and
    // changes nothing about the tree.
    let inner = || {
        Semantics::new()
            .container(true)
            .label("Inner")
            .child(SizedBox::new(40.0, 20.0))
    };
    let plain = identifier_tree(Column::new((inner().boxed(),)));
    let wrapped = identifier_tree(Column::new((Semantics::new()
        .identifier("ghost")
        .child(inner())
        .boxed(),)));
    if identified_node(&wrapped, "ghost").is_some() || wrapped.describe() != plain.describe() {
        failed.push(format!(
            "a non-boundary wrapper: changed the tree\n{}\nvs\n{}",
            wrapped.describe(),
            plain.describe()
        ));
    }

    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// What a `Semantics` author declares beyond name and state reaches the node
/// the platform is handed: a navigation link's current page, keys, language
/// and address, a field's popup, completion, error message and description,
/// a slider's axis and large step, and the role words a screen reader says.
#[test]
pub(crate) fn authored_properties_and_relations_reach_the_published_node() {
    use flui_foundation::geometry::Axis;
    use flui_semantics::{AutoComplete, Current, HasPopup, Invalid, NumericRange, SemanticsAnchor};
    use flui_widgets::Column;

    let help = SemanticsAnchor::new();
    let error = SemanticsAnchor::new();
    let root = Column::new((
        Semantics::new()
            .container(true)
            .role(SemanticsRole::Link)
            .label("Docs")
            .current(Current::Page)
            .keyboard_shortcut("Alt+D")
            .language("fr-FR")
            .url("https://example.org/docs")
            .child(SizedBox::new(20.0, 10.0)),
        Semantics::new()
            .container(true)
            .role(SemanticsRole::ComboBox)
            .label("Email")
            .has_popup(HasPopup::ListBox)
            .auto_complete(AutoComplete::List)
            .invalid(Invalid::Spelling)
            .described_by(help.clone())
            .error_message(error.clone())
            .child(SizedBox::new(20.0, 10.0)),
        Semantics::new()
            .container(true)
            .label("Use your work address")
            .anchor(help)
            .child(SizedBox::new(20.0, 10.0)),
        Semantics::new()
            .container(true)
            .label("Unknown domain")
            .anchor(error)
            .child(SizedBox::new(20.0, 10.0)),
        Semantics::new()
            .container(true)
            .role(SemanticsRole::Slider)
            .label("Volume")
            .orientation(Axis::Vertical)
            .role_description("fader")
            .numeric_range(
                NumericRange::try_new(3.0, 0.0, 10.0, 1.0)
                    .and_then(|range| range.with_jump(5.0))
                    .expect("finite fixture"),
            )
            .child(SizedBox::new(20.0, 10.0)),
    ));
    let mut t = mounted(root, up_to(200.0));
    t.pump();
    let tree = t.platform().accessibility_tree();
    let find = |label: &str| {
        tree.find_by_label(label)
            .unwrap_or_else(|error| panic!("{label}: {error}\n{}", tree.describe()))
    };

    let link = find("Docs");
    let link = link.raw();
    assert_eq!(link.aria_current(), Some(accesskit::AriaCurrent::Page));
    assert_eq!(link.keyboard_shortcut(), Some("Alt+D"));
    assert_eq!(link.language(), Some("fr-FR"));
    assert_eq!(link.url(), Some("https://example.org/docs"));

    let help_id = find("Use your work address").id();
    let error_id = find("Unknown domain").id();
    let field = find("Email");
    let field = field.raw();
    assert_eq!(field.has_popup(), Some(accesskit::HasPopup::Listbox));
    assert_eq!(field.auto_complete(), Some(accesskit::AutoComplete::List));
    assert_eq!(field.invalid(), Some(accesskit::Invalid::Spelling));
    assert_eq!(field.described_by(), &[help_id]);
    assert_eq!(field.error_message(), Some(error_id));

    let slider = find("Volume");
    let slider = slider.raw();
    assert_eq!(slider.orientation(), Some(accesskit::Orientation::Vertical));
    assert_eq!(slider.role_description(), Some("fader"));
    assert_eq!(slider.numeric_value_jump(), Some(5.0));
    t.finish();
}

/// A window collects semantics only while someone reads them, and a
/// `Semantics` keeps its action route only while the window collects
/// (ADR-0322 §8). Turning semantics on over a tree that mounted without
/// them publishes the tree a window that collected from the start
/// publishes, and its actions reach their handlers; turning them off stops
/// that, and turning them on again restores both.
///
/// Red-check: let `Semantics::update_render_object` leave the route alone
/// when the presentation starts collecting (the late tree loses its click
/// action).
/// ```diff
/// src/semantics/annotation.rs
///          if ctx.collects_semantics() {
/// +            if shown.is_some() && Self::shown_route(shown).is_none() {
/// +                return None;
/// +            }
/// ```
#[test]
pub(crate) fn semantics_turned_on_later_publish_the_tree_of_semantics_on_from_the_start() {
    use flui_testing::host::{HeadlessHost, HeadlessWindow};
    use flui_widgets::{Column, RawButton, Text};
    use std::time::Duration;

    const FRAME: Duration = Duration::from_millis(16);
    type Clicks = Rc<Cell<u32>>;

    #[derive(Clone)]
    struct Scene {
        clicks: Clicks,
        presses: Clicks,
    }
    impl flui_view::View for Scene {
        fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
            flui_view::element::ElementKind::stateless(self)
        }
    }
    impl flui_view::StatelessView for Scene {
        fn build(&self, _ctx: &dyn flui_view::BuildContext) -> impl flui_view::IntoView {
            let clicks = Rc::clone(&self.clicks);
            let presses = Rc::clone(&self.presses);
            Column::new(vec![
                flui_view::ViewExt::boxed(
                    host()
                        .on_click(move |_ctx| clicks.set(clicks.get() + 1))
                        .child(SizedBox::new(40.0, 20.0)),
                ),
                flui_view::ViewExt::boxed(
                    RawButton::new(Text::new("Press"))
                        .on_pressed(move |_ctx| presses.set(presses.get() + 1)),
                ),
            ])
        }
    }

    let published = |host: &HeadlessHost| {
        let tree = host
            .published_a11y_tree(host.primary_window())
            .expect("a collecting window publishes its tree");
        format!("{:#?}", tree.raw())
    };
    let click = |host: &mut HeadlessHost, label: &str| {
        let tree = host
            .published_a11y_tree(host.primary_window())
            .expect("a collecting window publishes its tree");
        let node = tree.find_by_label(label).expect("one node by this label");
        assert!(
            node.supports_action(Action::Click),
            "{label} offers a click"
        );
        let listener = host
            .accessibility_action_listener()
            .expect("production platform listener");
        listener(request(Action::Click, node.id(), None));
        let _ = host.pump(FRAME);
    };

    // Collecting before anything mounts.
    let early_scene = Scene {
        clicks: Clicks::default(),
        presses: Clicks::default(),
    };
    let mut early = HeadlessHost::new(HeadlessWindow::new(400, 300));
    early.enable_semantics();
    let _ = early.pump(FRAME);
    early
        .attach(&early_scene)
        .expect("a fresh host takes a root");
    let _ = early.pump(FRAME);
    let _ = early.pump(FRAME);
    let from_the_start = published(&early);
    assert!(
        from_the_start.contains("Click"),
        "the tree advertises its click actions:\n{from_the_start}"
    );

    // Mounted and settled without semantics, then turned on.
    let scene = Scene {
        clicks: Clicks::default(),
        presses: Clicks::default(),
    };
    let mut late = HeadlessHost::new(HeadlessWindow::new(400, 300));
    late.attach(&scene).expect("a fresh host takes a root");
    let _ = late.pump(FRAME);
    let _ = late.pump(FRAME);
    assert!(!late.collects_semantics(), "nobody asked for the tree");
    late.enable_semantics();
    let _ = late.pump(FRAME);
    let _ = late.pump(FRAME);
    assert_eq!(
        published(&late),
        from_the_start,
        "turned on later, the window publishes the tree of one that collected from the start"
    );
    click(&mut late, LABEL);
    click(&mut late, "Press");
    assert_eq!((scene.clicks.get(), scene.presses.get()), (1, 1));

    // Turned off, nothing is collected; turned on again, the same tree
    // and the same routes are back.
    late.disable_semantics();
    let _ = late.pump(FRAME);
    assert!(!late.collects_semantics(), "the last reader left");
    late.enable_semantics();
    let _ = late.pump(FRAME);
    let _ = late.pump(FRAME);
    assert_eq!(
        published(&late),
        from_the_start,
        "turned on again, the window publishes the same tree"
    );
    click(&mut late, LABEL);
    click(&mut late, "Press");
    assert_eq!((scene.clicks.get(), scene.presses.get()), (2, 2));
}

/// Where `label` lands on the window, read once per step after the root is
/// rebuilt with `content(step)`. Each step only changes a transform, so the
/// semantics pass keeps what moved as a whole; in debug builds it also
/// checks the result against a full assembly and panics on a difference.
fn placements<V: flui_view::View>(
    content: impl Fn(f64) -> V,
    steps: &[f64],
    label: &str,
) -> Vec<Option<(f64, f64)>> {
    let mut t = mounted(content(steps[0]), up_to(400.0));
    t.pump();
    let mut seen = Vec::with_capacity(steps.len());
    for &step in steps {
        replace(&mut t, up_to(400.0), content(step));
        t.pump();
        let tree = t.platform().accessibility_tree();
        seen.push(
            tree.find_by_label(label)
                .ok()
                .and_then(|node| tree.window_bounds(&node))
                .map(|rect| (rect.x0, rect.y0)),
        );
    }
    t.finish();
    seen
}

fn labelled(label: &'static str, width: f64) -> Semantics {
    Semantics::new()
        .container(true)
        .label(label)
        .child(SizedBox::new(width, 20.0))
}

/// How far the node moved from where the first step published it.
fn moved_by(seen: &[Option<(f64, f64)>]) -> Vec<f64> {
    let origin = seen[0].expect("the node is published before it moves").0;
    seen.iter()
        .map(|at| at.expect("the node stays published").0 - origin)
        .collect()
}

const STEPS: [f64; 4] = [0.0, 30.0, 0.0, 30.0];

fn nested_nodes_move_with_the_transform() {
    use flui_widgets::Transform;
    let seen = placements(
        |dx| {
            Transform::translate(dx, 0.0).child(
                Semantics::new()
                    .container(true)
                    .label("outer")
                    .child(labelled("inner", 40.0)),
            )
        },
        &STEPS,
        "inner",
    );
    assert_eq!(moved_by(&seen), STEPS);
}

fn a_sibling_outside_the_transform_stays() {
    use flui_widgets::{Column, Transform};
    let content = |dx| {
        Column::new((
            Transform::translate(dx, 0.0).child(labelled("moved", 40.0)),
            labelled("still", 40.0),
        ))
    };
    assert_eq!(moved_by(&placements(content, &STEPS, "moved")), STEPS);
    assert_eq!(moved_by(&placements(content, &STEPS, "still")), [0.0; 4]);
}

fn a_partly_clipped_node_stays_published() {
    use flui_widgets::{ClipRect, Transform};
    let seen = placements(
        |dx| {
            ClipRect::new().child(
                SizedBox::new(60.0, 20.0)
                    .child(Transform::translate(dx, 0.0).child(labelled("cut", 60.0))),
            )
        },
        &STEPS,
        "cut",
    );
    assert!(seen.iter().all(Option::is_some), "{seen:?}");
}

fn a_node_moved_out_of_its_clip_comes_back() {
    use flui_widgets::{ClipRect, Transform};
    let seen = placements(
        |dx| {
            ClipRect::new().child(
                SizedBox::new(60.0, 20.0)
                    .child(Transform::translate(dx, 0.0).child(labelled("hidden", 40.0))),
            )
        },
        &[0.0, 200.0, 0.0],
        "hidden",
    );
    assert_eq!(seen[0], seen[2], "moving back restores the node");
}
/// A clip the move carries with it decides whether the node above clips its
/// children: inside the holder it does, carried past the holder's edge it
/// does not, and the node above is published as a rebuild publishes it.
fn a_clip_moved_past_its_holder_ends_its_clipping() {
    use flui_widgets::{ClipRect, Transform};
    publishes_as_built_afresh(
        |dx| {
            Semantics::new().container(true).label("holder").child(
                SizedBox::new(100.0, 100.0).child(
                    Transform::translate(dx, 0.0)
                        .child(ClipRect::new().child(labelled("clipped", 40.0))),
                ),
            )
        },
        &[0.0, 200.0, 0.0],
    );
}

/// A layout wrapper the move takes from the visible part of a viewport into
/// its cache extent is painted nowhere yet still published, so assembly marks
/// it hidden, and a hidden wrapper forms a node of its own. The label inside
/// is moved back into view, so only the wrapper changes.
fn a_wrapper_moved_into_the_cache_extent_is_hidden_with_it() {
    use flui_rendering::view::ScrollPosition;
    use flui_widgets::{SliverToBoxAdapter, Transform, Viewport};
    let position = ScrollPosition::fixed(0.0);
    publishes_as_built_afresh(
        |dy| {
            SizedBox::new(100.0, 100.0).child(Viewport::new(
                position.clone(),
                (SliverToBoxAdapter::new().child(
                    Transform::translate(0.0, dy).child(
                        SizedBox::new(40.0, 20.0)
                            .child(Transform::translate(0.0, -dy).child(labelled("cached", 40.0))),
                    ),
                ),),
            ))
        },
        &[0.0, 150.0, 0.0],
    );
}

/// The reverse, under a labelled container: a wrapper the move takes out of
/// the cache extent and back merges into the container, and the container is
/// published as a rebuild publishes it.
fn a_wrapper_moved_out_of_the_cache_extent_under_a_container() {
    use flui_rendering::view::ScrollPosition;
    use flui_widgets::{SliverToBoxAdapter, Transform, Viewport};
    let position = ScrollPosition::fixed(0.0);
    publishes_as_built_afresh(
        |dy| {
            SizedBox::new(100.0, 100.0).child(Viewport::new(
                position.clone(),
                (SliverToBoxAdapter::new().child(
                    Semantics::new()
                        .container(true)
                        .label("holder")
                        .child(Transform::translate(0.0, dy).child(SizedBox::new(40.0, 20.0))),
                ),),
            ))
        },
        &[150.0, 0.0, 150.0],
    );
}

/// A child of a clipping holder that a scale collapses to no area changes the
/// holder's flag though no clip moves, and the holder is published as a
/// rebuild publishes it.
fn a_child_collapsed_under_a_clipping_holder() {
    use flui_widgets::{SingleChildScrollView, Transform};
    publishes_as_built_afresh(
        |scale| {
            SizedBox::new(100.0, 100.0).child(
                SingleChildScrollView::new().child(
                    Semantics::new().container(true).label("holder").child(
                        SizedBox::new(100.0, 100.0)
                            .child(Transform::scale(scale, scale).child(labelled("shrunk", 40.0))),
                    ),
                ),
            )
        },
        &[1.0, 0.0, 1.0],
    );
}

/// Content moved out of its row and back decides whether the holder clips
/// its rows, though the move re-forms only the content: the row's
/// containment changes, and the holder is published as a rebuild publishes
/// it.
fn content_moved_out_of_its_row_and_back() {
    use flui_widgets::{Column, SingleChildScrollView, Transform};
    publishes_as_built_afresh(
        |dy| {
            SizedBox::new(100.0, 100.0).child(SingleChildScrollView::new().child(
                Semantics::new().container(true).label("holder").child(
                    SizedBox::new(100.0, 100.0).child(Column::new((
                        labelled("row", 50.0),
                        Semantics::new().container(true).label("slot").child(
                            SizedBox::new(100.0, 20.0).child(
                                Transform::translate(0.0, dy).child(labelled("content", 40.0)),
                            ),
                        ),
                    ))),
                ),
            ))
        },
        &[0.0, 50.0, 0.0],
    );
}

/// Pumps `content` through `steps` and checks after each move that the
/// published tree is what building that step afresh publishes, compared by
/// id: the flat description would not show which node holds which. Each node is
/// placed in the window for it: the space a moved node keeps its rects in is not
/// the one a node built where it stands has.
fn publishes_as_built_afresh<V: flui_view::View>(content: impl Fn(f64) -> V, steps: &[f64]) {
    let published = |t: &mut Tester| {
        let tree = t.platform().accessibility_tree();
        let mut nodes: Vec<_> = tree
            .nodes()
            .map(|node| {
                let mut placed = node.raw().clone();
                placed.clear_transform();
                placed.clear_bounds();
                if let Some(bounds) = tree.window_bounds(&node) {
                    placed.set_bounds(bounds);
                }
                (node.id(), placed)
            })
            .collect();
        nodes.sort_by_key(|(id, _)| id.0);
        nodes
    };
    let mut moved = mounted(content(steps[0]), up_to(400.0));
    moved.pump();
    for &step in &steps[1..] {
        replace(&mut moved, up_to(400.0), content(step));
        moved.pump();
        let mut fresh = mounted(content(step), up_to(400.0));
        fresh.pump();
        assert_eq!(
            published(&mut moved),
            published(&mut fresh),
            "moved to {step}"
        );
        fresh.finish();
    }
    moved.finish();
}

fn reading_order_in_a_document_follows_the_move() {
    use flui_widgets::{Column, SelectionArea, Text, Transform};
    let seen = placements(
        |dy| {
            SelectionArea::new(Column::new((
                Transform::translate(0.0, dy).child(Text::new("first")),
                Text::new("second"),
            )))
        },
        &[0.0, 40.0, 0.0],
        "first",
    );
    assert!(seen.iter().all(Option::is_some), "{seen:?}");
}

fn a_text_region_moves_with_its_paragraph() {
    use flui_painting::typography::TextSpan;
    use flui_widgets::{Text, Transform};
    let seen = placements(
        |dx| {
            Transform::translate(dx, 0.0).child(
                Text::rich(TextSpan::with_children(vec![
                    TextSpan::new("Read the "),
                    TextSpan::new("terms").with_link("app://terms"),
                ]))
                .on_link(|_ctx, _link| {}),
            )
        },
        &STEPS,
        "terms",
    );
    assert_eq!(moved_by(&seen), STEPS);
}

fn a_transform_collapsed_to_scale_zero_grows_back() {
    use flui_widgets::Transform;
    let seen = placements(
        |scale| Transform::scale(scale, scale).child(labelled("shrunk", 40.0)),
        &[1.0, 0.0, 1.0],
        "shrunk",
    );
    assert_eq!(seen[0], seen[2], "growing back restores the node");
}

/// A transform that only moves its subtree moves every semantics node in
/// it, nested ones and text regions included, and leaves the siblings
/// outside where they were. The cases cover the shapes the pass keeps and the
/// ones it describes again: a clip that
/// cuts the moved node, one that hides it, reading order inside a
/// selectable document, and a transform that collapses to scale zero.
///
/// Red-check: leave `SEMANTICS` out of what a moved `RenderTransform` marks
/// (the moved nodes keep their old bounds), or keep a subtree whose transform to
/// the window is not the recorded one (the same).
/// ```diff
/// /crates/flui-objects/src/layout/transform.rs
/// -        picture | RenderUpdateImpact::SEMANTICS
/// +        picture
/// ```
/// ```diff
/// /crates/flui-rendering/src/pipeline/owner/semantics/kept.rs
/// -    let mut linear = transform.m;
/// +    let _ = transform;
/// +    let mut linear = [0.0_f64; 16];
/// ```
#[test]
pub(crate) fn a_moved_transform_moves_the_semantics_inside_it() {
    crate::common::cases::run_cases(
        "moved semantics",
        &[
            ("nested", nested_nodes_move_with_the_transform),
            ("sibling stays", a_sibling_outside_the_transform_stays),
            ("partial clip", a_partly_clipped_node_stays_published),
            ("full clip", a_node_moved_out_of_its_clip_comes_back),
            (
                "a clip moved past its holder",
                a_clip_moved_past_its_holder_ends_its_clipping,
            ),
            (
                "a child collapsed under a clipping holder",
                a_child_collapsed_under_a_clipping_holder,
            ),
            (
                "content moved out of its row and back",
                content_moved_out_of_its_row_and_back,
            ),
            (
                "a wrapper moved into the cache extent",
                a_wrapper_moved_into_the_cache_extent_is_hidden_with_it,
            ),
            (
                "a wrapper moved out of the cache extent",
                a_wrapper_moved_out_of_the_cache_extent_under_a_container,
            ),
            (
                "reading order in a document",
                reading_order_in_a_document_follows_the_move,
            ),
            ("text region", a_text_region_moves_with_its_paragraph),
            ("scale zero", a_transform_collapsed_to_scale_zero_grows_back),
        ],
    );
}

/// A labelled piece of content of `role` that forms no node of its own.
fn content(role: SemanticsRole, label: &'static str) -> Semantics {
    Semantics::new()
        .role(role)
        .label(label)
        .child(SizedBox::new(10.0, 10.0))
}

/// The published tree under `root`, as text.
fn published(root: impl View) -> String {
    let mut t = mounted(root, up_to(200.0));
    t.pump();
    let tree = t.platform().accessibility_tree();
    t.finish_unchecked("what is read is the published tree, and some rows leave a control unnamed");
    tree.describe()
}

/// A control named by what it holds is one node with its contents' names
/// (ADR-0332): an image, or an image and a heading, beneath a button are the
/// button's name, not nodes of their own. A structure keeps its contents as
/// nodes: a list over the same image is a list with an image in it.
#[test]
fn a_control_takes_the_content_roles_beneath_it_as_its_name() {
    let node = |role: SemanticsRole| Semantics::new().container(true).role(role);
    let image = || content(SemanticsRole::Image, "Add");

    let button = published(node(SemanticsRole::Button).child(image()));
    assert_eq!(
        button, "  Window\n  Button label=\"Add\"",
        "a button over an image"
    );

    let both = published(
        node(SemanticsRole::Button).child(flui_widgets::Column::new((
            image(),
            content(SemanticsRole::Heading, "Item"),
        ))),
    );
    assert_eq!(
        both, "  Window\n  Button label=\"Add Item\"",
        "a button over an image and a heading"
    );

    // A configuration between the control and its contents that forms no
    // node does not undo it: what it absorbs still ends in the button.
    let wrapped = published(
        node(SemanticsRole::Button).child(Semantics::new().hint("Opens the list").child(
            flui_widgets::Column::new((image(), content(SemanticsRole::Heading, "Item"))),
        )),
    );
    assert_eq!(
        wrapped, "  Window\n  Button label=\"Add Item\"",
        "a button over a hint over an image and a heading"
    );

    // Content inside content names the button too.
    let nested = published(
        node(SemanticsRole::Button).child(
            Semantics::new()
                .role(SemanticsRole::Heading)
                .label("Item")
                .child(image()),
        ),
    );
    assert_eq!(
        nested, "  Window\n  Button label=\"Item Add\"",
        "a button over a heading over an image"
    );

    // A control beside the content is a node of its own and does not keep
    // the content from naming the button around both.
    let beside = published(
        node(SemanticsRole::Button).child(flui_widgets::Column::new((
            image(),
            content(SemanticsRole::CheckBox, "Pin"),
        ))),
    );
    assert_eq!(
        beside, "  Window\n  Button label=\"Add\"\n  CheckBox label=\"Pin\"",
        "a button over an image beside a check box"
    );

    // The same in the other order.
    let beside_reversed = published(node(SemanticsRole::Button).child(flui_widgets::Column::new(
        (content(SemanticsRole::CheckBox, "Pin"), image()),
    )));
    assert_eq!(
        beside_reversed, "  Window\n  Button label=\"Add\"\n  CheckBox label=\"Pin\"",
        "a button over a check box beside an image"
    );

    // Beside a control that is a node, a sibling that repeats its action
    // is a node too: only a naming role stops competing, not a handler.
    let tap = |child: Semantics| {
        flui_widgets::GestureDetector::new()
            .on_tap(|_| {})
            .child(child)
    };
    for (order, column) in [
        (
            "after",
            flui_widgets::Column::new((
                tap(content(SemanticsRole::CheckBox, "Pin")),
                tap(Semantics::new()
                    .label("Go")
                    .child(SizedBox::new(10.0, 10.0))),
            )),
        ),
        (
            "before",
            flui_widgets::Column::new((
                tap(Semantics::new()
                    .label("Go")
                    .child(SizedBox::new(10.0, 10.0))),
                tap(content(SemanticsRole::CheckBox, "Pin")),
            )),
        ),
    ] {
        let repeated = published(node(SemanticsRole::Button).child(column));
        let (check_box, go) = (
            "  CheckBox label=\"Pin\"",
            "  Label label=\"Go\" value=\"Go\"",
        );
        let nodes = if order == "after" {
            [check_box, go]
        } else {
            [go, check_box]
        };
        assert_eq!(
            repeated,
            format!("  Window\n  Button\n{}\n{}", nodes[0], nodes[1]),
            "a tap target {order} a tappable check box"
        );
    }

    // A progress bar keeps its node: a button cannot publish its range.
    let progress = published(
        node(SemanticsRole::Button).child(content(SemanticsRole::ProgressBar, "Loading")),
    );
    assert_eq!(
        progress, "  Window\n  Button\n  ProgressIndicator label=\"Loading\"",
        "a button over a progress bar"
    );

    let list = published(node(SemanticsRole::List).child(image()));
    assert_eq!(
        list, "  Window\n  List\n  Image label=\"Add\"",
        "a list over an image"
    );

    // A tap target without a role over an inner control gives the control
    // its tap, inside a button as outside one: the check box is the node
    // that is pressed, and it keeps its name.
    let mut t = mounted(
        node(SemanticsRole::Button).child(
            flui_widgets::GestureDetector::new()
                .on_tap(|_| {})
                .child(content(SemanticsRole::CheckBox, "Pin")),
        ),
        up_to(200.0),
    );
    t.pump();
    let tree = t.platform().accessibility_tree();
    let pin = tree
        .find_by_label("Pin")
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        pin.role(),
        flui_testing::a11y::Role::CheckBox,
        "{}",
        tree.describe()
    );
    assert!(pin.supports_action(Action::Click), "{}", tree.describe());
    finish_bare(t);
}

/// A pressable button over a labelled image is one node that is pressed by
/// its name: the image's label names the button, and the node that carries
/// the name is the one that offers the click.
#[test]
fn a_button_over_a_labelled_image_is_pressed_by_its_name() {
    let mut t = mounted(
        flui_widgets::RawButton::new(content(SemanticsRole::Image, "Add")).on_pressed(|_| {}),
        up_to(200.0),
    );
    t.pump();
    let tree = t.platform().accessibility_tree();

    let add = tree
        .find_by_label("Add")
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        add.role(),
        flui_testing::a11y::Role::Button,
        "{}",
        tree.describe()
    );
    assert!(add.supports_action(Action::Click), "{}", tree.describe());
    assert!(add.child_ids().is_empty(), "{}", tree.describe());
    t.finish();
}

/// A clip whose behavior switches between `Clip::None` and a clipping one
/// changes whether the children it lets paint outside its bounds are hidden
/// from assistive technology, so the published tree follows the switch: each
/// step publishes what building that behavior afresh publishes.
///
/// The viewports' content overflows them, so each clips its paint as well as
/// its semantics while a clip applies.
///
/// Red-check: report no `SEMANTICS` from a clip's change of behavior or from either viewport's
/// (the label keeps the hidden flag of the previous behavior).
/// ```diff
/// /crates/flui-objects/src/proxy/clip.rs
/// -    } else if (*shown == Clip::None) == (*next == Clip::None) {
/// +    } else if true {
/// ```
/// ```diff
/// /crates/flui-objects/src/sliver/viewport/core.rs
/// -        let clips_semantics = (self.clip_behavior == Clip::None) != (clip_behavior == Clip::None);
/// +        let clips_semantics = false;
/// ```
#[test]
pub(crate) fn a_clip_behavior_switch_republishes_what_the_clip_hides() {
    use flui_painting::paint::Clip;
    use flui_rendering::view::ScrollPosition;
    use flui_widgets::{ClipRect, ShrinkWrappingViewport, SliverToBoxAdapter, Transform, Viewport};

    fn published(t: &mut Tester) -> Vec<(accesskit::NodeId, accesskit::Node)> {
        let mut nodes = t.platform().accessibility_tree().raw().nodes.clone();
        nodes.sort_by_key(|(id, _)| id.0);
        nodes
    }
    fn follows_the_switch<V: flui_view::View>(name: &str, content: impl Fn(Clip) -> V) {
        let steps = [Clip::HardEdge, Clip::None, Clip::HardEdge];
        let mut switched = mounted(content(steps[0]), up_to(400.0));
        switched.pump();
        for &step in &steps[1..] {
            replace(&mut switched, up_to(400.0), content(step));
            switched.pump();
            let mut fresh = mounted(content(step), up_to(400.0));
            fresh.pump();
            assert_eq!(
                published(&mut switched),
                published(&mut fresh),
                "{name}: {step:?}"
            );
            fresh.finish();
        }
        switched.finish();
    }
    let outside = || {
        Transform::translate(0.0, 200.0).child(
            Semantics::new()
                .label("outside")
                .child(SizedBox::new(40.0, 20.0)),
        )
    };

    follows_the_switch("clip rect", |clip| {
        SizedBox::new(100.0, 100.0).child(ClipRect::new().clip_behavior(clip).child(outside()))
    });
    let position = ScrollPosition::fixed(0.0);
    follows_the_switch("viewport", |clip| {
        SizedBox::new(100.0, 100.0).child(
            Viewport::new(
                position.clone(),
                (SliverToBoxAdapter::new().child(SizedBox::new(100.0, 300.0).child(outside())),),
            )
            .clip_behavior(clip),
        )
    });
    let position = ScrollPosition::fixed(0.0);
    follows_the_switch("shrink-wrapping viewport", |clip| {
        SizedBox::new(100.0, 100.0).child(
            ShrinkWrappingViewport::new(
                position.clone(),
                (SliverToBoxAdapter::new().child(SizedBox::new(100.0, 300.0).child(outside())),),
            )
            .clip_behavior(clip),
        )
    });
}

/// A holder whose child stays inside it while that child's own content is
/// painted past both of them, still inside the viewport, does not clip its
/// children: everything painted under a node counts, not its children's
/// rects alone. A reader and the agent's `visible` check reach the moved
/// content.
#[test]
pub(crate) fn a_descendant_painted_past_its_holder_keeps_the_holder_unclipped() {
    use flui_rendering::view::ScrollPosition;
    use flui_widgets::{SliverToBoxAdapter, Transform, Viewport};
    let view = SizedBox::new(100.0, 300.0).child(Viewport::new(
        ScrollPosition::fixed(0.0),
        (SliverToBoxAdapter::new().child(
            Semantics::new().container(true).label("holder").child(
                SizedBox::new(100.0, 50.0).child(
                    Semantics::new().container(true).label("inner").child(
                        SizedBox::new(100.0, 50.0)
                            .child(Transform::translate(0.0, 60.0).child(labelled("moved", 40.0))),
                    ),
                ),
            ),
        ),),
    ));
    let mut t = mounted(view, up_to(400.0));
    t.pump();
    let tree = t.platform().accessibility_tree();
    let clips = |label: &str| {
        let id = tree
            .find_by_label(label)
            .unwrap_or_else(|error| panic!("{label}: {error}"))
            .id();
        tree.raw()
            .nodes
            .iter()
            .find(|(node, _)| *node == id)
            .expect("the node is published")
            .1
            .clips_children()
    };
    assert!(
        !clips("holder"),
        "the moved content is painted past the holder"
    );
    assert!(!clips("inner"), "and past the inner container");
    t.finish();
}

/// Whoever asks a node for an action is told whether it was done, whichever kind of handler it reaches: a
/// closure that says nothing did it, and one that says it did not is believed.
#[test]
fn an_action_answers_whether_its_handler_did_it() {
    use flui_widgets::ActionOutcome;

    for did in [ActionOutcome::Performed, ActionOutcome::NotPerformed] {
        let (mut t, _tree, node) = pump_labelled(
            host()
                .on_click(move |_| did)
                .on_set_value(move |_, _: &str| did)
                .on_replace_selected_text(move |_, _: &str| did)
                .custom_action("Mute", move |_| did)
                .on_scroll_into_view(|_, _| {})
                .child(SizedBox::new(40.0, 20.0)),
        );
        let text = || Some(ActionData::Value("half".into()));
        for (action, data, expected) in [
            (Action::Click, None, did),
            (Action::SetValue, text(), did),
            (Action::ReplaceSelectedText, text(), did),
            (Action::CustomAction, Some(ActionData::CustomAction(1)), did),
            (Action::ScrollIntoView, None, ActionOutcome::Performed),
        ] {
            let answer = t
                .platform()
                .accessibility_action(request(action, node, data));
            assert_eq!(answer.expect("it is offered"), expected, "{action:?}");
        }
        finish_bare(t);
    }
}
