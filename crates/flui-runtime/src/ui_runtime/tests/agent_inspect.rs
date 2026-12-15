//! An agent's reads of a window's trees (ADR-0238 §6, ADR-0242): the element, render and layer
//! trees as the typed snapshot they describe themselves with, a subtree by its handle or by a
//! reference that must name this window, and the limits.

use super::LeasedWindow;
use flui_foundation::PresentationId;
use flui_foundation::inspect::{Link, NodeRef};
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
#[cfg_attr(
    target_pointer_width = "64",
    expect(
        clippy::result_large_err,
        reason = "the protocol's error object is the answer under test"
    )
)]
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

#[cfg_attr(
    target_pointer_width = "64",
    expect(
        clippy::result_large_err,
        reason = "the protocol's error object is the answer under test"
    )
)]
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

#[cfg_attr(
    target_pointer_width = "64",
    expect(
        clippy::result_large_err,
        reason = "the protocol's error object is the answer under test"
    )
)]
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

fn nodes(node: &InspectNode) -> Vec<&InspectNode> {
    let mut all = vec![node];
    let mut next = 0;
    while next < all.len() {
        let children = all[next].children.iter().collect::<Vec<_>>();
        all.extend(children);
        next += 1;
    }
    all
}

#[test]
fn each_tree_answers_with_its_own_handles() {
    let (ui_runtime, window) = shown();
    for (target, prefix) in [(InspectTarget::Widgets, 'v'), (InspectTarget::Render, 'r')] {
        let reading = whole(&ui_runtime, &window, target)
            .unwrap_or_else(|error| panic!("{target:?}: {error}"));
        assert_eq!(reading.roots.len(), 1, "{target:?} has one root");
        let all = nodes(&reading.roots[0]);
        assert!(all.len() > 1, "{target:?}: a counter has more than a root");
        assert_eq!(
            usize::try_from(reading.count).expect("a count fits"),
            all.len(),
            "{target:?}: the count is the nodes reported"
        );
        assert!(!reading.truncated, "{target:?}: nothing was cut");
        for node in all {
            let link: Link = node
                .id
                .parse()
                .unwrap_or_else(|error| panic!("{target:?}: {error}"));
            assert_eq!(link.prefix(), prefix, "{target:?}: {}", node.id);
            assert!(!node.kind.is_empty(), "{target:?}: {} has a kind", node.id);
        }
    }
}

#[test]
fn a_subtree_is_read_by_its_handle_or_by_a_reference_to_this_window() {
    let (ui_runtime, window) = shown();
    let all = whole(&ui_runtime, &window, InspectTarget::Render).expect("the render tree");
    let child = &all.roots[0].children[0];

    let mut params = InspectParams::new(window_id(&ui_runtime));
    params.root = Some(child.id.clone());
    let sub = inspect(&ui_runtime, &window, InspectTarget::Render, params).expect("a subtree");
    assert_eq!(sub.roots[0].id, child.id);
    assert!(sub.count < all.count, "a subtree is a part of the tree");

    let link = child.id.parse::<Link>().expect("a handle");
    let reference = NodeRef::new(ui_runtime.presentation_id(), link);
    let mut params = InspectParams::new(window_id(&ui_runtime));
    params.root = Some(reference.to_string());
    let by_reference =
        inspect(&ui_runtime, &window, InspectTarget::Render, params).expect("by reference");
    assert_eq!(by_reference, sub, "the reference reads the same subtree");
}

