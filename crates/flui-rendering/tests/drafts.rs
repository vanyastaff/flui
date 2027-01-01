//! What a node remembers between frames, and what its layout asks for in return
//! (`flui_rendering::layout::LayoutContext`, ADR-0521 §5, §7): a body that runs again, is asked a
//! question, is hidden or fails leaves nothing behind, and one that ran is heard once.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use flui_foundation::RenderId;
use flui_foundation::geometry::{Axis, Offset, Size};
use flui_foundation::inspect::{Inspect, SnapshotQuery};
use flui_foundation::panic::{CaughtPanic, catch};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::error::RenderError;
use flui_rendering::layout::{
    BoxLayout, Decides, KidsOf, LayoutContext, Limit, Mounted, One, Render, RenderConfig, Room,
    Verdict,
};
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::testing::{SceneHost, inspect::box_geometry};
use flui_rendering::{RenderResult, TextContextHandle};

/// Decides on the steps a [`Stairs`] proposes, and counts its layouts.
struct Host {
    asked: RefCell<Vec<u32>>,
    runs: Cell<usize>,
    answer: Box<dyn Fn(u32) -> Verdict>,
}

impl Host {
    fn answering(answer: impl Fn(u32) -> Verdict + 'static) -> Rc<Self> {
        Rc::new(Self {
            asked: RefCell::default(),
            runs: Cell::new(0),
            answer: Box::new(answer),
        })
    }

    fn agreeable() -> Rc<Self> {
        Self::answering(|_| Verdict::Taken)
    }

    fn asked(&self) -> Vec<u32> {
        self.asked.borrow().clone()
    }
}

impl Decides<u32> for Host {
    fn decide(&self, step: u32) -> Verdict {
        self.asked.borrow_mut().push(step);
        (self.answer)(step)
    }
}

/// The step a [`Stairs`] stands on.
#[derive(Debug, Default, PartialEq, Inspect)]
struct Step {
    at: u32,
}

/// What a [`Stairs`] does beside taking its step.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Way {
    /// Asks to run again from the new step.
    Steps,
    /// Says that nothing changes from the new step.
    StepsSettled,
    /// Takes a step only where the width is open.
    StepsWhenOpen,
    /// Proposes twice.
    AsksTwice,
}

/// A box as wide as the step it stands on, which asks its host for each step up to `top`.
#[derive(RenderConfig, Inspect)]
#[remembers(Step)]
struct Stairs {
    #[affects(layout)]
    top: u32,
    #[affects(layout)]
    #[inspect(skip)]
    way: Way,
    #[affects(by = marks_nothing)]
    #[inspect(skip)]
    host: Rc<Host>,
}

fn marks_nothing(_: &Rc<Host>, _: &Rc<Host>) -> flui_rendering::RenderUpdateImpact {
    flui_rendering::RenderUpdateImpact::NONE
}

impl Stairs {
    fn new(top: u32, host: &Rc<Host>) -> Self {
        Self {
            top,
            way: Way::Steps,
            host: Rc::clone(host),
        }
    }
}

impl Render for Stairs {
    type Children = One<BoxProtocol>;
}

impl BoxLayout for Stairs {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        cx: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        self.host.runs.set(self.host.runs.get() + 1);
        let at = cx.memory().at;
        let is_kept = self.way == Way::StepsWhenOpen && room.limit(Axis::Horizontal) != Limit::Open;
        if at < self.top && !is_kept {
            let next = at + 1;
            cx.propose(&self.host, next)?;
            match self.way {
                Way::Steps | Way::StepsWhenOpen => cx.remember(Step { at: next }),
                Way::StepsSettled => cx.remember_settled(Step { at: next }),
                Way::AsksTwice => cx.propose(&self.host, next + 1)?,
            }
        }
        if let Some(child) = child {
            child.layout(room.loosen())?.place(Offset::ZERO);
        }
        Ok(room.clamp(Size::new(f64::from(at), 10.0)))
    }
}

/// Lays its child out, and shows it only while `open`.
#[derive(RenderConfig, Inspect)]
struct Curtain {
    #[affects(layout)]
    open: bool,
}

impl Render for Curtain {
    type Children = One<BoxProtocol>;
}

impl BoxLayout for Curtain {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        if let Some(child) = child {
            let child = child.layout(room.loosen())?;
            if self.open {
                child.place(Offset::ZERO);
            }
        }
        Ok(room.clamp(Size::ZERO))
    }
}

/// Asks its child how large it would be, and gives it a room of that size.
#[derive(RenderConfig, Inspect)]
struct Asking {}

