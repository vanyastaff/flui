//! Cross-thread signal writes are routed by the slot's graph (ADR-0074 §5.8,
//! ADR-0085 §1): each presentation's `BuildOwner` has its own `Reactive`
//! graph, and a `UiCommand::SignalWrite` runs against the one that minted its
//! target, whichever presentation of the UI runtime that is. A write whose graph no
//! presentation of this UI runtime owns is dropped and counted as stale.

use std::sync::atomic::AtomicU32;
use std::sync::mpsc;
use std::{panic::AssertUnwindSafe, panic::catch_unwind};

use flui_view::{Reactive, Signal, SignalError};

use super::*;

type Builds = Arc<AtomicU32>;

fn builds() -> Builds {
    Arc::new(AtomicU32::new(0))
}

fn count(builds: &Builds) -> u32 {
    builds.load(Ordering::Relaxed)
}

/// Reads one `Signal<u32>` in `build` and counts its builds.
#[derive(Clone)]
struct Reader {
    sig: Signal<u32>,
    builds: Builds,
}

impl flui_view::View for Reader {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

impl StatelessView for Reader {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.builds.fetch_add(1, Ordering::Relaxed);
        SizedBox::square(self.sig.get(ctx) as f64)
    }
}

fn graph_of(ui_runtime: &UiRuntime, id: PresentationId) -> Reactive {
    ui_runtime
        .presentation_widgets_for_test(id)
        .with_build_owner(|owner| owner.signal_graph().clone())
}

fn writer_of(ui_runtime: &UiRuntime, id: PresentationId) -> flui_view::WriterSource {
    ui_runtime
        .presentation_widgets_for_test(id)
        .with_build_owner(flui_view::__runtime::BuildOwner::writer_source)
}

pub(crate) fn a_write_to_a_secondary_presentations_signal_rebuilds_its_reader() {
    let mut ui_runtime = UiRuntime::for_test();
    let a = ui_runtime.presentation_id();
    let b = ui_runtime.install_second_presentation_for_test();
    let graph_a = graph_of(&ui_runtime, a);
    let graph_b = graph_of(&ui_runtime, b);
    let sig_a = graph_a.signal(1u32);
    let sig_b = graph_b.signal(1u32);
    let (builds_a, builds_b) = (builds(), builds());
    ui_runtime
        .attach_root_widget_to_for_test(
            a,
            &Reader {
                sig: sig_a,
                builds: Arc::clone(&builds_a),
            },
        )
        .expect("primary root attaches");
    ui_runtime
        .attach_root_widget_to_for_test(
            b,
            &Reader {
                sig: sig_b,
                builds: Arc::clone(&builds_b),
            },
        )
        .expect("secondary root attaches");
    let mut backend = ScriptedSink::always_presents();
    ui_runtime.render_frame(&mut backend);
    assert_eq!((count(&builds_a), count(&builds_b)), (1, 1));

    let (tx, rx) = mpsc::channel::<Result<(), SignalError>>();
    ui_runtime
        .command_sender()
        .send_signal_write(sig_b.detach(), move |s, r| {
            tx.send(s.set(r, 7)).expect("test receiver alive");
        })
        .expect("send");
    let report = ui_runtime.drain_commands();

    assert_eq!(
        report,
        DrainReport {
            invoked: 1,
            dropped_stale: 0
        }
    );
    assert_eq!(
        rx.try_recv().expect("the write ran"),
        Ok(()),
        "the write must run against the graph that minted its slot"
    );
    assert_eq!(sig_b.peek(&graph_b, |v| *v), Ok(7));

    ui_runtime.render_frame(&mut backend);
    assert_eq!(
        (count(&builds_a), count(&builds_b)),
        (1, 2),
        "the secondary's reader rebuilds; the primary is untouched"
    );
}

