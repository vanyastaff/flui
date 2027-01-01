//! Values a configuration reads off an animation (`flui_rendering::layout::Tracked`, ADR-0521 §6):
//! when they are read, what a change marks, and how a track stands in their place.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Duration;

use flui_animation::{Animation, AnimationStatus, ConstantAnimation, StatusObserver};
use flui_foundation::geometry::{Offset, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_foundation::panic::catch;
use flui_foundation::{
    ChangeNotifier, Listenable, ListenerCallback, ListenerObserver, RenderId, Subscription,
};
use flui_layer::{CubicBezier, CubicBezierTrack, MotionTrack, TrackTime};
use flui_objects::RenderColoredBox;
use flui_rendering::RenderResult;
use flui_rendering::RenderUpdateImpact as Impact;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::layout::{
    BoxLayout, Hooks, InMotion, KidsOf, LayoutContext, Mounted, One, Reading, Render, RenderConfig,
    Room, Sampling, Through, Tracked,
};
use flui_rendering::pipeline::{NotedLayouts, PipelineCell, PipelineOwner};
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::testing::inspect::opacity_alphas_at;
use flui_rendering::testing::{Probe, RenderTester, SceneHost, box_node};
use flui_rendering::traits::{PaintEffects, PaintOpacity, RenderObject, TransformMotion};

/// An animation moved by hand, which counts who reads it and who listens.
#[derive(Clone, Debug)]
struct Dial(Rc<DialState>);

#[derive(Debug)]
struct DialState {
    changed: ChangeNotifier,
    value: Cell<f64>,
    read: Cell<usize>,
    listened: Cell<usize>,
    withdrawn: Cell<usize>,
    read_fails: Cell<bool>,
    animating: Cell<bool>,
    motion_fails: Cell<bool>,
}

impl Dial {
    fn at(value: f64) -> Self {
        Self(Rc::new(DialState {
            changed: ChangeNotifier::new(),
            value: Cell::new(value),
            read: Cell::new(0),
            listened: Cell::new(0),
            withdrawn: Cell::new(0),
            read_fails: Cell::new(false),
            animating: Cell::new(false),
            motion_fails: Cell::new(false),
        }))
    }

    fn turn(&self, value: f64) {
        self.0.value.set(value);
        self.0.changed.notify_listeners();
    }

    /// How often it was read since the last call.
    fn reads(&self) -> usize {
        self.0.read.take()
    }

    /// How often it was listened to, and how often a listener went.
    fn heard(&self) -> (usize, usize) {
        (self.0.listened.get(), self.0.withdrawn.get())
    }
}

impl Listenable for Dial {
    fn listen(&self, listener: ListenerCallback) -> Subscription {
        self.0.listened.set(self.0.listened.get() + 1);
        let counted = Subscription::for_source(&self.0, (), |dial, (), _| {
            dial.withdrawn.set(dial.withdrawn.get() + 1);
        });
        Subscription::joined(self.0.changed.listen(listener), counted)
    }

    fn listen_with_recovery(&self, relay: ListenerObserver) -> Subscription {
        self.0.changed.listen_with_recovery(relay)
    }
}

impl Animation<f64> for Dial {
    fn value(&self) -> f64 {
        assert!(!self.0.read_fails.get(), "the read fails");
        self.0.read.set(self.0.read.get() + 1);
        self.0.value.get()
    }

    fn status(&self) -> AnimationStatus {
        AnimationStatus::Forward
    }

    fn listen_status_with_recovery(&self, _observer: StatusObserver) -> Subscription {
        self.0.changed.listen(Rc::new(|| {}))
    }

    fn is_animating(&self) -> bool {
        assert!(!self.0.motion_fails.get(), "the question fails");
        self.0.animating.get()
    }
}

/// Fades by one animation, and tells of another.
#[derive(RenderConfig)]
struct Fading {
    #[affects(by = fade)]
    opacity: Tracked<f64, Arc<MotionTrack>>,
    #[affects(semantics)]
    told: Tracked<f64>,
}

/// A track that comes or goes paints, a value moves the layer.
fn fade(
    shown: Reading<'_, f64, Arc<MotionTrack>>,
    next: Reading<'_, f64, Arc<MotionTrack>>,
) -> Impact {
    assert!(shown != next, "asked about a change alone");
    if shown.track == next.track {
        Impact::COMPOSITED_LAYER_UPDATE
    } else {
        Impact::PAINT
    }
}

impl Inspect for Fading {
    fn kind(&self) -> &'static str {
        "Fading"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl Render for Fading {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.effects(|shown| {
        PaintEffects::NONE.with_opacity(PaintOpacity::new(*shown.node.opacity.value()))
    });
}

fn fading(opacity: &Dial, told: &Dial) -> Fading {
    tracking(opacity, told, None)
}

fn tracking(opacity: &Dial, told: &Dial, track: Option<MotionTrack>) -> Fading {
    Fading {
        opacity: Tracked::new(Rc::new(opacity.clone())).with_track(track.map(Arc::new)),
        told: Tracked::new(Rc::new(told.clone())),
    }
}

fn owner() -> PipelineOwner {
    PipelineOwner::new(flui_rendering::TextContextHandle::standalone())
}

/// Inserts `node` and serves what its insertion asked for.
fn mounted(owner: &mut PipelineOwner, node: Fading) -> RenderId {
    let id = owner.insert::<BoxProtocol>(Box::new(Mounted::new(node)));
    owner.drain_pending_dirty();
    id
}

fn values(owner: &mut PipelineOwner, node: RenderId) -> (f64, f64) {
    with(owner, node, |shown| {
        let shown = shown.configuration();
        (*shown.opacity.value(), *shown.told.value())
    })
}

fn with<R>(
    owner: &mut PipelineOwner,
    node: RenderId,
    read: impl FnOnce(&mut Mounted<Fading>) -> R,
) -> R {
    let mut answer = None;
    let _ = owner
        .update_render_object::<Mounted<Fading>>(node, |shown| {
            answer = Some(read(shown));
            Impact::NONE
        })
        .expect("the node is mounted");
    answer.expect("the node was read")
}

/// A track from 1 to `rest` over 100 ms.
fn track(rest: f64) -> MotionTrack {
    CubicBezierTrack::try_new(
        CubicBezier::LINEAR,
        TrackTime::from_nanos(0),
        Duration::from_millis(100),
        1.0,
        rest,
    )
    .expect("a track")
    .into()
}

/// An animation that ticks more than once before a frame is read once, by the drain.
#[test]
fn a_value_is_read_once_for_all_the_ticks_before_a_frame() {
    let (opacity, told) = (Dial::at(0.5), Dial::at(1.0));
    let mut owner = owner();
    let node = mounted(&mut owner, fading(&opacity, &told));
    let _ = (opacity.reads(), told.reads());

    opacity.turn(0.6);
    opacity.turn(0.7);
    assert_eq!(opacity.reads(), 0, "a tick only asks for a read");
    assert_eq!(values(&mut owner, node), (0.5, 1.0));
    assert!(owner.has_pending_invalidations());
    owner.drain_pending_dirty();
    assert_eq!(opacity.reads(), 1);
    assert_eq!(values(&mut owner, node), (0.7, 1.0));
}

/// A tick that left the value where it was marks nothing after the read it asked for.
#[test]
fn a_tick_without_a_change_marks_nothing() {
    let (opacity, told) = (Dial::at(0.5), Dial::at(1.0));
    let mut run = RenderTester::mount(
        box_node(Mounted::new(fading(&opacity, &told)))
            .child(box_node(RenderColoredBox::red(10.0, 10.0))),
    )
    .with_size(Size::new(100.0, 100.0))
    .with_semantics_enabled()
    .run_frame();
    let owner = run.owner_mut();
    let _ = opacity.reads();
    opacity.turn(0.5);
    owner.drain_pending_dirty();
    assert_eq!(opacity.reads(), 1);
    assert!(!owner.has_dirty_nodes());
    opacity.turn(0.6);
    owner.drain_pending_dirty();
    assert!(owner.has_dirty_nodes());
}

/// A rebuild over the same animation runs no code of it, and another animation that has no usable
/// value yet leaves the one shown.
#[test]
fn an_update_reads_no_animation_it_already_shows_and_shows_no_value_it_cannot_use() {
    let (opacity, told) = (Dial::at(0.5), Dial::at(1.0));
    let shared: Rc<dyn Animation<f64>> = Rc::new(opacity.clone());
    let heard: Rc<dyn Animation<f64>> = Rc::new(told);
    let of = |opacity: &Rc<dyn Animation<f64>>| Fading {
        opacity: Tracked::new(Rc::clone(opacity)),
        told: Tracked::new(Rc::clone(&heard)),
    };
    let mut owner = owner();
    let node = mounted(&mut owner, of(&shared));
    opacity.0.read_fails.set(true);
    let impact = with(&mut owner, node, |node| node.update(&mut of(&shared)));
    assert_eq!(impact, Impact::NONE);
    assert_eq!(values(&mut owner, node), (0.5, 1.0));

    let unusable = Dial::at(f64::NAN);
    let other: Rc<dyn Animation<f64>> = Rc::new(unusable.clone());
    let impact = with(&mut owner, node, |node| node.update(&mut of(&other)));
    assert_eq!(impact, Impact::NONE);
    assert_eq!(values(&mut owner, node), (0.5, 1.0));
    unusable.turn(0.8);
    owner.drain_pending_dirty();
    assert_eq!(values(&mut owner, node), (0.8, 1.0));
}

/// As wide as one animation says, and seen through another.
#[derive(RenderConfig)]
struct Bar {
    #[affects(layout)]
    width: Tracked<f64>,
    #[affects(layer)]
    light: Tracked<f64>,
}

impl Inspect for Bar {
    fn kind(&self) -> &'static str {
        "Bar"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl Render for Bar {
    type Children = One<BoxProtocol>;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.effects(|shown| {
        PaintEffects::NONE.with_opacity(PaintOpacity::new(*shown.node.light.value()))
    });
}

impl BoxLayout for Bar {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let size = room.clamp(Size::new(*self.width.value(), 10.0));
        if let Some(child) = child {
            child.overlay(room, |_| Offset::ZERO)?;
        }
        Ok(size)
    }
}

/// A tick inside a frame that would move the layout is left for the next one, with no phase between
/// showing it, while the other animations of the node are read.
#[test]
fn a_value_that_moves_the_layout_waits_for_the_next_layout() {
    let (width, light) = (Dial::at(20.0), Dial::at(0.5));
    let mut run = RenderTester::mount(
        box_node(Mounted::new(Bar {
            width: Tracked::new(Rc::new(width.clone())),
            light: Tracked::new(Rc::new(light.clone())),
        }))
        .label("bar")
        .child(box_node(RenderColoredBox::red(10.0, 10.0))),
    )
    .with_constraints(BoxConstraints::loose(Size::new(100.0, 100.0)))
    .with_semantics_enabled()
    .run_layout();
    let bar = run.id("bar");
    let shown = |owner: &PipelineOwner| {
        let node = owner.render_tree().get(bar).expect("the bar is mounted");
        let size = node.as_box().and_then(|node| node.state().geometry());
        let bar = owner
            .render_object::<Mounted<Bar>>(bar)
            .expect("the node is a bar")
            .configuration();
        (*bar.width.value(), size.expect("laid out").width)
    };
    let owner = run.owner_mut();
    assert_eq!(shown(owner), (20.0, 20.0));

    width.turn(30.0);
    light.turn(0.25);
    let (painted, tree) = SceneHost::new().drive(owner, |owner, writer| {
        owner.layout_pass().into_paint().run_paint(writer)
    });
    painted.expect("painted");
    let tree = tree.expect("a first frame");
    assert_eq!(opacity_alphas_at(&tree, TrackTime::REST), [0.25]);
    assert_eq!(shown(owner), (20.0, 20.0), "before the paint");
    owner
        .layout_pass()
        .into_paint()
        .into_semantics()
        .run_semantics()
        .expect("described");
    assert_eq!(shown(owner), (20.0, 20.0), "before the semantics");
    assert!(owner.has_pending_invalidations(), "and still asked for");

    owner.drain_pending_dirty();
    owner.layout_pass().run_layout().expect("laid out");
    assert_eq!(shown(owner), (30.0, 30.0));
    assert!(!owner.has_pending_invalidations());
}

/// A value the animation has not given yet stands at the fallback, which an update brings no more.
#[test]
fn a_fallback_stands_until_the_first_usable_value() {
    let (width, light) = (Dial::at(f64::NAN), Dial::at(1.0));
    let bar = |fallback| Bar {
        width: Tracked::new(Rc::new(width.clone())).with_fallback(fallback),
        light: Tracked::new(Rc::new(light.clone())),
    };
    let shown = |owner: &PipelineOwner, node| {
        let bar = owner.render_object::<Mounted<Bar>>(node);
        *bar.expect("the node is a bar")
            .configuration()
            .width
            .value()
    };
    let mut owner = owner();
    let node = owner.insert::<BoxProtocol>(Box::new(Mounted::new(bar(7.0))));
    owner.drain_pending_dirty();
    assert_eq!(shown(&owner, node), 7.0);
    let _ = owner
        .update_render_object::<Mounted<Bar>>(node, |shown| shown.update(&mut bar(8.0)))
        .expect("the node is mounted");
    assert_eq!(shown(&owner, node), 7.0);
    width.turn(3.0);
    owner.drain_pending_dirty();
    assert_eq!(shown(&owner, node), 3.0);
    assert_eq!(
        *bar(f64::NAN).width.value(),
        0.0,
        "a fallback that is none leaves the default"
    );
}

/// A tick whose wake failed keeps the read it asked for, and the next one wakes again.
#[test]
fn a_tick_whose_wake_failed_is_not_lost() {
    let (opacity, told) = (Dial::at(0.5), Dial::at(1.0));
    let mut owner = owner();
    let node = mounted(&mut owner, fading(&opacity, &told));
    let wakes = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&wakes);
    owner.set_on_need_visual_update(move || {
        assert_ne!(counted.fetch_add(1, Relaxed), 0, "the first wake fails");
    });
    assert!(catch(|| opacity.turn(0.6)).is_err());
    assert!(owner.has_pending_invalidations());
    opacity.turn(0.6);
    assert_eq!(wakes.load(Relaxed), 2, "the same value wakes again");
    owner.drain_pending_dirty();
    assert_eq!(values(&mut owner, node), (0.6, 1.0));
}

/// A driver that asks which layouts are left counts a tick nobody has read: it may ask for one.
#[test]
fn a_driver_notes_a_node_whose_animation_ticked() {
    let (opacity, told) = (Dial::at(0.5), Dial::at(1.0));
    let mut owner = owner();
    let node = mounted(&mut owner, fading(&opacity, &told));
    let handle = owner
        .local_render_invalidation_handle(node)
        .expect("the node is attached");
    let pipeline = PipelineCell::new(owner);
    let mut noted = NotedLayouts::default();
    assert!(!pipeline.note_layout_marks(&mut noted));
    opacity.turn(0.6);
    assert!(pipeline.note_layout_marks(&mut noted));
    assert!(!pipeline.note_layout_marks(&mut noted), "noted before");
    handle.mark_needs_layout().expect("the node is attached");
    assert!(
        pipeline.note_layout_marks(&mut noted),
        "the tick used up no pass of a mark"
    );
}

/// What a node answers the drain: the marks of the fields whose value changed, and of no other.
#[test]
fn a_changed_value_marks_what_its_field_affects() {
    let (opacity, told) = (Dial::at(0.5), Dial::at(1.0));
    let mut node = Mounted::new(fading(&opacity, &told));
    let mut sample = |of_opacity, of_told| {
        opacity.0.value.set(of_opacity);
        told.0.value.set(of_told);
        let mut sampling = Sampling::before_layout();
        let impact = RenderObject::<BoxProtocol>::sample_animations(&mut node, &mut sampling);
        sampling.finish();
        impact
    };
    let _ = sample(0.5, 1.0);
    assert_eq!(sample(0.5, 1.0), Impact::NONE);
    assert_eq!(sample(0.6, 1.0), Impact::COMPOSITED_LAYER_UPDATE);
    assert_eq!(sample(0.6, 0.0), Impact::SEMANTICS);
    assert_eq!(
        sample(0.7, 1.0),
        Impact::COMPOSITED_LAYER_UPDATE | Impact::SEMANTICS
    );
    assert_eq!(sample(f64::NAN, 1.0), Impact::NONE, "not usable");
    assert_eq!(*node.configuration().opacity.value(), 0.7);
}

/// A value that is not usable from the start is the default, and one whose read panics stays, with
/// the other fields read and marked and the panic raised.
#[test]
fn a_read_that_fails_keeps_the_last_value_and_no_other_from_being_read() {
    let (opacity, told) = (Dial::at(f64::INFINITY), Dial::at(1.0));
    let mut owner = owner();
    owner.set_semantics_enabled(true);
    let node = mounted(&mut owner, fading(&opacity, &told));
    assert_eq!(values(&mut owner, node), (0.0, 1.0));

    opacity.turn(0.4);
    owner.drain_pending_dirty();
    opacity.0.read_fails.set(true);
    opacity.turn(0.8);
    told.turn(0.0);
    assert!(catch(|| owner.drain_pending_dirty()).is_err());
    assert_eq!(values(&mut owner, node), (0.4, 0.0));
    assert_eq!(owner.queued_for_semantics(), [node], "read and marked");

    opacity.0.read_fails.set(false);
    opacity.turn(0.8);
    owner.drain_pending_dirty();
    assert_eq!(
        values(&mut owner, node),
        (0.8, 0.0),
        "the next tick is read"
    );
}

/// The same animation keeps its subscription and the value read off it; another is listened to in
/// its place, and the one left is heard no more.
#[test]
fn an_update_listens_to_the_animation_it_brings_alone() {
    let (first, second, told) = (Dial::at(0.5), Dial::at(0.9), Dial::at(1.0));
    // One handle for every configuration: that is what makes it the same animation.
    let shared: Rc<dyn Animation<f64>> = Rc::new(first.clone());
    let heard: Rc<dyn Animation<f64>> = Rc::new(told.clone());
    let of = |opacity: &Rc<dyn Animation<f64>>| Fading {
        opacity: Tracked::new(Rc::clone(opacity)),
        told: Tracked::new(Rc::clone(&heard)),
    };
    let mut owner = owner();
    let mut configuration = of(&shared);
    assert_eq!(first.heard(), (0, 0), "nothing is mounted");
    let node = mounted(&mut owner, configuration);
    assert_eq!([first.heard(), told.heard()], [(1, 0); 2]);

    first.0.value.set(0.6);
    configuration = of(&shared);
    let impact = with(&mut owner, node, |node| node.update(&mut configuration));
    assert_eq!(impact, Impact::NONE, "it told of no change");
    assert_eq!(values(&mut owner, node), (0.5, 1.0));
    assert_eq!(first.heard(), (1, 0));

    let other: Rc<dyn Animation<f64>> = Rc::new(second.clone());
    configuration = of(&other);
    let impact = with(&mut owner, node, |node| node.update(&mut configuration));
    assert_eq!(impact, Impact::COMPOSITED_LAYER_UPDATE);
    assert_eq!(values(&mut owner, node), (0.9, 1.0));
    drop(configuration);
    assert_eq!([first.heard(), second.heard()], [(1, 1), (1, 0)]);
    assert_eq!(told.heard(), (1, 0));

    owner.drain_pending_dirty();
    first.turn(0.1);
    assert!(!owner.has_pending_invalidations());
    second.turn(0.2);
    owner.drain_pending_dirty();
    assert_eq!(values(&mut owner, node), (0.2, 1.0));

    owner.remove_render_object(node);
    assert_eq!([second.heard(), told.heard()], [(1, 1); 2]);
}

/// A node put back where it was shows what its animation did while it was out.
#[test]
fn a_moved_node_reads_its_animation_again() {
    let (opacity, told) = (Dial::at(0.5), Dial::at(1.0));
    let mut owner = owner();
    let node = mounted(&mut owner, fading(&opacity, &told));
    let token = owner
        .detach_render_subtrees(&[node])
        .expect("the node is attached");
    opacity.turn(0.2);
    owner
        .attach_render_subtrees(token)
        .expect("nothing changed while the node was out");
    assert_eq!(values(&mut owner, node), (0.2, 1.0));
    assert!(owner.has_pending_invalidations(), "and is marked for it");
}

/// A tick inside a frame is read before the phase that shows it, and what an earlier phase has
/// shown by then is marked for the next frame.
#[test]
fn a_tick_inside_a_frame_is_read_before_the_next_phase() {
    let (opacity, told) = (Dial::at(0.5), Dial::at(1.0));
    let mut run = RenderTester::mount(
        box_node(Mounted::new(fading(&opacity, &told)))
            .label("node")
            .child(box_node(RenderColoredBox::red(10.0, 10.0))),
    )
    .with_size(Size::new(100.0, 100.0))
    .with_semantics_enabled()
    .run_layout();
    let node = run.id("node");
    let owner = run.owner_mut();
    opacity.turn(0.25);
    let (painted, tree) = SceneHost::new().drive(owner, |owner, writer| {
        owner.layout_pass().into_paint().run_paint(writer)
    });
    painted.expect("painted");
    let tree = tree.expect("a first frame");
    assert_eq!(opacity_alphas_at(&tree, TrackTime::REST), [0.25]);

    opacity.turn(0.75);
    told.turn(0.0);
    owner
        .layout_pass()
        .into_paint()
        .into_semantics()
        .run_semantics()
        .expect("described");
    assert_eq!(values(owner, node), (0.75, 0.0));
    assert!(
        owner.has_pending_invalidations(),
        "the layer moves next frame"
    );
}

/// A track stands in place of the value until it has settled where the animation is held, and is
/// not drawn again when it is stated again, under that animation or under another.
#[test]
fn a_settled_track_is_not_drawn_again() {
    let (opacity, told) = (Dial::at(0.0), Dial::at(0.0));
    let shared: Rc<dyn Animation<f64>> = Rc::new(opacity.clone());
    let other: Rc<dyn Animation<f64>> = Rc::new(Dial::at(0.0));
    let heard: Rc<dyn Animation<f64>> = Rc::new(told);
    let of = |opacity: &Rc<dyn Animation<f64>>, track: Option<MotionTrack>| Fading {
        opacity: Tracked::new(Rc::clone(opacity)).with_track(track.map(Arc::new)),
        told: Tracked::new(Rc::clone(&heard)),
    };
    let mut node = Mounted::new(of(&shared, None));
    let settle = |node: &mut Mounted<Fading>, at| {
        RenderObject::<BoxProtocol>::track_settled(node, TrackTime::from_nanos(at))
    };
    let drawn = |node: &Mounted<Fading>| node.configuration().opacity.track().is_some();
    let (mid, end) = (50_000_000, 100_000_000);

    assert_eq!(
        node.update(&mut of(&shared, Some(track(0.0)))),
        Impact::PAINT
    );
    assert!(drawn(&node));
    assert_eq!(settle(&mut node, mid), Impact::NONE, "on its way");
    assert_eq!(settle(&mut node, end), Impact::PAINT);
    assert!(!drawn(&node));
    for animation in [&shared, &other] {
        let impact = node.update(&mut of(animation, Some(track(0.0))));
        assert_eq!(impact, Impact::NONE);
        assert!(!drawn(&node));
    }
    assert_eq!(node.update(&mut of(&other, None)), Impact::NONE);

    // The animation came to where the track rests with a tick nobody has read yet.
    assert_eq!(
        node.update(&mut of(&shared, Some(track(0.5)))),
        Impact::PAINT
    );
    assert_eq!(settle(&mut node, end), Impact::NONE, "held elsewhere");
    opacity.0.value.set(0.5);
    assert_eq!(
        settle(&mut node, end),
        Impact::COMPOSITED_LAYER_UPDATE | Impact::PAINT
    );
    assert_eq!(*node.configuration().opacity.value(), 0.5);
}

/// A read that fails while a track settles loses no mark of a field that changed.
#[test]
fn a_read_that_fails_at_the_rest_of_a_track_loses_no_mark() {
    let (opacity, told) = (Dial::at(0.0), Dial::at(1.0));
    let mut owner = owner();
    let node = mounted(&mut owner, tracking(&opacity, &told, Some(track(0.0))));
    told.0.read_fails.set(true);
    let failed = with(&mut owner, node, |node| {
        catch(|| RenderObject::<BoxProtocol>::track_settled(node, TrackTime::REST))
    });
    assert!(failed.is_err());
    let left = with(&mut owner, node, |node| {
        node.configuration().opacity.track().is_none()
    });
    assert!(left);
    assert!(
        owner.has_pending_invalidations(),
        "the track left the picture"
    );
}

/// Shows a number, or that there is none.
#[derive(RenderConfig)]
struct Tally {
    #[affects(paint)]
    count: Tracked<Option<f64>>,
}

impl Inspect for Tally {
    fn kind(&self) -> &'static str {
        "Tally"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl Render for Tally {
    type Children = Through;
}

/// `None` is a value of its own, shown in place of the last number; one that is not usable inside
/// `Some` is passed over as it would be alone.
#[test]
fn an_animation_may_say_that_there_is_nothing() {
    let held = |count| Tally {
        count: Tracked::new(Rc::new(ConstantAnimation::new(count))),
    };
    let mut owner = owner();
    let node = owner.insert::<BoxProtocol>(Box::new(Mounted::new(held(Some(3.0)))));
    owner.drain_pending_dirty();
    let mut seen = Vec::new();
    for next in [Some(4.0), Some(f64::NAN), None, Some(5.0)] {
        let _ = owner
            .update_render_object::<Mounted<Tally>>(node, |tally| {
                let impact = tally.update(&mut held(next));
                seen.push(*tally.configuration().count.value());
                impact
            })
            .expect("the node is mounted");
    }
    assert_eq!(seen, [Some(4.0), Some(4.0), None, Some(5.0)]);
}

/// Shows what its parts read.
#[derive(RenderConfig)]
struct Panel {
    #[affects(part)]
    always: Fading,
    #[affects(part = layout)]
    perhaps: Option<Box<Fading>>,
}

impl Inspect for Panel {
    fn kind(&self) -> &'static str {
        "Panel"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl Render for Panel {
    type Children = Through;
}

/// A part reads its animations and leaves out its settled tracks as a whole does, for the node of
/// the whole, whether it is always there or may be absent.
#[test]
fn a_part_reads_its_animations_and_settles_its_tracks() {
    let [opacity, told, late, heard] = [0.0, 1.0, 0.0, 1.0].map(Dial::at);
    let mut owner = owner();
    let node = owner.insert::<BoxProtocol>(Box::new(Mounted::new(Panel {
        always: tracking(&opacity, &told, Some(track(0.0))),
        perhaps: Some(Box::new(tracking(&late, &heard, Some(track(0.0))))),
    })));
    owner.drain_pending_dirty();
    let mut ask = |ask: &dyn Fn(&mut Mounted<Panel>) -> Impact| {
        let mut read = None;
        let _ = owner
            .update_render_object::<Mounted<Panel>>(node, |panel| {
                let impact = ask(panel);
                let panel = panel.configuration();
                let late = panel.perhaps.as_ref().expect("the part is there");
                read = Some((
                    impact,
                    [&panel.always, &**late]
                        .map(|part| (*part.told.value(), part.opacity.track().is_some())),
                ));
                Impact::NONE
            })
            .expect("the node is mounted");
        read.expect("the node was read")
    };
    let sample = |panel: &mut Mounted<Panel>| {
        let mut sampling = Sampling::before_layout();
        let impact = RenderObject::<BoxProtocol>::sample_animations(panel, &mut sampling);
        sampling.finish();
        impact
    };

    assert_eq!(ask(&sample), (Impact::NONE, [(1.0, true), (1.0, true)]));
    told.turn(2.0);
    assert_eq!(
        ask(&sample),
        (Impact::SEMANTICS, [(2.0, true), (1.0, true)])
    );
    heard.turn(3.0);
    assert_eq!(
        ask(&sample),
        (Impact::SEMANTICS, [(2.0, true), (3.0, true)])
    );
    let settle = |panel: &mut Mounted<Panel>| {
        RenderObject::<BoxProtocol>::track_settled(panel, TrackTime::REST)
    };
    assert_eq!(ask(&settle), (Impact::PAINT, [(2.0, false), (3.0, false)]));
}

/// Shows its child, and marks what a value says of whether a run holds it.
#[derive(RenderConfig, Inspect)]
struct Carried {
    #[affects(semantics)]
    #[inspect(skip)]
    along: Tracked<InMotion<f64>>,
}

impl Render for Carried {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE;
}

/// A value and whether a run holds its animation are one reading: a run that ends with no new value,
/// or with one that cannot be shown, changes it, and a panic in either question changes nothing.
///
/// Red-check: leave the motion out where the value cannot be shown.
/// ```diff
/// src/layout/tracked.rs
/// -            shown.value.clone()
/// +            return None;
/// ```
/// Red-check: read every value as one at rest.
/// ```diff
/// src/layout/tracked.rs
/// -        let motion = TransformMotion::when(source.is_animating());
/// +        let motion = TransformMotion::when(source.is_animating() && false);
/// ```
#[test]
fn a_run_and_its_value_are_one_reading() {
    let along = Dial::at(0.5);
    along.0.animating.set(true);
    let mut node = Mounted::new(Carried {
        along: Tracked::new(Rc::new(along.clone())),
    });
    let read = |node: &mut Mounted<Carried>| {
        let mut sampling = Sampling::before_layout();
        let impact = catch(|| RenderObject::<BoxProtocol>::sample_animations(node, &mut sampling));
        let raised = catch(|| sampling.finish()).is_err();
        (
            impact.unwrap_or(Impact::NONE),
            raised,
            *node.configuration().along.value(),
        )
    };
    let of = |value, motion| InMotion { value, motion };
    let moved = Impact::SEMANTICS;
    assert_eq!(
        read(&mut node),
        (moved, false, of(0.5, TransformMotion::Moving))
    );
    assert_eq!(read(&mut node).0, Impact::NONE);

    along.0.animating.set(false);
    assert_eq!(
        read(&mut node),
        (moved, false, of(0.5, TransformMotion::AtRest))
    );

    along.0.animating.set(true);
    let _ = read(&mut node);
    along.0.value.set(f64::NAN);
    along.0.animating.set(false);
    assert_eq!(
        read(&mut node),
        (moved, false, of(0.5, TransformMotion::AtRest))
    );

    along.0.value.set(0.7);
    along.0.animating.set(true);
    for fails in [&along.0.motion_fails, &along.0.read_fails] {
        fails.set(true);
        assert_eq!(
            read(&mut node),
            (Impact::NONE, true, of(0.5, TransformMotion::AtRest))
        );
        fails.set(false);
    }
    assert_eq!(
        read(&mut node),
        (moved, false, of(0.7, TransformMotion::Moving))
    );
}
