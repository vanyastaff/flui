//! An agent's reads of a window's trees (ADR-0238 §6, ADR-0242): the element, render and layer
//! trees as the typed snapshot they describe themselves with, a subtree by its handle, and the
//! limits.

use super::LeasedWindow;
use flui_foundation::inspect::Link;
use flui_protocol::method;
use flui_protocol::{
    error::ErrorCode, error::ErrorObject, error::HandleKind, error::Retry, inspect::InspectLevel,
    inspect::InspectNode, inspect::InspectParams, inspect::InspectReading, tree::WindowId,
};
use flui_view::dev_agent::AgentAnswer;

use super::agent_semantics::{counter, frame};
use super::pump_transaction::manual_clock_ui_runtime;
use super::*;

static_assertions::assert_impl_all!(AgentAnswer<InspectReading>: Send);

/// The tree an inspection reads: one window method each.
#[derive(Debug, Clone, Copy)]
enum InspectTarget {
    Widgets,
    Render,
    Layers,
}

/// Asks `window` to inspect `target` with `params`.
fn ask(
    window: &LeasedWindow,
    target: InspectTarget,
    params: InspectParams,
) -> Result<AgentAnswer<InspectReading>, ErrorObject> {
    match target {
        InspectTarget::Widgets => window.call::<method::InspectWidgetTree>(params),
        InspectTarget::Render => window.call::<method::InspectRenderTree>(params),
        InspectTarget::Layers => window.call::<method::InspectLayerTree>(params),
    }
}

fn window_id(ui_runtime: &UiRuntime) -> WindowId {
    WindowId::from_u64(ui_runtime.presentation_id().as_u64())
        .expect("a presentation id packs a non-zero generation")
}

/// Asserts `error` is the `gone` a closed `window` answers.
fn assert_window_gone(error: &ErrorObject, window: WindowId) {
    assert_eq!(
        (error.code, error.kind, error.handle.as_deref()),
        (
            ErrorCode::Gone,
            Some(HandleKind::Window),
            Some(window.to_string().as_str())
        )
    );
}

/// A counter on a manual clock, one frame in, and its window.
fn shown() -> (UiRuntime, LeasedWindow) {
    let clock = flui_foundation::ManualClock::new();
    let ui_runtime = manual_clock_ui_runtime(&clock);
    let _presses = counter(&ui_runtime, None);
    let window = ui_runtime
        .leased_window(ui_runtime.presentation_id())
        .expect("the ui_runtime hosts its primary presentation");
    let mut sink = ScriptedSink::always_presents();
    frame(&ui_runtime, &mut sink);
    (ui_runtime, window)
}

fn inspect(
    ui_runtime: &UiRuntime,
    window: &LeasedWindow,
    target: InspectTarget,
    params: InspectParams,
) -> Result<InspectReading, ErrorObject> {
    let mut reply = ask(window, target, params).expect("the inbox has room");
    let _report = ui_runtime.drain_commands();
    reply.try_take().expect("the owner answered at the drain")
}

fn whole(
    ui_runtime: &UiRuntime,
    window: &LeasedWindow,
    target: InspectTarget,
) -> Result<InspectReading, ErrorObject> {
    inspect(
        ui_runtime,
        window,
        target,
        InspectParams::new(window_id(ui_runtime)),
    )
}

fn link_of(node: &InspectNode) -> Link {
    node.id.as_str().parse().expect("a node of a tree")
}

#[test]
fn each_tree_answers_with_its_own_handles() {
    let (ui_runtime, window) = shown();
    for (target, prefix) in [(InspectTarget::Widgets, 'v'), (InspectTarget::Render, 'r')] {
        let reading = whole(&ui_runtime, &window, target)
            .unwrap_or_else(|error| panic!("{target:?}: {error}"));
        assert_eq!(reading.nodes.roots().count(), 1, "{target:?} is one tree");
        assert!(!reading.truncated, "{target:?}: nothing was cut");
        assert!(
            reading.nodes.len() > 1,
            "{target:?}: a counter has more than a root"
        );
        for node in &reading.nodes {
            assert_eq!(link_of(&node).prefix(), prefix, "{target:?}: {}", node.id);
            assert!(!node.kind.is_empty(), "{target:?}: {} has a kind", node.id);
        }
    }
}

/// A render link holds the render object's name (ADR-0565 §4): the owner resolves the link it
/// printed back to its own node, and the node the read starts at is the one the link names.
#[test]
fn a_rooted_render_inspection_finds_the_node_its_link_names() {
    let (ui_runtime, window) = shown();
    let pipeline = ui_runtime.pipeline_for_test();
    let (root, child) = pipeline.with(|owner| {
        let root = owner.root_id().expect("the counter has a root");
        let child = *owner
            .render_tree()
            .children(root)
            .first()
            .expect("the root has a child");
        (root, child)
    });
    assert!(
        child.seal().is_some(),
        "a node of an owner carries its seal"
    );
    let mut params = InspectParams::new(window_id(&ui_runtime));
    let link = Link::Render(child.name()).to_string();
    assert_eq!(
        link,
        format!("r{}", child.index()),
        "a first count prints no suffix"
    );
    params.root = Some(link.parse().expect("a render object's handle"));
    let sub = inspect(&ui_runtime, &window, InspectTarget::Render, params).expect("a subtree");
    let first = sub.nodes.first().expect("the read starts at its root");
    assert_eq!(
        first.node().id.as_str(),
        link,
        "the read starts at the node the link names"
    );
    assert_ne!(child, root);
}