/// The command's `EventContext` is opened by the minting presentation's writer
/// source: it writes that graph, and it refuses a sibling presentation's
/// handle as foreign rather than writing it in passing.
pub(crate) fn cross_thread_signal_write_opens_the_owner_writer_source() {
    let mut ui_runtime = UiRuntime::for_test();
    let a = ui_runtime.presentation_id();
    let b = ui_runtime.install_second_presentation_for_test();
    let graph_a = graph_of(&ui_runtime, a);
    let graph_b = graph_of(&ui_runtime, b);
    let sig_a = graph_a.signal(1u32);
    let sig_b = graph_b.signal(1u32);
    let sibling = sig_a.detach();

    let (tx, rx) = mpsc::channel();
    ui_runtime
        .command_sender()
        .send_signal_write(sig_b.detach(), move |own, ctx| {
            let opened_on = flui_foundation::read_scope::ReadGraph::graph_id(ctx);
            let own_write = own.set(ctx, 7);
            let sibling_write = sibling.attach().set(ctx, 7);
            tx.send((opened_on, own_write, sibling_write))
                .expect("test receiver alive");
        })
        .expect("send");
    let report = ui_runtime.drain_commands();
    assert_eq!(report.invoked, 1);

    let (opened_on, own_write, sibling_write) = rx.try_recv().expect("the write ran");
    assert_eq!(
        opened_on,
        graph_b.id(),
        "opened on the minting presentation"
    );
    assert_eq!(own_write, Ok(()));
    assert!(
        matches!(sibling_write, Err(SignalError::ForeignGraph { .. })),
        "a sibling presentation's handle is foreign to this source, got {sibling_write:?}"
    );
    assert_eq!(sig_b.peek(&graph_b, |v| *v), Ok(7));
    assert_eq!(sig_a.peek(&graph_a, |v| *v), Ok(1));
}