impl Render for Asking {
    type Children = One<BoxProtocol>;
}

impl BoxLayout for Asking {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let child = child.expect("a child to ask");
        let asked = child.ask(room.loosen())?;
        child.layout(Room::tight(asked))?.place(Offset::ZERO);
        Ok(room.clamp(asked))
    }
}

/// Lays its child out, and then has text to wait for while `waits`.
#[derive(RenderConfig, Inspect)]
struct Waiting {
    #[affects(layout)]
    waits: bool,
}

impl Render for Waiting {
    type Children = One<BoxProtocol>;
}

impl BoxLayout for Waiting {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        if let Some(child) = child {
            child.layout(room.loosen())?.place(Offset::ZERO);
        }
        if self.waits {
            return Err(RenderError::TextContextBusy);
        }
        Ok(room.clamp(Size::ZERO))
    }
}

/// A pipeline and the scene its frames go to.
struct Stage {
    cell: PipelineCell,
    scene: SceneHost,
}

impl Stage {
    /// A tree under `root`, on a stage of 100 by 100.
    fn of<T: BoxLayout>(root: T) -> (Self, RenderId) {
        let mut owner = PipelineOwner::new(TextContextHandle::standalone());
        let root = owner.set_root_render_object(Box::new(Mounted::new(root)));
        owner.set_root_constraints(Some(BoxConstraints::loose(Size::new(100.0, 100.0))));
        let stage = Self {
            cell: PipelineCell::new(owner),
            scene: SceneHost::new(),
        };
        (stage, root)
    }

    fn add<T: BoxLayout>(&self, parent: RenderId, child: T) -> RenderId {
        self.cell.with_mut(|owner| {
            owner
                .insert_child_render_object::<BoxProtocol>(parent, Box::new(Mounted::new(child)))
                .expect("the parent is in the tree")
        })
    }

    fn frame(&mut self) {
        self.try_frame().expect("the frame lays out");
    }

    fn try_frame(&mut self) -> Result<(), RenderError> {
        self.scene
            .run_cell_frame(&self.cell)
            .map(|_| ())
            .map_err(flui_foundation::TreeError::into_error)
    }

    fn update<T: Render>(&self, id: RenderId, mut next: T) {
        // The cell has applied it.
        let _ = self
            .cell
            .update_render_object::<Mounted<T>>(id, |shown| shown.update(&mut next))
            .expect("the node shows this configuration");
    }

    fn mark(&self, id: RenderId) {
        self.cell.with_mut(|owner| owner.mark_needs_layout(id));
    }

    fn width(&self, id: RenderId) -> f64 {
        self.cell
            .with(|owner| box_geometry(owner, id))
            .expect("the box is laid out")
            .width
    }

    /// The wakes asked for from here on.
    fn wakes(&self) -> Arc<AtomicUsize> {
        let wakes = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&wakes);
        self.cell.with_mut(|owner| {
            owner.set_on_need_visual_update(move || {
                count.fetch_add(1, Relaxed);
            });
        });
        wakes
    }
}

fn text_of(panic: &CaughtPanic) -> &str {
    panic.text().unwrap_or_default()
}

#[test]
fn a_body_that_runs_twice_in_a_frame_is_heard_once() {
    let host = Host::agreeable();
    let (mut stage, stairs) = Stage::of(Stairs::new(1, &host));

    stage.cell.run_layout().expect("the first pass");
    stage.mark(stairs);
    stage.frame();
    assert_eq!(host.runs.get(), 2, "the body ran in both passes");
    assert_eq!(host.asked(), [1], "and asked once");
    assert_eq!(
        stage.width(stairs),
        0.0,
        "from the step it began the frame with"
    );

    stage.frame();
    assert_eq!(
        (host.runs.get(), stage.width(stairs)),
        (3, 1.0),
        "a node that remembers runs again in the next frame, from what it remembers"
    );
    let wakes = stage.wakes();
    stage.frame();
    assert_eq!(host.runs.get(), 3, "and rests once nothing changes");
    assert_eq!(wakes.load(Relaxed), 0, "a node at rest wakes nobody");
}

#[test]
fn a_node_that_remembers_wakes_the_host_for_the_frame_it_asks_for() {
    let host = Host::agreeable();
    let (mut stage, _) = Stage::of(Stairs::new(1, &host));
    stage.cell.run_layout().expect("the first pass");
    let wakes = stage.wakes();
    stage.frame();
    assert_eq!(wakes.load(Relaxed), 1);
}