#[test]
fn a_subtree_is_read_by_its_handle() {
    let (ui_runtime, window) = shown();
    let all = whole(&ui_runtime, &window, InspectTarget::Render).expect("the render tree");
    let child = all.nodes.iter().nth(1).expect("a tree of more than a root");

    let mut params = InspectParams::new(window_id(&ui_runtime));
    params.root = Some(child.id.clone());
    let sub = inspect(&ui_runtime, &window, InspectTarget::Render, params).expect("a subtree");
    assert_eq!(
        sub.nodes.first().map(|node| &node.node().id),
        Some(&child.id)
    );
    assert!(
        sub.nodes.len() < all.nodes.len(),
        "a subtree is a part of the tree"
    );
}

#[test]
fn a_root_that_is_not_a_node_of_the_tree_asked_is_refused_or_gone() {
    let (ui_runtime, window) = shown();
    let of = |root: &str, target| {
        let mut params = InspectParams::new(window_id(&ui_runtime));
        params.root = Some(root.parse().expect("a node's name"));
        inspect(&ui_runtime, &window, target, params).expect_err("no node of that tree")
    };
    for (root, target) in [
        ("r1", InspectTarget::Widgets),
        ("v1", InspectTarget::Render),
    ] {
        assert_eq!(
            of(root, target).code,
            ErrorCode::InvalidArgument,
            "`{root}`"
        );
    }

    let gone = of("r999999", InspectTarget::Render);
    assert_eq!(gone.code, ErrorCode::Gone);
    assert_eq!(
        (gone.kind, gone.handle.as_deref()),
        (Some(HandleKind::InspectNode), Some("r999999")),
        "the root that is gone is named"
    );
}

#[test]
fn the_limits_cut_the_tree_and_say_so() {
    let (ui_runtime, window) = shown();
    let mut params = InspectParams::new(window_id(&ui_runtime));
    params.max_nodes = Some(2);
    let cut = inspect(&ui_runtime, &window, InspectTarget::Widgets, params).expect("a cut read");
    assert_eq!(cut.nodes.len(), 2);
    assert!(cut.truncated);
    assert!(cut.nodes.iter().any(|node| node.omitted_children > 0));

    let mut params = InspectParams::new(window_id(&ui_runtime));
    params.max_depth = Some(0);
    let root_only =
        inspect(&ui_runtime, &window, InspectTarget::Render, params).expect("a root only");
    assert_eq!(root_only.nodes.len(), 1);
    assert!(root_only.truncated);
}

#[test]
fn a_deeper_level_adds_fields() {
    let (ui_runtime, window) = shown();
    let fields = |level| {
        let mut params = InspectParams::new(window_id(&ui_runtime));
        params.level = level;
        let reading =
            inspect(&ui_runtime, &window, InspectTarget::Render, params).expect("the render tree");
        reading
            .nodes
            .iter()
            .map(|node| node.fields.len())
            .sum::<usize>()
    };
    assert!(fields(InspectLevel::Debug) > fields(InspectLevel::Summary));
}

#[test]
fn a_window_that_closed_answers_gone() {
    let mut ui_runtime = UiRuntime::for_test();
    let second = ui_runtime.install_second_presentation_for_test();
    let window = ui_runtime
        .leased_window(second)
        .expect("the ui_runtime hosts the second presentation");
    assert!(ui_runtime.close_presentation_entered(second));

    let second_window =
        WindowId::from_u64(second.as_u64()).expect("a presentation id packs a generation");
    let error = ask(
        &window,
        InspectTarget::Widgets,
        InspectParams::new(second_window),
    )
    .expect_err("the window is gone");
    assert_window_gone(&error, second_window);
}

/// The question a render object panics at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// What it is.
    Kind,
    /// Where its own drawing is placed.
    DrawnTransform,
}