/// A command whose write panics inside its `EventContext` keeps its envelope out
/// of the unwind, then destroys it once under containment (ADR-0281 §3). The
/// write before the panic stays applied, the command's panic is the one
/// resumed, and the next command writes normally and disposes its own
/// envelope.
pub(crate) fn a_panicking_signal_write_destroys_its_envelope() {
    struct Counted(Arc<AtomicUsize>);
    impl Drop for Counted {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    let ui_runtime = UiRuntime::for_test();
    let graph = graph_of(&ui_runtime, ui_runtime.presentation_id());
    let signal = graph.signal(1u32);
    let sender = ui_runtime.command_sender();
    let panicking_drops = Arc::new(AtomicUsize::new(0));
    let capture = Counted(Arc::clone(&panicking_drops));
    sender
        .send_signal_write(signal.detach(), move |signal, ctx| {
            let _ = &capture;
            signal.set(ctx, 7).expect("the owner's graph");
            panic!("signal write command probe");
        })
        .expect("send");

    let outcome = catch_unwind(AssertUnwindSafe(|| ui_runtime.drain_commands()));

    let payload = outcome.expect_err("the command panic resumes");
    assert_eq!(
        payload.downcast_ref::<&str>(),
        Some(&"signal write command probe")
    );
    assert_eq!(
        panicking_drops.load(Ordering::Relaxed),
        1,
        "the panicking envelope's captures are destroyed once"
    );
    assert_eq!(signal.peek(&graph, |value| *value), Ok(7));

    let next_drops = Arc::new(AtomicUsize::new(0));
    let next_capture = Counted(Arc::clone(&next_drops));
    sender
        .send_signal_write(signal.detach(), move |signal, ctx| {
            let _ = &next_capture;
            signal.set(ctx, 9).expect("the owner's graph");
        })
        .expect("send after the panic");
    assert_eq!(
        ui_runtime.drain_commands(),
        DrainReport {
            invoked: 1,
            dropped_stale: 0
        }
    );
    assert_eq!(signal.peek(&graph, |value| *value), Ok(9));
    assert_eq!(
        next_drops.load(Ordering::Relaxed),
        1,
        "a completed envelope is disposed once"
    );
}

pub(crate) fn stale_signal_command_disposal_panic_rearms_its_fifo_tail() {
    struct DropBomb;

    impl Drop for DropBomb {
        fn drop(&mut self) {
            panic!("stale command capture destructor probe");
        }
    }

    let (wake, wake_count) = counting_wake();
    let mut ui_runtime = new_runtime(wake).expect("runtime");
    let closed = ui_runtime.install_second_presentation_for_test();
    let stale = graph_of(&ui_runtime, closed).signal(1u32);
    assert!(ui_runtime.close_presentation_entered(closed));
    let live_graph = graph_of(&ui_runtime, ui_runtime.presentation_id());
    let tail = live_graph.signal(0u32);
    let ran = Arc::new(AtomicBool::new(false));
    let ran_in_callback = Arc::clone(&ran);
    let capture = DropBomb;
    let sender = ui_runtime.command_sender();
    sender
        .send_signal_write(stale.detach(), move |_signal, _graph| {
            let _capture_stays_owned_by_the_command = &capture;
            ran_in_callback.store(true, Ordering::Relaxed);
        })
        .expect("stale command enqueues");
    sender
        .send_signal_write(tail.detach(), move |tail, graph| {
            tail.set(graph, 9).expect("tail signal remains live");
        })
        .expect("tail command enqueues");
    let wakes_after_sends = wake_count.load(Ordering::Relaxed);

    let outcome = catch_unwind(AssertUnwindSafe(|| ui_runtime.drain_commands()));

    let payload = outcome.expect_err("the capture destructor panic must propagate");
    assert_eq!(
        payload.downcast_ref::<&str>(),
        Some(&"stale command capture destructor probe")
    );
    assert!(
        !ran.load(Ordering::Relaxed),
        "the stale callback must not run"
    );
    assert_eq!(
        tail.peek(&live_graph, |value| *value),
        Ok(0),
        "the panic leaves the FIFO tail queued"
    );
    assert_eq!(
        wake_count.load(Ordering::Relaxed),
        wakes_after_sends + 1,
        "discarding the stale command must rearm its FIFO tail"
    );

    assert!(ui_runtime.drain_owner_inbox());
    assert_eq!(tail.peek(&live_graph, |value| *value), Ok(9));
}

pub(crate) fn stale_signal_command_disposal_panic_rearms_a_queued_owner_job() {
    struct DropBomb;

    impl Drop for DropBomb {
        fn drop(&mut self) {
            panic!("stale command capture destructor probe");
        }
    }

    let (wake, wake_count) = counting_wake();
    let mut ui_runtime = new_runtime(wake).expect("runtime");
    let closed = ui_runtime.install_second_presentation_for_test();
    let stale = graph_of(&ui_runtime, closed).signal(1u32);
    assert!(ui_runtime.close_presentation_entered(closed));
    let capture = DropBomb;
    ui_runtime
        .command_sender()
        .send_signal_write(stale.detach(), move |_signal, _graph| {
            let _capture_stays_owned_by_the_command = &capture;
        })
        .expect("stale command enqueues");
    // A provider's answer, queued behind the command and nothing else.
    let (completion, resolver) = ui_runtime.owner_jobs.completions().pending::<u32>();
    let settled = std::rc::Rc::new(std::cell::Cell::new(None));
    let sink = std::rc::Rc::clone(&settled);
    completion.on_complete(move |outcome| sink.set(Some(outcome)));
    resolver.resolve(5).expect("owner live");
    let wakes_after_answer = wake_count.load(Ordering::Relaxed);

    let outcome = catch_unwind(AssertUnwindSafe(|| ui_runtime.drain_commands()));

    outcome.expect_err("the capture destructor panic must propagate");
    assert_eq!(settled.get(), None, "the answer is still queued");
    assert_eq!(
        wake_count.load(Ordering::Relaxed),
        wakes_after_answer + 1,
        "the panic must leave the queued answer a later owner turn"
    );
    let _ = ui_runtime.drain_owner_inbox();
    assert_eq!(settled.get(), Some(Ok(5)));
}

pub(crate) fn a_failed_signal_write_rearm_retries_at_the_next_owner_boundary() {
    let panic_on_wake = Arc::new(AtomicBool::new(false));
    let panic_on_wake_in_callback = Arc::clone(&panic_on_wake);
    let wake_count = Arc::new(AtomicUsize::new(0));
    let wake_count_in_callback = Arc::clone(&wake_count);
    let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        wake_count_in_callback.fetch_add(1, Ordering::Relaxed);
        assert!(
            !panic_on_wake_in_callback.swap(false, Ordering::Relaxed),
            "command wake probe"
        );
    });
    let ui_runtime = new_runtime(wake).expect("runtime");
    let graph = graph_of(&ui_runtime, ui_runtime.presentation_id());
    let signal = graph.signal(1u32);
    let tail = graph.signal(0u32);
    let sender = ui_runtime.command_sender();
    sender
        .send_signal_write(signal.detach(), move |signal, graph| {
            let _ = signal.update(graph, |value| {
                *value = 7;
                panic!("command updater probe");
            });
        })
        .expect("send while wake is healthy");
    sender
        .send_signal_write(tail.detach(), move |tail, graph| {
            tail.set(graph, 9).expect("tail signal remains live");
        })
        .expect("tail send while wake is healthy");
    let wakes_after_sends = wake_count.load(Ordering::Relaxed);
    panic_on_wake.store(true, Ordering::Relaxed);

    let outcome = catch_unwind(AssertUnwindSafe(|| ui_runtime.drain_commands()));

    let payload = outcome.expect_err("the command panic must resume");
    assert_eq!(
        payload.downcast_ref::<&str>(),
        Some(&"command updater probe"),
        "the secondary wake panic must not replace the updater panic"
    );
    assert_eq!(signal.peek(&graph, |value| *value), Ok(7));
    assert_eq!(
        tail.peek(&graph, |value| *value),
        Ok(0),
        "the callback panic leaves the FIFO tail queued"
    );
    assert_eq!(
        wake_count.load(Ordering::Relaxed),
        wakes_after_sends + 1,
        "the first rearm attempt reaches the hook and fails"
    );

    assert!(
        ui_runtime.drain_owner_inbox(),
        "the next owner boundary must preserve the partial commit's redraw demand"
    );
    assert_eq!(
        tail.peek(&graph, |value| *value),
        Ok(9),
        "the next owner boundary drains the preserved FIFO tail"
    );
    assert_eq!(
        wake_count.load(Ordering::Relaxed),
        wakes_after_sends + 2,
        "the completed owner boundary must pay the failed wake debt"
    );

    let wakes_after_recovery = wake_count.load(Ordering::Relaxed);
    assert_eq!(ui_runtime.drain_commands(), DrainReport::default());
    assert_eq!(
        wake_count.load(Ordering::Relaxed),
        wakes_after_recovery,
        "a successful retry clears the debt instead of waking every boundary"
    );
}