#[test]
fn a_settled_memory_asks_for_no_layout() {
    let host = Host::agreeable();
    let (mut stage, stairs) = Stage::of(Stairs {
        way: Way::StepsSettled,
        ..Stairs::new(1, &host)
    });
    stage.frame();
    stage.frame();
    assert_eq!(
        host.runs.get(),
        1,
        "the node is not laid out for its own sake"
    );
    stage.mark(stairs);
    stage.frame();
    assert_eq!(stage.width(stairs), 1.0, "and has the memory by then");
    assert_eq!(host.asked(), [1]);
}

/// What a settled memory promises is about the room the node has, and the question may have been about
/// another.
#[test]
fn a_settled_memory_of_a_node_that_was_asked_is_laid_out_again() {
    let host = Host::agreeable();
    let (mut stage, asking) = Stage::of(Asking {});
    let stairs = stage.add(
        asking,
        Stairs {
            way: Way::StepsSettled,
            ..Stairs::new(1, &host)
        },
    );
    stage.frame();
    assert_eq!(stage.width(asking), 0.0);
    stage.frame();
    assert_eq!(
        (stage.width(asking), stage.width(stairs)),
        (1.0, 1.0),
        "the one that asked rests on an answer from the new memory"
    );
    let runs = host.runs.get();
    stage.frame();
    assert_eq!(host.runs.get(), runs, "and both rest then");
}

#[test]
fn whoever_decides_finds_the_pipeline_free() {
    let reach: Rc<RefCell<Option<PipelineCell>>> = Rc::default();
    let seen = Rc::clone(&reach);
    let host = Host::answering(move |_| {
        let cell = seen.borrow();
        assert!(cell.as_ref().is_some_and(PipelineCell::is_free));
        Verdict::Taken
    });
    let (mut stage, _) = Stage::of(Stairs::new(1, &host));
    *reach.borrow_mut() = Some(stage.cell.clone());
    stage.frame();
    assert_eq!(host.asked(), [1]);
    reach.take();
}

#[test]
fn a_frame_started_by_whoever_decides_is_refused() {
    let reach: Rc<RefCell<Option<PipelineCell>>> = Rc::default();
    let seen = Rc::clone(&reach);
    let host = Host::answering(move |_| {
        if let Some(cell) = seen.take() {
            let _ = cell.run_layout();
        }
        Verdict::Taken
    });
    let (mut stage, stairs) = Stage::of(Stairs::new(1, &host));
    *reach.borrow_mut() = Some(stage.cell.clone());
    let refusal = catch(|| stage.try_frame()).expect_err("the frame unwinds with the refusal");
    assert!(
        text_of(&refusal).contains("by whoever decides on what the layout of this frame proposed"),
        "{refusal:?}"
    );

    stage.frame();
    stage.frame();
    assert_eq!(host.asked(), [1, 1], "the proposal is made again");
    assert_eq!(stage.width(stairs), 1.0);
}

#[test]
fn a_listener_that_always_refuses_stops_waking_the_host() {
    let host = Host::answering(|_| Verdict::Again);
    let (mut stage, stairs) = Stage::of(Stairs::new(1, &host));
    for _ in 0..20 {
        stage.frame();
    }
    assert_eq!(host.runs.get(), 9, "one layout, and the eight it asked for");
    assert_eq!(stage.width(stairs), 0.0, "a refused step is not taken");

    let wakes = stage.wakes();
    for _ in 0..3 {
        stage.frame();
    }
    assert_eq!(wakes.load(Relaxed), 0);

    stage.mark(stairs);
    for _ in 0..20 {
        stage.frame();
    }
    assert_eq!(
        host.runs.get(),
        18,
        "a change from outside has it ask again"
    );
}

#[test]
fn a_node_that_moves_its_own_room_stops_waking_the_host_too() {
    let host = Host::agreeable();
    let (mut stage, asking) = Stage::of(Asking {});
    // Each step is another size, and its parent gives it a room of that size.
    stage.add(asking, Stairs::new(100, &host));
    for _ in 0..20 {
        stage.frame();
    }
    assert_eq!(
        host.asked().len(),
        9,
        "the first layout, and eight of its own"
    );
    let wakes = stage.wakes();
    stage.frame();
    assert_eq!(wakes.load(Relaxed), 0);
}