/// A runtime woken through `wake`, whose window shows a render object that panics when asked
/// `question` while the returned flag is set, and the agent's window onto it.
fn runtime_with_a_panicking_render_object(
    wake: Arc<dyn Fn() + Send + Sync>,
    question: Asked,
) -> (UiRuntime, LeasedWindow, Arc<AtomicBool>) {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use flui_foundation::Leaf;
    use flui_foundation::geometry::Size;
    use flui_rendering::{
        BoxLayoutContext, PaintContext, parent_data::BoxParentData, traits::RenderBox,
    };
    use flui_view::{IntoView, RenderView, View};
    use flui_widgets::{Stack, Text};

    #[derive(Debug)]
    struct PanicsWhenAskedBox(Arc<AtomicBool>, Asked);
    impl PanicsWhenAskedBox {
        fn asked(&self, question: Asked) {
            assert!(
                self.1 != question || !self.0.load(Ordering::SeqCst),
                "a render object that cannot answer {question:?}"
            );
        }
    }
    impl flui_foundation::inspect::Inspect for PanicsWhenAskedBox {
        fn kind(&self) -> &'static str {
            self.asked(Asked::Kind);
            "PanicsWhenAskedBox"
        }

        fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
    }
    impl RenderBox for PanicsWhenAskedBox {
        type Arity = Leaf;
        type ParentData = BoxParentData;
        fn perform_layout(
            &mut self,
            _ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
        ) -> flui_rendering::RenderResult<Size> {
            Ok(Size::new(10.0, 10.0))
        }
        fn paint(&self, _ctx: &mut PaintContext<'_, Leaf>) {}
        fn drawn_transform(&self, _size: Size) -> Option<flui_foundation::geometry::Matrix4> {
            self.asked(Asked::DrawnTransform);
            None
        }
    }

    #[derive(Clone)]
    struct PanicsWhenAsked(Arc<AtomicBool>, Asked);
    impl RenderView for PanicsWhenAsked {
        type Protocol = flui_rendering::protocol::BoxProtocol;
        type RenderObject = PanicsWhenAskedBox;
        fn create_render_object(
            &self,
            _ctx: &flui_view::RenderObjectContext<'_>,
        ) -> PanicsWhenAskedBox {
            PanicsWhenAskedBox(Arc::clone(&self.0), self.1)
        }
        fn update_render_object(
            &self,
            _ctx: &flui_view::RenderObjectContext<'_>,
            _render_object: &mut PanicsWhenAskedBox,
        ) -> flui_rendering::RenderUpdateImpact {
            flui_rendering::RenderUpdateImpact::NONE
        }
    }
    impl View for PanicsWhenAsked {
        fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
            flui_view::element::ElementKind::render_variable(self)
        }
    }

    let panics = Arc::new(AtomicBool::new(false));
    let ui_runtime = new_runtime(wake).expect("runtime");
    ui_runtime
        .enter(|ui_runtime| {
            ui_runtime.attach_root_widget_to_for_test(
                ui_runtime.presentation_id(),
                &Stack::new(vec![
                    Text::new("Press").into_view().boxed(),
                    PanicsWhenAsked(Arc::clone(&panics), question)
                        .into_view()
                        .boxed(),
                ]),
            )
        })
        .expect("the stack attaches");
    let window = ui_runtime
        .leased_window(ui_runtime.presentation_id())
        .expect("the ui_runtime hosts its primary presentation");
    let mut sink = ScriptedSink::always_presents();
    frame(&ui_runtime, &mut sink);
    (ui_runtime, window, panics)
}

/// A render object's `kind` is app code the read calls: its panic answers the request with
/// `platform` before the panic continues on the owner thread, so the agent is not told
/// the runtime is gone.
#[test]
fn a_render_object_that_panics_while_read_answers_platform_before_the_owner_resumes() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    let (ui_runtime, window, panics) =
        runtime_with_a_panicking_render_object(Arc::new(|| {}), Asked::Kind);

    panics.store(true, Ordering::SeqCst);
    let mut reply = ask(
        &window,
        InspectTarget::Render,
        InspectParams::new(window_id(&ui_runtime)),
    )
    .expect("the inbox has room");
    let unwound = catch_unwind(AssertUnwindSafe(|| ui_runtime.drain_commands()));
    panics.store(false, Ordering::SeqCst);
    assert!(unwound.is_err(), "the panic continues on the owner");
    let failed = reply
        .try_take()
        .expect("the reply was answered before unwinding")
        .expect_err("the panic is the answer");
    assert_eq!(failed.code, ErrorCode::Platform);
    assert!(
        failed.message.contains("reading the tree panicked"),
        "{}",
        failed.message
    );
    assert_eq!(failed.effect, None, "a read changes nothing");
}

/// The render objects of the window that say where it shows them, by kind.
fn placed(ui_runtime: &UiRuntime, window: &LeasedWindow) -> Vec<String> {
    let reading = whole(ui_runtime, window, InspectTarget::Render).expect("the render tree");
    assert!(
        reading.nodes.len() > 1,
        "the tree is answered whole: {reading:?}"
    );
    reading
        .nodes
        .iter()
        .filter(|node| node.shown.is_some())
        .map(|node| node.kind.clone())
        .collect::<Vec<_>>()
}

