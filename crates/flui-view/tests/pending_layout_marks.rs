//! A layout that one render object asks of another while it is laid out: the frame lays it out
//! before its last build, so what a `LayoutBuilder` below builds is of the frame's own layout
//! (ADR-0538 §3).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_animation::{Animatable, Animation, AnimationController, Tween};
use flui_foundation::Variable;
use flui_foundation::geometry::{Offset, RelativeRect, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_objects::RenderAnimatedInset;
use flui_painting::paint::Clip;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::BoxLayoutContext;
use flui_rendering::layout::{BoxLayout, KidsOf, LayoutContext, One, Render, RenderConfig, Room};
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::pipeline::{LocalRenderInvalidationHandle, PipelineCell, PipelineOwner};
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::traits::RenderBox;
use flui_view::__runtime::{BuildOwner, ElementTree};
use flui_view::element::{ElementKind, LayoutBuilder};
use flui_view::{
    BoxedView, ConfiguredView, RebuildReason, RenderObjectContext, RenderView, View, ViewExt,
    impl_render_view,
};

use crate::first_build::Row;

/// What a leader and its follower share: the leader writes the width in its layout, and the
/// follower, laid out before it, takes the width in its own.
#[derive(Debug, Default)]
struct Link {
    /// The width the leader writes when it is laid out next.
    asked: Cell<f64>,
    width: Cell<f64>,
    /// The follower asks the leader for a layout in return, so neither is ever done.
    endless: bool,
    /// The link whose leader the follower gives its width, and asks for a layout.
    then: Option<Rc<Link>>,
    leader: RefCell<Option<LocalRenderInvalidationHandle>>,
    follower: RefCell<Option<LocalRenderInvalidationHandle>>,
    /// What the leader moves by the width it takes, in place of asking the follower.
    drives: Option<AnimationController>,
    /// How often the follower was laid out.
    follower_layouts: Cell<usize>,
}

fn ask(handle: &RefCell<Option<LocalRenderInvalidationHandle>>) {
    let handle = handle.borrow().clone();
    // A side not attached yet is laid out by the pass that mounts it.
    if let Some(handle) = handle {
        handle.mark_needs_layout().expect("the node is attached");
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Follower,
    Leader,
    /// The two, one under the other.
    Both,
}

/// One side of a [`Link`], or both of them, over `children`.
#[derive(Clone)]
struct Linked {
    link: Rc<Link>,
    side: Side,
    children: Vec<BoxedView>,
}

/// The follower with `child` below it, and its leader after it.
fn linked(link: &Rc<Link>, child: BoxedView) -> Linked {
    let side = |side, children| {
        Linked {
            link: Rc::clone(link),
            side,
            children,
        }
        .boxed()
    };
    let sides = vec![
        side(Side::Follower, vec![child]),
        side(Side::Leader, Vec::new()),
    ];
    Linked {
        link: Rc::clone(link),
        side: Side::Both,
        children: sides,
    }
}

#[derive(Debug)]
struct LinkedBox {
    link: Rc<Link>,
    side: Side,
}

impl Inspect for LinkedBox {
    fn kind(&self) -> &'static str {
        "LinkedBox"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl RenderBox for LinkedBox {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let link = &self.link;
        match self.side {
            Side::Both => {
                for child in 0..ctx.child_count() {
                    ctx.layout_child(child, BoxConstraints::loose(Size::new(100.0, 100.0)))?;
                    ctx.position_child(child, Offset::ZERO);
                }
                Ok(ctx.constraints().biggest())
            }
            Side::Leader => {
                if link.width.replace(link.asked.get()) != link.asked.get() || link.endless {
                    if let Some(drives) = &link.drives {
                        let left_out = 1.0 - link.asked.get() / 100.0;
                        drives.set_value(left_out).expect("nothing is built");
                    }
                    ask(&link.follower);
                }
                Ok(ctx.constraints().constrain(Size::new(1.0, 1.0)))
            }
            Side::Follower => {
                link.follower_layouts.set(link.follower_layouts.get() + 1);
                if link.endless {
                    ask(&link.leader);
                }
                if let Some(then) = &link.then
                    && then.asked.replace(link.width.get()) != link.width.get()
                {
                    ask(&then.leader);
                }
                let size = Size::new(link.width.get(), 1.0);
                if ctx.child_count() > 0 {
                    ctx.layout_child(0, BoxConstraints::tight(size))?;
                    ctx.position_child(0, Offset::ZERO);
                }
                Ok(size)
            }
        }
    }

    fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
        let side = match self.side {
            Side::Follower => &self.link.follower,
            Side::Leader => &self.link.leader,
            Side::Both => return,
        };
        side.replace(Some(handle));
    }
}

impl RenderView for Linked {
    type Protocol = BoxProtocol;
    type RenderObject = LinkedBox;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> LinkedBox {
        LinkedBox {
            link: Rc::clone(&self.link),
            side: self.side,
        }
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut LinkedBox,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }

    fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        for child in &self.children {
            visitor(child);
        }
    }
}