#[test]
fn a_reference_to_another_window_is_unknown_and_never_read_here() {
    let (ui_runtime, window) = shown();
    let all = whole(&ui_runtime, &window, InspectTarget::Render).expect("the render tree");
    let link = all.roots[0].id.parse::<Link>().expect("a handle");

    let own = ui_runtime.presentation_id();
    let reused = PresentationId::new_gen(
        own.index(),
        own.generation()
            .next()
            .expect("a generation after the first"),
    );
    let elsewhere = PresentationId::new_gen(own.index() + 1, own.generation());
    for other in [reused, elsewhere] {
        let mut params = InspectParams::new(window_id(&ui_runtime));
        params.root = Some(NodeRef::new(other, link).to_string());
        let error = inspect(&ui_runtime, &window, InspectTarget::Render, params)
            .expect_err("a reference to another window");
        assert_eq!(error.code, ErrorCode::UnknownHandle, "{other:?}");
        let named = flui_protocol::tree::WindowId::from_u64(other.as_u64())
            .expect("a presentation id is non-zero")
            .to_string();
        assert_eq!(
            (error.kind, error.handle.as_deref()),
            (
                Some(flui_protocol::error::HandleKind::Window),
                Some(named.as_str())
            ),
            "the error names the window the reference names: {other:?}"
        );
        assert!(
            error.message.contains("another window"),
            "{other:?}: {}",
            error.message
        );
    }
}

#[test]
fn a_root_that_is_not_a_node_of_the_tree_asked_is_refused_or_gone() {
    let (ui_runtime, window) = shown();
    let render = whole(&ui_runtime, &window, InspectTarget::Render).expect("the render tree");

    for (root, target) in [
        (render.roots[0].id.as_str(), InspectTarget::Widgets),
        ("banana", InspectTarget::Widgets),
        ("p1/", InspectTarget::Render),
        ("", InspectTarget::Render),
    ] {
        let mut params = InspectParams::new(window_id(&ui_runtime));
        params.root = Some(root.to_owned());
        let error =
            inspect(&ui_runtime, &window, target, params).expect_err("not a handle of that tree");
        assert_eq!(error.code, ErrorCode::InvalidArgument, "`{root}`");
    }

    let mut params = InspectParams::new(window_id(&ui_runtime));
    params.root = Some("r999999".to_owned());
    let error = inspect(&ui_runtime, &window, InspectTarget::Render, params)
        .expect_err("no such render object");
    assert_eq!(error.code, ErrorCode::Gone);
    assert!(
        error.message.contains("r999999"),
        "the root that is gone is named: {}",
        error.message
    );
}

#[test]
fn the_limits_cut_the_tree_and_say_so() {
    let (ui_runtime, window) = shown();
    let mut params = InspectParams::new(window_id(&ui_runtime));
    params.max_nodes = Some(2);
    let cut = inspect(&ui_runtime, &window, InspectTarget::Widgets, params).expect("a cut read");
    assert_eq!(cut.count, 2);
    assert!(cut.truncated);
    assert!(
        nodes(&cut.roots[0])
            .iter()
            .any(|node| node.omitted_children > 0)
    );

    let mut params = InspectParams::new(window_id(&ui_runtime));
    params.max_depth = Some(0);
    let root_only =
        inspect(&ui_runtime, &window, InspectTarget::Render, params).expect("a root only");
    assert_eq!(root_only.count, 1);
    assert!(root_only.truncated);
    assert_eq!(root_only.roots[0].children, []);
}