/// A render object that panics when asked where it is drawn, a question only this read asks of
/// it, costs the tree its places and not the answer, and the owner goes on.
///
/// Fails when the panic leaves the read: the agent is answered `platform`, and the owner unwinds.
#[test]
fn a_render_object_that_panics_when_placed_leaves_the_tree_without_places() {
    let (ui_runtime, window, panics) =
        runtime_with_a_panicking_render_object(Arc::new(|| {}), Asked::DrawnTransform);
    let healthy = placed(&ui_runtime, &window);
    assert!(
        healthy.iter().any(|kind| kind == "PanicsWhenAskedBox"),
        "{healthy:?}"
    );

    panics.store(true, Ordering::SeqCst);
    assert_eq!(placed(&ui_runtime, &window), Vec::<String>::new());

    panics.store(false, Ordering::SeqCst);
    assert_eq!(placed(&ui_runtime, &window), healthy);
}

/// While a frame that stopped part-way has withdrawn the window's layout, a render object says no
/// place: what the abandoned pass laid out was never shown.
#[test]
fn a_withdrawn_layout_has_no_places() {
    let (ui_runtime, window) = shown();
    let whole = placed(&ui_runtime, &window);
    assert_ne!(whole, Vec::<String>::new());

    let pipeline = ui_runtime
        .presentations
        .get(ui_runtime.presentation_id())
        .expect("the primary presentation is hosted")
        .pipeline();
    pipeline.withdraw_layout();
    assert_eq!(placed(&ui_runtime, &window), Vec::<String>::new());
    pipeline.publish_layout();
    assert_eq!(placed(&ui_runtime, &window), whole);
}

/// A job's panic resumes after the owner is woken for the commands queued behind it, and a wake
/// that fails does not replace it. With nothing queued the owner is not woken.
#[test]
fn an_agent_job_that_panics_wakes_the_owner_for_its_queued_tail_and_stays_first() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    for (queued_behind, wakes_expected) in [(true, 1), (false, 0)] {
        let wakes = Arc::new(AtomicUsize::new(0));
        let wake_fails = Arc::new(AtomicBool::new(false));
        let (counted, failing) = (Arc::clone(&wakes), Arc::clone(&wake_fails));
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            assert!(!failing.load(Ordering::SeqCst), "wake probe");
        });
        let (ui_runtime, window, panics) =
            runtime_with_a_panicking_render_object(wake, Asked::Kind);
        panics.store(true, Ordering::SeqCst);
        let mut reply = ask(
            &window,
            InspectTarget::Render,
            InspectParams::new(window_id(&ui_runtime)),
        )
        .expect("the inbox has room");
        if queued_behind {
            ui_runtime
                .command_sender()
                .send_assistive_focus(None)
                .expect("the inbox has room");
        }
        wake_fails.store(true, Ordering::SeqCst);
        let before = wakes.load(Ordering::SeqCst);

        let unwound = catch_unwind(AssertUnwindSafe(|| ui_runtime.drain_commands()));
        panics.store(false, Ordering::SeqCst);

        let payload = unwound.expect_err("the job's panic continues on the owner");
        assert_eq!(
            flui_foundation::panic::payload_text(&*payload),
            Some("a render object that cannot answer Kind"),
            "the job's panic, not the wake's (queued behind: {queued_behind})"
        );
        assert_eq!(
            wakes.load(Ordering::SeqCst) - before,
            wakes_expected,
            "owner wakes (queued behind: {queued_behind})"
        );
        reply
            .try_take()
            .expect("the reply was answered before unwinding")
            .expect_err("the panic is the answer");
    }
}

/// An answer nobody waits for is traced by its code and element alone, never by its text: an
/// agent that stopped waiting for a refused read leaves one event with the error's code.
#[test]
fn an_answer_nobody_waits_for_is_traced_by_code_alone() {
    let (ui_runtime, window) = shown();
    let mut params = InspectParams::new(window_id(&ui_runtime));
    params.root = Some("r999999".parse().expect("a node's handle"));
    let asked = ask(&window, InspectTarget::Render, params).expect("the inbox has room");
    drop(asked);
    let (_report, log) = flui_testing::log_capture::capture(|| ui_runtime.drain_commands());

    let traced: Vec<_> = log
        .records()
        .iter()
        .filter(|record| record.message.contains("reply nobody waits for"))
        .collect();
    assert_eq!(traced.len(), 1, "one event: {log:?}");
    let record = traced[0];
    assert!(
        record
            .field("code")
            .is_some_and(|code| code.contains("gone")),
        "the error's code is traced: {record:?}"
    );
    assert!(
        record
            .fields
            .iter()
            .all(|(_, value)| !value.contains("r999999")),
        "the answer's text stays out of the log: {record:?}"
    );
}

fn park_layers(
    ui_runtime: &UiRuntime,
    window: &LeasedWindow,
    params: InspectParams,
) -> AgentAnswer<InspectReading> {
    let reply = ask(window, InspectTarget::Layers, params).expect("the inbox has room");
    let _report = ui_runtime.drain_commands();
    reply
}