impl View for Linked {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::render_variable(self)
    }
}

/// A builder that keeps the width it built for last.
fn records_width(built_for: &Rc<Cell<f64>>) -> BoxedView {
    let built_for = Rc::clone(built_for);
    LayoutBuilder::new(move |_ctx, constraints| {
        built_for.set(constraints.max_width);
        Row::default()
    })
    .boxed()
}

/// One presentation's trees.
struct Trees {
    pipeline: PipelineCell,
    tree: ElementTree,
    owner: BuildOwner,
}

/// The trees of `page`, built, with constraints for the root.
fn declared(page: &BoxedView) -> Trees {
    let pipeline = PipelineCell::new(PipelineOwner::new(
        flui_rendering::TextContextHandle::standalone(),
    ));
    let mut tree = ElementTree::new();
    let mut owner = BuildOwner::new();
    let root = tree.mount_root_with_pipeline_owner(
        page,
        Some(pipeline.clone()),
        &mut owner.element_owner_mut(),
    );
    owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
    owner.build_scope(&mut tree);
    let render_root = tree
        .get(root)
        .and_then(|node| node.element().render_id())
        .expect("the root element created its render object");
    pipeline.with_mut(|pipeline| {
        pipeline.set_root_id(Some(render_root));
        pipeline.set_root_constraints(Some(BoxConstraints::loose(Size::new(100.0, 100.0))));
    });
    Trees {
        pipeline,
        tree,
        owner,
    }
}

/// Lays out and builds until the frame would paint, and answers the errors it logged.
fn settle(trees: &mut Trees) -> Vec<String> {
    let (settled, log) = flui_testing::log_capture::capture(|| {
        trees
            .owner
            .settle_layout_with_builders(&mut trees.tree, &trees.pipeline)
    });
    settled.expect("the page is laid out");
    log.at_level(tracing::Level::ERROR)
        .map(ToString::to_string)
        .collect()
}

/// Nothing is built in the frame's only pass, so its mark alone asks for another.
#[test]
fn a_mark_made_in_the_last_pass_is_laid_out_before_the_last_build() {
    let link = Rc::new(Link {
        asked: Cell::new(10.0),
        ..Link::default()
    });
    let built_for = Rc::new(Cell::new(f64::NAN));
    let mut trees = declared(&linked(&link, records_width(&built_for)).boxed());
    assert_eq!(settle(&mut trees), Vec::<String>::new());
    assert_eq!(built_for.get(), 10.0, "the first frame");

    link.asked.set(30.0);
    ask(&link.leader);
    assert_eq!(settle(&mut trees), Vec::<String>::new());
    assert_eq!(built_for.get(), 30.0, "the leader alone was laid out anew");
}