#[test]
fn a_layout_asked_from_outside_is_not_counted_as_the_nodes_own() {
    // Marked itself in one case, and in the other laid out in another room.
    for is_marked in [true, false] {
        let host = Host::agreeable();
        let (mut stage, curtain) = Stage::of(Curtain { open: true });
        let stairs = stage.add(curtain, Stairs::new(100, &host));
        for frame in 0..9_u32 {
            if is_marked {
                stage.mark(stairs);
            } else {
                let room = Size::new(100.0, 100.0 + f64::from(frame));
                (stage.cell).with_mut(|owner| {
                    owner.set_root_constraints(Some(BoxConstraints::loose(room)));
                });
            }
            stage.frame();
        }
        let runs = host.runs.get();
        stage.frame();
        assert_eq!(
            host.runs.get(),
            runs + 1,
            "marked {is_marked}: the node is heard when it asks by itself"
        );
    }
}

#[test]
fn a_panic_of_whoever_decides_refuses_and_leaves_no_other_unheard() {
    let armed = Rc::new(Cell::new(true));
    let is_armed = Rc::clone(&armed);
    let failing = Host::answering(move |_| {
        assert!(!is_armed.replace(false), "the host fails");
        Verdict::Taken
    });
    let other = Host::agreeable();
    // The inner one is laid out first, so it is heard first.
    let (mut stage, outer) = Stage::of(Stairs::new(1, &other));
    let inner = stage.add(outer, Stairs::new(1, &failing));

    let panic = catch(|| stage.try_frame()).expect_err("the panic goes on");
    assert_eq!(text_of(&panic), "the host fails");
    assert_eq!(other.asked(), [1], "the other node was heard");

    stage.frame();
    stage.frame();
    assert_eq!(failing.asked(), [1, 1], "the failed proposal is made again");
    assert_eq!(other.asked(), [1], "and the one that was taken is not");
    assert_eq!((stage.width(outer), stage.width(inner)), (1.0, 1.0));
}

#[test]
fn a_question_leaves_no_draft() {
    let host = Host::agreeable();
    let (mut stage, stairs) = Stage::of(Stairs {
        way: Way::StepsWhenOpen,
        ..Stairs::new(1, &host)
    });
    stage.frame();
    stage
        .cell
        .with_mut(|owner| owner.box_dry_layout(stairs, BoxConstraints::UNCONSTRAINED))
        .expect("the box answers");
    assert_eq!(host.runs.get(), 2, "the question ran the body");
    stage.frame();
    assert_eq!(host.asked(), [0; 0], "and nothing was asked of the host");
}

#[test]
fn a_draft_of_a_hidden_node_waits_until_it_is_shown() {
    let host = Host::agreeable();
    let (mut stage, curtain) = Stage::of(Curtain { open: false });
    let stairs = stage.add(curtain, Stairs::new(1, &host));
    stage.frame();
    stage.frame();
    assert_eq!((host.runs.get(), host.asked()), (1, vec![]));

    stage.update(curtain, Curtain { open: true });
    stage.frame();
    assert_eq!(host.asked(), [1], "the draft of its last layout is heard");
    stage.frame();
    assert_eq!(stage.width(stairs), 1.0);
}

#[test]
fn a_waiting_draft_does_not_reach_a_replaced_listener() {
    let (replaced, next) = (Host::agreeable(), Host::agreeable());
    let (mut stage, curtain) = Stage::of(Curtain { open: false });
    let stairs = stage.add(curtain, Stairs::new(1, &replaced));
    stage.frame();

    // The field of the host marks nothing.
    stage.update(stairs, Stairs::new(1, &next));
    stage.update(curtain, Curtain { open: true });
    stage.frame();
    assert_eq!((replaced.asked(), next.asked()), (vec![], vec![1]));
}

#[test]
fn a_draft_outlives_a_suspended_frame() {
    let host = Host::agreeable();
    let (mut stage, waiting) = Stage::of(Waiting { waits: true });
    let stairs = stage.add(waiting, Stairs::new(1, &host));
    stage
        .try_frame()
        .expect_err("the frame waits for the text context");
    assert_eq!((host.runs.get(), host.asked()), (1, vec![]));

    stage.update(waiting, Waiting { waits: false });
    stage.frame();
    assert_eq!(
        (host.runs.get(), host.asked()),
        (1, vec![1]),
        "a node that is laid out does not run again to be heard"
    );
    stage.frame();
    assert_eq!(stage.width(stairs), 1.0);
}