pub(crate) fn an_older_overlapping_wake_cannot_clear_newer_failed_delivery_debt() {
    let first_started = Arc::new(std::sync::Barrier::new(2));
    let release_first = Arc::new(std::sync::Barrier::new(2));
    let wake_count = Arc::new(AtomicUsize::new(0));
    let first_started_in_wake = Arc::clone(&first_started);
    let release_first_in_wake = Arc::clone(&release_first);
    let wake_count_in_callback = Arc::clone(&wake_count);
    let wake: Arc<dyn Fn() + Send + Sync> =
        Arc::new(
            move || match wake_count_in_callback.fetch_add(1, Ordering::SeqCst) {
                0 => {
                    first_started_in_wake.wait();
                    release_first_in_wake.wait();
                }
                1 => panic!("newer wake probe"),
                _ => {}
            },
        );
    let ui_runtime = new_runtime(wake).expect("runtime");
    let first_sender = ui_runtime.command_sender();
    let second_sender = first_sender.clone();

    let first = std::thread::spawn(move || first_sender.request_redraw());
    first_started.wait();
    let second = std::thread::spawn(move || {
        catch_unwind(AssertUnwindSafe(|| second_sender.request_redraw()))
    });
    let second_outcome = second
        .join()
        .expect("second sender contains its wake panic");
    assert!(second_outcome.is_err(), "the newer wake must fail");
    release_first.wait();
    first.join().expect("older wake eventually succeeds");
    assert_eq!(wake_count.load(Ordering::SeqCst), 2);

    assert_eq!(ui_runtime.drain_commands(), DrainReport::default());
    assert_eq!(
        wake_count.load(Ordering::SeqCst),
        3,
        "the older success acknowledges only its own generation; the next owner boundary must \
         retry the newer failed generation"
    );
    assert!(
        ui_runtime.take_redraw_request(),
        "the overlapping requests retain their coalesced redraw demand"
    );

    assert_eq!(ui_runtime.drain_commands(), DrainReport::default());
    assert_eq!(
        wake_count.load(Ordering::SeqCst),
        3,
        "the successful retry clears the newer generation"
    );
}

/// Writes `target` (another presentation's signal) from its own `build` and
/// records the outcome.
#[derive(Clone)]
struct CrossWindowWriter {
    target: Signal<u32>,
    target_writer: flui_view::WriterSource,
    outcome: std::rc::Rc<std::cell::RefCell<Vec<Result<(), SignalError>>>>,
}

impl flui_view::View for CrossWindowWriter {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

impl StatelessView for CrossWindowWriter {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.outcome
            .borrow_mut()
            .push(self.target_writer.write(|ctx| self.target.set(ctx, 9)));
        SizedBox::square(1.0)
    }
}