/// Each link's follower asks the next link's leader, which asks its own follower: more passes than
/// may be charged, and each is the first its node asks for.
#[test]
fn a_chain_of_marks_is_laid_out_in_one_frame() {
    const LINKS: usize = 8;

    let mut links: Vec<Rc<Link>> = Vec::new();
    for _ in 0..LINKS {
        let then = links.last().cloned();
        links.push(Rc::new(Link {
            then,
            ..Link::default()
        }));
    }
    let built_for = Rc::new(Cell::new(f64::NAN));
    let page = Linked {
        link: Rc::clone(&links[0]),
        side: Side::Both,
        children: links
            .iter()
            .enumerate()
            .map(|(at, link)| {
                let below = if at == 0 {
                    records_width(&built_for)
                } else {
                    Row::default().boxed()
                };
                linked(link, below).boxed()
            })
            .collect(),
    };
    let mut trees = declared(&page.boxed());
    assert_eq!(settle(&mut trees), Vec::<String>::new());

    let first = &links[LINKS - 1];
    first.asked.set(30.0);
    ask(&first.leader);
    assert_eq!(settle(&mut trees), Vec::<String>::new());
    assert_eq!(links[0].width.get(), 30.0, "the last link");
    assert_eq!(built_for.get(), 30.0, "and the builder below it");
}

/// A node asked for a layout, built below, and asked again by what was built has both of them
/// before the last build.
#[test]
fn a_node_asked_again_after_a_build_gets_another_pass() {
    let link = Rc::new(Link {
        asked: Cell::new(10.0),
        ..Link::default()
    });
    let built_for = Rc::new(Cell::new(f64::NAN));
    let builder = {
        let (link, built_for) = (Rc::clone(&link), Rc::clone(&built_for));
        LayoutBuilder::new(move |_ctx, constraints| {
            built_for.set(constraints.max_width);
            if constraints.max_width != 30.0 {
                return Row::default().boxed();
            }
            link.asked.set(50.0);
            Linked {
                link: Rc::clone(&link),
                side: Side::Leader,
                children: Vec::new(),
            }
            .boxed()
        })
    };
    let mut trees = declared(&linked(&link, builder.boxed()).boxed());
    assert_eq!(settle(&mut trees), Vec::<String>::new());

    link.asked.set(30.0);
    ask(&link.leader);
    assert_eq!(settle(&mut trees), Vec::<String>::new());
    assert_eq!(built_for.get(), 50.0);
}

/// Two render objects that ask each other for a layout in every pass get one pass for it, and what
/// they ask after that waits for the frame's own layout.
#[test]
fn a_node_asked_again_gets_no_second_pass() {
    let link = Rc::new(Link {
        endless: true,
        ..Link::default()
    });
    let mut trees = declared(&linked(&link, Row::default().boxed()).boxed());
    for layouts in [2, 4] {
        assert_eq!(settle(&mut trees), Vec::<String>::new());
        assert_eq!(link.follower_layouts.get(), layouts);
        assert!(
            trees
                .pipeline
                .with(PipelineOwner::has_pending_invalidations),
            "the last request is kept"
        );
    }
}

/// `child` in what an animation leaves of the room.
#[derive(Clone)]
struct Inset {
    rect: Rc<dyn Animation<RelativeRect>>,
    child: BoxedView,
}

impl ConfiguredView for Inset {
    type Protocol = BoxProtocol;
    type Render = RenderAnimatedInset;

    fn configure(
        &self,
        _: &RenderObjectContext<'_>,
        _: Option<&RenderAnimatedInset>,
    ) -> RenderAnimatedInset {
        RenderAnimatedInset::new(Rc::clone(&self.rect), Clip::None)
    }

    fn has_children(&self) -> bool {
        true
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        visitor(&self.child);
    }
}

impl_render_view!(Inset);