#[test]
fn a_node_that_moves_keeps_what_it_asked_for() {
    let host = Host::agreeable();
    let (mut stage, waiting) = Stage::of(Waiting { waits: true });
    let moved = stage.add(waiting, Curtain { open: true });
    let stairs = stage.add(moved, Stairs::new(1, &host));
    let relocate = |stage: &Stage| {
        stage.cell.with_mut(|owner| {
            let token = owner
                .detach_render_subtrees(&[moved])
                .expect("the node is attached");
            flui_rendering::testing::append_child(owner, waiting, moved);
            owner
                .attach_render_subtrees(token)
                .expect("nothing changed while the node was out");
        });
    };
    stage
        .try_frame()
        .expect_err("the frame waits for the text context");
    relocate(&stage);
    stage.update(waiting, Waiting { waits: false });
    stage.frame();
    assert_eq!(host.asked(), [1], "the draft that waited is heard");

    relocate(&stage);
    stage.frame();
    assert_eq!(stage.width(stairs), 1.0, "and so is the layout asked for");
}

#[test]
fn a_node_removed_by_whoever_decides_loses_its_draft() {
    let reach: Rc<RefCell<Option<(PipelineCell, RenderId)>>> = Rc::default();
    let seen = Rc::clone(&reach);
    let removing = Host::answering(move |_| {
        if let Some((cell, id)) = seen.take() {
            assert_eq!(cell.remove_render_object(id), 2);
        }
        Verdict::Taken
    });
    let other = Host::agreeable();
    let (mut stage, root) = Stage::of(Curtain { open: true });
    // The inner one is heard first, and takes both out.
    let outer = stage.add(root, Stairs::new(1, &other));
    stage.add(outer, Stairs::new(1, &removing));
    *reach.borrow_mut() = Some((stage.cell.clone(), outer));
    let refusal = stage.try_frame();
    assert!(
        matches!(refusal, Err(RenderError::PaintBeforeLayout)),
        "an edit of the tree is not painted without its layout: {refusal:?}"
    );
    assert_eq!((removing.asked(), other.asked()), (vec![1], vec![]));
    stage.frame();
}

#[test]
fn a_run_makes_one_proposal() {
    let host = Host::agreeable();
    let (mut stage, _) = Stage::of(Stairs {
        way: Way::AsksTwice,
        ..Stairs::new(1, &host)
    });
    let refusal = stage.try_frame().expect_err("the second one is refused");
    assert!(
        matches!(refusal, RenderError::ContractViolation { what, .. } if what.contains("second proposal")),
        "{refusal:?}"
    );
    assert_eq!(host.asked(), [0; 0], "a run that failed is not heard");
}

#[test]
fn what_a_node_remembers_is_among_the_facts_of_its_layout() {
    let host = Host::agreeable();
    let (mut stage, _) = Stage::of(Stairs::new(1, &host));
    stage.frame();
    let snapshot = stage
        .cell
        .inspect_render(SnapshotQuery::default())
        .expect("no frame runs");
    assert!(format!("{snapshot:?}").contains("\"at\""), "{snapshot:?}");
}

/// A pass that asks for nothing does not end the row of a node that asks in a later pass of the same
/// frame.
#[test]
fn a_frame_of_two_passes_counts_once_for_a_node_that_asks() {
    let host = Host::agreeable();
    let mut stairs = Stairs::new(100, &host);
    stairs.way = Way::StepsWhenOpen;
    let (mut stage, _) = Stage::of(stairs);
    let give = |stage: &Stage, width: f64| {
        let room = BoxConstraints::new(0.0, width, 0.0, 100.0);
        (stage.cell).with_mut(|owner| owner.set_root_constraints(Some(room)));
    };
    give(&stage, f64::INFINITY);
    stage.frame();
    for _ in 0..20 {
        if !stage.cell.with(PipelineOwner::has_pending_invalidations) {
            break;
        }
        stage.cell.answering_layout(|| give(&stage, 100.0));
        stage.cell.run_layout().expect("the first pass lays out");
        stage.cell.answering_layout(|| give(&stage, f64::INFINITY));
        stage.frame();
    }
    assert_eq!(
        host.asked().len(),
        9,
        "the first layout, and eight of its own"
    );
}

/// A build that panics leaves the count as it was: what it marked before is still its answer to a
/// layout.
#[test]
fn a_build_that_panics_is_still_an_answer_to_a_layout() {
    let host = Host::agreeable();
    let (mut stage, stairs) = Stage::of(Stairs::new(100, &host));
    stage.frame();
    for _ in 0..20 {
        if !stage.cell.with(PipelineOwner::has_pending_invalidations) {
            break;
        }
        let caught = catch(|| {
            stage.cell.answering_layout(|| {
                stage.mark(stairs);
                panic!("the build failed");
            });
        });
        assert!(caught.is_err());
        stage.frame();
    }
    assert_eq!(host.asked().len(), 9);
}