#[test]
fn a_deeper_level_adds_fields() {
    let (ui_runtime, window) = shown();
    let fields = |level| {
        let mut params = InspectParams::new(window_id(&ui_runtime));
        params.level = level;
        let reading =
            inspect(&ui_runtime, &window, InspectTarget::Render, params).expect("the render tree");
        nodes(&reading.roots[0])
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

/// A runtime woken through `wake`, whose window shows a render object that panics when named
/// while the returned flag is set, and the agent's window onto it.
fn runtime_with_an_unnameable_render_object(
    wake: Arc<dyn Fn() + Send + Sync>,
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
    struct PanicsWhenNamedBox(Arc<AtomicBool>);
    impl flui_foundation::inspect::Inspect for PanicsWhenNamedBox {
        fn kind(&self) -> &'static str {
            assert!(
                !self.0.load(Ordering::SeqCst),
                "a render object that cannot be named"
            );
            "PanicsWhenNamedBox"
        }

        fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
    }
    impl RenderBox for PanicsWhenNamedBox {
        type Arity = Leaf;
        type ParentData = BoxParentData;
        fn perform_layout(
            &mut self,
            _ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
        ) -> flui_rendering::RenderResult<Size> {
            Ok(Size::new(10.0, 10.0))
        }
        fn paint(&self, _ctx: &mut PaintContext<'_, Leaf>) {}
    }

    #[derive(Clone)]
    struct PanicsWhenNamed(Arc<AtomicBool>);
    impl RenderView for PanicsWhenNamed {
        type Protocol = flui_rendering::protocol::BoxProtocol;
        type RenderObject = PanicsWhenNamedBox;
        fn create_render_object(
            &self,
            _ctx: &flui_view::RenderObjectContext<'_>,
        ) -> PanicsWhenNamedBox {
            PanicsWhenNamedBox(Arc::clone(&self.0))
        }
        fn update_render_object(
            &self,
            _ctx: &flui_view::RenderObjectContext<'_>,
            _render_object: &mut PanicsWhenNamedBox,
        ) -> flui_rendering::RenderUpdateImpact {
            flui_rendering::RenderUpdateImpact::NONE
        }
    }
    impl View for PanicsWhenNamed {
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
                    PanicsWhenNamed(Arc::clone(&panics)).into_view().boxed(),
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

    let (ui_runtime, window, panics) = runtime_with_an_unnameable_render_object(Arc::new(|| {}));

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
        let (ui_runtime, window, panics) = runtime_with_an_unnameable_render_object(wake);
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
            Some("a render object that cannot be named"),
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
    params.root = Some("r999999".to_owned());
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
    assert_eq!(reading.roots.len(), 1);
    let all = nodes(&reading.roots[0]);
    assert!(all.len() > 1, "a counter paints more than a root layer");
    for node in all {
        let link: Link = node.id.parse().expect("a layer handle");
        assert_eq!(link.prefix(), 'l', "{}", node.id);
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

#[test]
fn a_layer_read_names_a_layer_and_this_window_before_it_waits() {
    let (ui_runtime, window) = shown();
    let mut params = InspectParams::new(window_id(&ui_runtime));
    params.root = Some("r1".to_owned());
    let error = park_layers(&ui_runtime, &window, params)
        .try_take()
        .expect("a bad root answers at once")
        .expect_err("not a layer");
    assert_eq!(error.code, ErrorCode::InvalidArgument);

    let own = ui_runtime.presentation_id();
    let elsewhere = PresentationId::new_gen(own.index() + 1, own.generation());
    let link: Link = "l1@1".parse().expect("a layer handle");
    let mut params = InspectParams::new(window_id(&ui_runtime));
    params.root = Some(NodeRef::new(elsewhere, link).to_string());
    let error = park_layers(&ui_runtime, &window, params)
        .try_take()
        .expect("another window answers at once")
        .expect_err("another window");
    assert_eq!(error.code, ErrorCode::UnknownHandle);
    let named = flui_protocol::tree::WindowId::from_u64(elsewhere.as_u64())
        .expect("a presentation id is non-zero")
        .to_string();
    assert_eq!(
        (error.kind, error.handle.as_deref()),
        (
            Some(flui_protocol::error::HandleKind::Window),
            Some(named.as_str())
        )
    );
    assert!(
        error.message.contains("another window"),
        "{}",
        error.message
    );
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

    let (ui_runtime, window) = shown();
    // A read nobody waits for any more: answering it traces, and the trace panics.
    drop(park_layers(
        &ui_runtime,
        &window,
        InspectParams::new(window_id(&ui_runtime)),
    ));

    let unwound =
        with_panicking_subscriber(&["nobody waits for", "tree_revision_committed"], || {
            catch_unwind(AssertUnwindSafe(|| {
                frame(&ui_runtime, &mut ScriptedSink::always_presents());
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