/// An animation a layout moves is read by another pass of the same frame, so what is built below
/// the node that follows it is of that frame.
#[test]
fn an_animation_that_ticks_in_a_layout_is_shown_by_its_frame() {
    let part = AnimationController::builder(Duration::from_millis(100)).build();
    let rect = Tween::new(
        RelativeRect::default(),
        RelativeRect::from_ltrb(0.0, 0.0, 100.0, 0.0),
    )
    .animate(Rc::new(part.clone()));
    let link = Rc::new(Link {
        asked: Cell::new(10.0),
        drives: Some(part),
        ..Link::default()
    });
    let built_for = Rc::new(Cell::new(f64::NAN));
    let page = Linked {
        link: Rc::clone(&link),
        side: Side::Both,
        children: vec![
            Inset {
                rect: Rc::new(rect),
                child: records_width(&built_for),
            }
            .boxed(),
            Linked {
                link: Rc::clone(&link),
                side: Side::Leader,
                children: Vec::new(),
            }
            .boxed(),
        ],
    };
    let mut trees = declared(&page.boxed());
    assert_eq!(settle(&mut trees), Vec::<String>::new());
    assert_eq!(built_for.get(), 10.0, "the first frame");

    link.asked.set(25.0);
    ask(&link.leader);
    assert_eq!(settle(&mut trees), Vec::<String>::new());
    assert_eq!(built_for.get(), 25.0, "the leader alone was laid out anew");
}

/// How often a [`Restless`] was laid out.
#[derive(Debug, Default)]
struct Layouts(Cell<usize>);

/// Whether a [`Restless`] gives its child the narrower room next.
#[derive(Debug, Default, PartialEq, Inspect)]
struct IsNarrow(bool);

/// Gives its child another room in every layout, and asks for the next one.
#[derive(Debug, RenderConfig, Inspect)]
#[remembers(IsNarrow)]
struct Restless {
    #[affects(by = marks_nothing)]
    #[inspect(skip)]
    layouts: Rc<Layouts>,
}

fn marks_nothing(_: &Rc<Layouts>, _: &Rc<Layouts>) -> RenderUpdateImpact {
    RenderUpdateImpact::NONE
}

impl Render for Restless {
    type Children = One<BoxProtocol>;
}

impl BoxLayout for Restless {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        cx: &mut LayoutContext<'_, Self>,
    ) -> flui_rendering::RenderResult<Size> {
        self.layouts.0.set(self.layouts.0.get() + 1);
        let is_narrow = cx.memory().0;
        cx.remember(IsNarrow(!is_narrow));
        let side = if is_narrow { 40.0 } else { 50.0 };
        if let Some(child) = child {
            child
                .layout(Room::tight(Size::new(side, side)))?
                .place(Offset::ZERO);
        }
        Ok(room.clamp(Size::new(50.0, 50.0)))
    }
}

/// [`Restless`] over `child`.
#[derive(Clone)]
struct Moved {
    layouts: Rc<Layouts>,
    child: BoxedView,
}

impl ConfiguredView for Moved {
    type Protocol = BoxProtocol;
    type Render = Restless;

    fn configure(&self, _: &RenderObjectContext<'_>, _: Option<&Restless>) -> Restless {
        Restless {
            layouts: Rc::clone(&self.layouts),
        }
    }

    fn has_children(&self) -> bool {
        true
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        visitor(&self.child);
    }
}

impl_render_view!(Moved);

/// What a builder below builds for the room a node gave it is that node's own doing, and a build
/// that waited for the frame is not.
#[test]
fn a_node_that_asks_for_itself_over_a_builder_stops_unless_builds_are_asked_from_outside() {
    for is_built_each_frame in [false, true] {
        let layouts = Rc::new(Layouts::default());
        let built_for = Rc::new(Cell::new(f64::NAN));
        let page = Moved {
            layouts: Rc::clone(&layouts),
            child: records_width(&built_for),
        };
        let mut trees = declared(&page.boxed());
        let builder = trees
            .tree
            .iter_nodes()
            .max_by_key(|(_, node)| node.depth())
            .map(|(id, node)| (id, node.depth()));
        let mut scene = flui_rendering::testing::SceneHost::new();
        for _ in 0..20 {
            assert_eq!(settle(&mut trees), Vec::<String>::new());
            (trees.pipeline)
                .with_mut(|owner| scene.run_frame(owner))
                .expect("the frame is painted");
            if is_built_each_frame {
                let (id, depth) = builder.expect("a builder");
                (trees.owner).schedule_build_for(id, depth, RebuildReason::StateChange);
            }
        }
        let expected = if is_built_each_frame { 20 } else { 9 };
        assert_eq!(
            layouts.0.get(),
            expected,
            "built each frame: {is_built_each_frame}"
        );
    }
}