#[test]
fn the_layers_are_read_from_the_next_scene_the_window_shows() {
    let (ui_runtime, window) = shown();
    let mut parked = park_layers(
        &ui_runtime,
        &window,
        InspectParams::new(window_id(&ui_runtime)),
    );
    assert!(
        parked.try_take().is_none(),
        "the read waits for a scene, it does not answer from the last one"
    );

    frame(&ui_runtime, &mut ScriptedSink::always_presents());
    let reading = parked
        .try_take()
        .expect("the window showed a scene")
        .expect("the layers are read");
    assert!(
        reading.nodes.len() > 1,
        "a counter paints more than a root layer"
    );
    for node in &reading.nodes {
        assert_eq!(link_of(&node).prefix(), 'l', "{}", node.id);
    }

    frame(&ui_runtime, &mut ScriptedSink::always_presents());
    assert!(
        ui_runtime
            .presentations
            .get(ui_runtime.presentation_id())
            .expect("the primary presentation is open")
            .agent_layer_reads
            .borrow()
            .is_empty(),
        "a scene answers every read parked for it, and later ones keep no copy"
    );
}

#[test]
fn a_window_parks_a_bounded_number_of_layer_reads() {
    let (ui_runtime, window) = shown();
    let mut parked: Vec<_> = (0..16)
        .map(|_| {
            park_layers(
                &ui_runtime,
                &window,
                InspectParams::new(window_id(&ui_runtime)),
            )
        })
        .collect();
    let mut refused = park_layers(
        &ui_runtime,
        &window,
        InspectParams::new(window_id(&ui_runtime)),
    );
    let error = refused
        .try_take()
        .expect("a full list answers at once")
        .expect_err("busy");
    assert_eq!(error.code, ErrorCode::Busy);
    assert_eq!(error.retry, Retry::Soon);
    assert!(
        error.message.starts_with("the tree is busy")
            && error
                .message
                .contains("the window parks as many layer reads as it admits"),
        "the tree is busy, not another busy, and why: {}",
        error.message
    );

    frame(&ui_runtime, &mut ScriptedSink::always_presents());
    for read in &mut parked {
        assert!(read.try_take().expect("answered by the scene").is_ok());
    }
}

/// A covered window shows no scene, so a client that gives up on one read and asks again would
/// fill the list for everyone.
#[test]
fn a_layer_read_nobody_waits_for_takes_no_place() {
    let (ui_runtime, window) = shown();
    let layers = || {
        park_layers(
            &ui_runtime,
            &window,
            InspectParams::new(window_id(&ui_runtime)),
        )
    };
    for _ in 0..16 {
        drop(layers());
    }
    let mut awaited = layers();
    assert!(awaited.try_take().is_none(), "it waits for a scene");
    let parked = &ui_runtime.presentations.primary().agent_layer_reads;
    assert_eq!(parked.borrow().len(), 1);

    frame(&ui_runtime, &mut ScriptedSink::always_presents());
    assert!(awaited.try_take().expect("answered by the scene").is_ok());
}

/// The layers are described for a reader, which costs a walk of the scene for each.
#[test]
fn a_scene_is_not_read_for_a_reader_that_is_gone() {
    use crate::sink::SubmitVerdict;

    let (ui_runtime, window) = shown();
    drop(park_layers(
        &ui_runtime,
        &window,
        InspectParams::new(window_id(&ui_runtime)),
    ));
    let mut queues = ScriptedSink::new(|_, _| SubmitVerdict::Queued);
    frame(&ui_runtime, &mut queues);
    let presentation = ui_runtime.presentations.primary();
    let staged: usize = presentation
        .pending_frames
        .borrow()
        .iter()
        .map(PendingFrame::staged_layer_reads)
        .sum();
    assert_eq!((queues.epochs.len(), staged), (1, 0));
}

#[test]
fn a_layer_read_names_a_layer_before_it_waits() {
    let (ui_runtime, window) = shown();
    let mut params = InspectParams::new(window_id(&ui_runtime));
    params.root = Some("r1".parse().expect("a render object's name"));
    let error = park_layers(&ui_runtime, &window, params)
        .try_take()
        .expect("a bad root answers at once")
        .expect_err("not a layer");
    assert_eq!(error.code, ErrorCode::InvalidArgument);
}

#[test]
fn a_layer_read_whose_window_closes_before_its_scene_is_gone() {
    let mut ui_runtime = UiRuntime::for_test();
    let second = ui_runtime.install_second_presentation_for_test();
    let window = ui_runtime
        .leased_window(second)
        .expect("the ui_runtime hosts the second presentation");
    let mut parked = park_layers(&ui_runtime, &window, InspectParams::new(window.id()));
    assert!(parked.try_take().is_none());

    assert!(ui_runtime.close_presentation_entered(second));
    let error = parked
        .try_take()
        .expect("closing answers it")
        .expect_err("the window is gone");
    assert_window_gone(&error, window.id());
}