pub(crate) fn a_signal_of_one_window_is_not_writable_while_another_window_builds() {
    let mut ui_runtime = UiRuntime::for_test();
    let a = ui_runtime.presentation_id();
    let b = ui_runtime.install_second_presentation_for_test();
    let graph_a = graph_of(&ui_runtime, a);
    let sig_a = graph_a.signal(1u32);
    let outcome = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    ui_runtime
        .attach_root_widget_to_for_test(
            b,
            &CrossWindowWriter {
                target: sig_a,
                target_writer: writer_of(&ui_runtime, a),
                outcome: std::rc::Rc::clone(&outcome),
            },
        )
        .expect("secondary root attaches");
    let mut backend = ScriptedSink::always_presents();
    ui_runtime.render_frame(&mut backend);

    let recorded = outcome.borrow().clone();
    assert!(
        matches!(
            recorded.as_slice(),
            [Err(SignalError::WrittenDuringBuild { .. })]
        ),
        "a write to A's graph during B's build must be refused, got {recorded:?}"
    );
    assert_eq!(
        sig_a.peek(&graph_a, |v| *v),
        Ok(1),
        "the refused write changed nothing"
    );
    assert_eq!(
        writer_of(&ui_runtime, a).write(|ctx| sig_a.set(ctx, 2)),
        Ok(()),
        "the refusal ends with the build"
    );
}

/// A model of two fields, written from a worker thread.
#[derive(Clone, PartialEq, flui_view::Observable)]
struct Pair {
    first: u32,
    second: u32,
}

/// Reads one field of a [`Pair`] model in `build` and counts its builds.
#[derive(Clone)]
struct FieldReader {
    field: flui_view::Field<Pair, u32>,
    builds: Builds,
}

impl flui_view::View for FieldReader {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }

    /// The same field and counter is the same view: a parent's rebuild does not build it.
    fn should_skip_rebuild(&self, prev: &Self) -> bool {
        self.field == prev.field && Arc::ptr_eq(&self.builds, &prev.builds)
    }
}

impl StatelessView for FieldReader {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.builds.fetch_add(1, Ordering::Relaxed);
        SizedBox::square(f64::from(self.field.get(ctx)))
    }
}

/// A write a worker sends to one field of a model runs on the owner thread and builds the
/// reader of that field, and not the reader of the other field of the same model (ADR-0549 §2).
pub(crate) fn a_field_written_from_a_worker_marks_that_field_alone() {
    let ui_runtime = UiRuntime::for_test();
    let id = ui_runtime.presentation_id();
    let graph = graph_of(&ui_runtime, id);
    let model = graph.model(Pair {
        first: 1,
        second: 1,
    });
    let (of_first, of_second) = (builds(), builds());
    let readers = flui_widgets::Row::new((
        FieldReader {
            field: model.field(Pair::FIELD_FIRST),
            builds: Arc::clone(&of_first),
        },
        FieldReader {
            field: model.field(Pair::FIELD_SECOND),
            builds: Arc::clone(&of_second),
        },
    ));
    ui_runtime
        .attach_root_widget_to_for_test(id, &readers)
        .expect("the root attaches");
    let mut backend = ScriptedSink::always_presents();
    ui_runtime.render_frame(&mut backend);
    assert_eq!((count(&of_first), count(&of_second)), (1, 1));

    let sender = ui_runtime.command_sender();
    let target = model.detach();
    let (tx, rx) = mpsc::channel::<Result<(), SignalError>>();
    std::thread::spawn(move || {
        sender
            .send_model_write(target, move |model, ctx| {
                tx.send(model.field(Pair::FIELD_FIRST).set(ctx, 7))
                    .expect("test receiver alive");
            })
            .expect("send");
    })
    .join()
    .expect("the worker sent its write");
    assert_eq!(ui_runtime.drain_commands().invoked, 1);
    assert_eq!(rx.try_recv().expect("the write ran"), Ok(()));
    assert_eq!(
        model.peek(&graph, |pair| (pair.first, pair.second)),
        Ok((7, 1))
    );

    ui_runtime.render_frame(&mut backend);
    assert_eq!(
        (count(&of_first), count(&of_second)),
        (2, 1),
        "the reader of the written field builds; the reader of the other does not"
    );
}