/// A scene the sink could not show is not what the window shows: a layer read waits for the
/// retry that does.
#[test]
fn a_layer_read_waits_for_a_scene_that_is_shown_not_one_the_surface_withheld() {
    use crate::sink::SubmitVerdict;

    let (ui_runtime, window) = shown();
    let mut parked = park_layers(
        &ui_runtime,
        &window,
        InspectParams::new(window_id(&ui_runtime)),
    );
    let presentation = ui_runtime
        .presentations
        .get(ui_runtime.presentation_id())
        .expect("the primary presentation is open");

    let mut withheld = ScriptedSink::new(|_, _| SubmitVerdict::NotShown);
    frame(&ui_runtime, &mut withheld);
    assert_eq!(withheld.submit_calls, 1, "a scene was built and withheld");
    assert!(
        parked.try_take().is_none(),
        "the window never showed that scene"
    );
    assert_eq!(
        presentation.agent_layer_reads.borrow().len(),
        1,
        "the read is parked again for the next scene"
    );
    assert!(presentation.pending_frames.borrow().is_empty());

    frame(&ui_runtime, &mut ScriptedSink::always_presents());
    parked
        .try_take()
        .expect("the retry showed a scene")
        .expect("the layers are read");
}

/// A layer read staged with a frame its host dropped, behind which a newer frame was queued
/// without it, asks for a scene of its own.
///
/// Fails when the skip parks the read and asks for nothing: the newer frame, already submitted,
/// never answers it.
#[test]
fn a_layer_read_of_a_skipped_frame_asks_for_another_scene() {
    use crate::sink::{FrameSettlement, Settled, SubmitVerdict};

    let (mut ui_runtime, window) = shown();
    let mut parked = park_layers(
        &ui_runtime,
        &window,
        InspectParams::new(window_id(&ui_runtime)),
    );
    let mut sink = ScriptedSink::new(|_, _| SubmitVerdict::Queued);
    frame(&ui_runtime, &mut sink);
    ui_runtime.mark_primary_needs_full_repaint();
    frame(&ui_runtime, &mut sink);
    let [first, second] = sink.epochs[..] else {
        panic!("two frames were queued, got {:?}", sink.epochs);
    };
    let address = flui_foundation::PresentationAddress {
        ui_runtime_id: ui_runtime.id(),
        presentation_id: ui_runtime.presentation_id(),
    };
    for (epoch, verdict) in [
        (first, SubmitVerdict::Skipped),
        (second, SubmitVerdict::Presented),
    ] {
        assert_eq!(
            ui_runtime.settle_frame(FrameSettlement::new(address, epoch, verdict)),
            Settled::Applied
        );
    }
    assert!(parked.try_take().is_none(), "the newer frame never held it");
    assert!(
        ui_runtime.has_pending_work(),
        "a scene for the read is owed"
    );

    frame(&ui_runtime, &mut ScriptedSink::always_presents());
    parked
        .try_take()
        .expect("the next scene answers it")
        .expect("the layers are read");
}

/// A reply is delivered to a receiver whose drop or trace is user code: one that panics must not
/// take the replies behind it with it.
#[test]
fn every_reply_is_attempted_and_the_first_panic_is_returned() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use super::super::agent_inspect::deliver_each;

    let mut seen = Vec::new();
    let panicked = deliver_each(vec![1, 2, 3], |item| {
        seen.push(item);
        assert_ne!(item, 1, "the first receiver panics");
        assert_ne!(item, 2, "and so does the second");
    })
    .into_payload()
    .expect("a panic was returned");
    assert_eq!(seen, [1, 2, 3], "every reply was attempted");
    let message = catch_unwind(AssertUnwindSafe(|| std::panic::resume_unwind(panicked)))
        .expect_err("it resumes");
    let message = message
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| message.downcast_ref::<&str>().map(ToString::to_string))
        .unwrap_or_default();
    assert!(message.contains("the first receiver panics"), "{message}");
}

/// A tracing subscriber, scoped to the current thread, that panics on the events whose fields
/// mention one of `needles`.
struct PanicsOnEvent(&'static [&'static str]);

impl tracing::Subscriber for PanicsOnEvent {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn max_level_hint(&self) -> Option<tracing::level_filters::LevelFilter> {
        Some(tracing::level_filters::LevelFilter::TRACE)
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        struct Mentions<'a>(&'a [&'static str], Option<&'static str>);
        impl tracing::field::Visit for Mentions<'_> {
            fn record_debug(&mut self, _: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                let text = format!("{value:?}");
                self.1 = self
                    .1
                    .or_else(|| self.0.iter().copied().find(|needle| text.contains(needle)));
            }
        }
        let mut mentions = Mentions(self.0, None);
        event.record(&mut mentions);
        if let Some(needle) = mentions.1 {
            panic!("a subscriber that cannot take this trace: {needle}");
        }
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// Runs `run` with [`PanicsOnEvent`] as this thread's subscriber. A second dispatcher is held
/// meanwhile: with only one in the process, tracing registers a callsite that another test thread
/// reaches first against that thread's (empty) default, and this subscriber would never see it.
fn with_panicking_subscriber<R>(needles: &'static [&'static str], run: impl FnOnce() -> R) -> R {
    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    tracing::subscriber::with_default(PanicsOnEvent(needles), || {
        tracing::callsite::rebuild_interest_cache();
        run()
    })
}

/// Closing a window answers every job parked on it: a reply that panics (here, a dropped
/// receiver whose trace a subscriber refuses) must not leave the layer read behind it unanswered.
#[test]
fn a_reply_that_panics_while_a_window_closes_does_not_strand_its_layer_read() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use flui_protocol::{locator::Locator, wait::Condition, wait::WaitParams};

    let mut ui_runtime = UiRuntime::for_test();
    let second = ui_runtime.install_second_presentation_for_test();
    let window = ui_runtime
        .leased_window(second)
        .expect("the ui_runtime hosts the second presentation");
    let second_window = WindowId::from_u64(second.as_u64()).expect("a generation");
    // A wait nobody listens to any more: answering it traces, and the trace panics.
    drop(
        window
            .call::<method::WaitUntil>(WaitParams::new(
                second_window,
                Condition::Appears(Locator::named("never")),
            ))
            .expect("the inbox has room"),
    );
    let _report = ui_runtime.drain_commands();
    let mut parked = park_layers(&ui_runtime, &window, InspectParams::new(second_window));
    assert!(parked.try_take().is_none());

    let closed = with_panicking_subscriber(&["nobody waits for"], || {
        catch_unwind(AssertUnwindSafe(|| {
            ui_runtime.close_presentation_entered(second)
        }))
    });
    assert!(closed.is_err(), "the trace's panic continues");
    let error = parked
        .try_take()
        .expect("closing answers the layer read whatever an earlier reply did")
        .expect_err("the window is gone");
    assert_window_gone(&error, second_window);
}

/// A panic after the sink showed a scene (here, the trace that follows the commit) must not strand
/// the layer reads staged for it: they are answered before anything else that can panic.
#[test]
fn a_panic_after_the_scene_is_shown_does_not_strand_its_layer_read() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    let (ui_runtime, window) = shown();
    let mut parked = park_layers(
        &ui_runtime,
        &window,
        InspectParams::new(window_id(&ui_runtime)),
    );

    let unwound = with_panicking_subscriber(&["tree_revision_committed"], || {
        catch_unwind(AssertUnwindSafe(|| {
            frame(&ui_runtime, &mut ScriptedSink::always_presents());
        }))
    });
    assert!(unwound.is_err(), "the trace's panic continues");
    parked
        .try_take()
        .expect("the scene was shown, so the read is answered")
        .expect("the layers are read");
}

/// A sink that panics on submit takes the scene with it: the reads that were staged for it are
/// parked again for the next scene, not left staged or dropped.
#[test]
fn a_sink_that_panics_on_submit_leaves_the_layer_reads_parked_for_the_next_scene() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    let (ui_runtime, window) = shown();
    let mut parked = park_layers(
        &ui_runtime,
        &window,
        InspectParams::new(window_id(&ui_runtime)),
    );

    let mut panicking = ScriptedSink::new(|_, _| panic!("a sink that cannot submit"));
    let unwound = catch_unwind(AssertUnwindSafe(|| frame(&ui_runtime, &mut panicking)));
    assert!(unwound.is_err(), "the sink's panic continues");

    let presentation = ui_runtime
        .presentations
        .get(ui_runtime.presentation_id())
        .expect("the primary presentation is open");
    assert!(parked.try_take().is_none(), "no scene was shown");
    assert_eq!(presentation.agent_layer_reads.borrow().len(), 1);
    assert!(presentation.pending_frames.borrow().is_empty());
}

/// Two things go wrong after a scene is shown: a layer read's receiver is gone and tracing its
/// reply panics, and then the commit's trace panics too. The first failure is the one that
/// resumes; the second does not replace it.
#[test]
fn the_first_panic_after_a_shown_scene_is_the_one_that_resumes() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use crate::sink::SubmitVerdict;

    let (ui_runtime, window) = shown();
    // Its asker leaves while the frame is on its way: answering it traces, and the trace panics.
    let mut asked = Some(park_layers(
        &ui_runtime,
        &window,
        InspectParams::new(window_id(&ui_runtime)),
    ));
    let mut sink = ScriptedSink::new(move |_, _| {
        drop(asked.take());
        SubmitVerdict::Presented
    });

    let unwound =
        with_panicking_subscriber(&["nobody waits for", "tree_revision_committed"], || {
            catch_unwind(AssertUnwindSafe(|| {
                frame(&ui_runtime, &mut sink);
            }))
        })
        .expect_err("the traces' panics continue");
    let message = unwound
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| unwound.downcast_ref::<&str>().map(ToString::to_string))
        .unwrap_or_default();
    assert!(
        message.contains("nobody waits for"),
        "the reply's panic came first and is the one resumed: {message}"
    );
}

#[test]
fn an_unbounded_or_invalid_number_is_a_typed_value_that_survives_json() {
    use crate::ui_runtime::agent_inspect::value_to_wire;
    use flui_foundation::geometry::Size;
    use flui_foundation::inspect::OwnedValue;
    use flui_protocol::{inspect::InspectValue, inspect::NonFinite};

    let wire = |value: OwnedValue| {
        let wire = value_to_wire(&value);
        let json = serde_json::to_string(&wire).expect("the value serializes");
        let back: InspectValue = serde_json::from_str(&json).expect("the value deserializes");
        assert_eq!(back, wire, "{json}");
        (wire, json)
    };

    let (infinite, json) = wire(OwnedValue::Float(f64::INFINITY));
    assert_eq!(infinite, InspectValue::NonFinite(NonFinite::PosInf));
    assert_eq!(json, r#"{"type":"non_finite","value":"pos_inf"}"#);
    assert_eq!(
        wire(OwnedValue::Float(f64::NEG_INFINITY)).0,
        InspectValue::NonFinite(NonFinite::NegInf)
    );
    assert_eq!(
        wire(OwnedValue::Float(f64::NAN)).0,
        InspectValue::NonFinite(NonFinite::NaN)
    );
    assert_eq!(wire(OwnedValue::Float(1.5)).0, InspectValue::Float(1.5));

    // A composite with a component JSON cannot write is its text, never `null` or a gap.
    let (size, json) = wire(OwnedValue::Size(Size::new(f64::INFINITY, 4.0)));
    assert!(
        matches!(&size, InspectValue::Debug(text) if text.contains("inf")),
        "{json}"
    );
    assert!(!json.contains("null"), "{json}");
    let (finite, _) = wire(OwnedValue::Size(Size::new(3.0, 4.0)));
    assert!(matches!(finite, InspectValue::Size { .. }));
}

/// A tracing subscriber, scoped to the current thread, that panics when a span named `name`
/// exits.
struct PanicsOnSpanExit(&'static str);

impl tracing::Subscriber for PanicsOnSpanExit {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn max_level_hint(&self) -> Option<tracing::level_filters::LevelFilter> {
        Some(tracing::level_filters::LevelFilter::TRACE)
    }
    fn new_span(&self, attributes: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(if attributes.metadata().name() == self.0 {
            2
        } else {
            1
        })
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, _: &tracing::Event<'_>) {}
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, id: &tracing::span::Id) {
        assert!(
            id.into_u64() != 2,
            "a subscriber that cannot close {}",
            self.0
        );
    }
}

/// The sink showed the scene and only the subscriber failed as the `submit` span closed: the
/// verdict stands, so the staged layer reads are answered and the scene is committed before the
/// subscriber's panic resumes.
///
/// Fails when the span's teardown replaces the sink's verdict with its panic.
#[test]
fn a_subscriber_that_panics_as_the_submit_span_closes_does_not_lose_the_verdict() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    let (ui_runtime, window) = shown();
    let mut parked = park_layers(
        &ui_runtime,
        &window,
        InspectParams::new(window_id(&ui_runtime)),
    );

    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let unwound = tracing::subscriber::with_default(PanicsOnSpanExit("submit"), || {
        tracing::callsite::rebuild_interest_cache();
        catch_unwind(AssertUnwindSafe(|| {
            frame(&ui_runtime, &mut ScriptedSink::always_presents());
        }))
    });
    assert!(unwound.is_err(), "the subscriber's panic continues");
    parked
        .try_take()
        .expect("the scene was shown, so the read is answered")
        .expect("the layers are read");
}

/// A lease's end answers `gone` a layer read of it staged with a frame whose settlement has not
/// arrived, and the frame keeps no read of it.
///
/// Fails if the end answers only the reads parked for the next scene, so a staged one waits for
/// the settlement and is answered with the scene's layers after its lease ended.
#[test]
fn a_lease_end_answers_a_layer_read_staged_in_a_pending_frame_gone() {
    use crate::sink::SubmitVerdict;
    use crate::ui_runtime::PendingFrame;

    let (ui_runtime, window) = shown();
    let mut parked = park_layers(
        &ui_runtime,
        &window,
        InspectParams::new(window_id(&ui_runtime)),
    );
    frame(
        &ui_runtime,
        &mut ScriptedSink::new(|_, _| SubmitVerdict::Queued),
    );
    let presentation = ui_runtime
        .presentations
        .get(ui_runtime.presentation_id())
        .expect("the primary presentation is open");
    let staged = || {
        presentation
            .pending_frames
            .borrow()
            .iter()
            .map(PendingFrame::staged_layer_reads)
            .sum::<usize>()
    };
    assert!(parked.try_take().is_none(), "the scene is not settled yet");
    assert!(
        presentation.agent_layer_reads.borrow().is_empty(),
        "the read left the parking list"
    );
    assert_eq!(staged(), 1, "the read is staged with the queued frame");

    let (lease, _window) = window.into_parts();
    lease.end();
    let _report = ui_runtime.drain_commands();
    let error = parked
        .try_take()
        .expect("the lease's end answers it")
        .expect_err("its lease ended");
    assert_eq!(error.code, ErrorCode::Gone, "{error:?}");
    assert_eq!(staged(), 0, "the pending frame keeps no read of the lease");
}
