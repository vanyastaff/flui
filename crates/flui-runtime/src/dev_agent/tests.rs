//! The development-agent host's containment matrix: each hook method
//! panicking alone, a hook whose `Drop` panics too, a detach whose panic
//! payload panics on drop, a hook that does not serve, one hook's panic beside
//! one that keeps serving, and no semantics work while no hook serves or once
//! the hooks have let go of their windows. After every failure the UI runtime
//! still frames and later publishes do nothing.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_foundation::sync::CrossThreadMutex;
use flui_foundation::trail::Trail;

use super::*;
use crate::testing::ScriptedSink;

// The host stays on its loop's thread, so its drop (the detach) runs there.
static_assertions::assert_not_impl_any!(DevAgentHost: Send, Sync);

/// Which hook method panics.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum PanicIn {
    #[default]
    Nowhere,
    Attach,
    WindowOpened,
    CodeReloaded,
    Detach,
    /// `detach` panics with a payload whose own `Drop` panics.
    DetachWithPanickingPayload,
    /// `attach` returns, answering that the hook does not serve.
    Inert,
}

/// A panic payload whose `Drop` panics.
struct PanickingPayload;

impl Drop for PanickingPayload {
    fn drop(&mut self) {
        panic!("the panic payload's drop fails");
    }
}

#[derive(Default)]
struct Record {
    attaches: AtomicUsize,
    detaches: AtomicUsize,
    opened: AtomicUsize,
    reloads: AtomicUsize,
    drops: AtomicUsize,
    /// A window handed over, kept by a hook that does not panic.
    windows: CrossThreadMutex<Vec<AgentWindow>>,
}

impl Record {
    fn counts(&self) -> (usize, usize, usize, usize) {
        (
            self.attaches.load(Ordering::SeqCst),
            self.detaches.load(Ordering::SeqCst),
            self.opened.load(Ordering::SeqCst),
            self.drops.load(Ordering::SeqCst),
        )
    }
}

struct Hook {
    record: Arc<Record>,
    panic_in: PanicIn,
    panic_on_drop: bool,
}

impl DevAgentHook for Hook {
    fn attach(&mut self) -> bool {
        self.record.attaches.fetch_add(1, Ordering::SeqCst);
        assert!(self.panic_in != PanicIn::Attach, "hook attach fails");
        self.panic_in != PanicIn::Inert
    }

    fn detach(&mut self) {
        self.record.detaches.fetch_add(1, Ordering::SeqCst);
        self.record.windows.lock().clear();
        assert!(self.panic_in != PanicIn::Detach, "hook detach fails");
        if self.panic_in == PanicIn::DetachWithPanickingPayload {
            std::panic::panic_any(PanickingPayload);
        }
    }

    fn window_opened(&mut self, window: AgentWindow) {
        self.record.opened.fetch_add(1, Ordering::SeqCst);
        assert!(
            self.panic_in != PanicIn::WindowOpened,
            "hook window_opened fails"
        );
        self.record.windows.lock().push(window);
    }

    fn code_reloaded(&mut self, _outcome: &ReloadOutcome<'_>) {
        self.record.reloads.fetch_add(1, Ordering::SeqCst);
        assert!(
            self.panic_in != PanicIn::CodeReloaded,
            "hook code_reloaded fails"
        );
    }
}

/// The outcome a loop reports when a restart composed nothing.
fn no_application() -> ReloadOutcome<'static> {
    let one = flui_view::dev_reload::LayoutEpoch::try_new(1).expect("1 is not zero");
    let first = flui_view::dev_reload::Revision::try_new(1).expect("1 is not zero");
    ReloadOutcome::restart_failed(
        flui_view::dev_reload::CodeVersion::new(one, first),
        flui_view::dev_reload::RestartFailure::NoApplication,
    )
}

/// Each outcome reaches every hook in order; a hook that panics on one is dropped alone, never
/// told another, and the next hook is still told this one and the ones after.
fn a_hook_panicking_in_code_reloaded_is_dropped_alone() {
    let (failing, failed) = hook(PanicIn::CodeReloaded, false);
    let (serving, served) = hook(PanicIn::Nowhere, false);
    let mut host = DevAgentHost::attach(
        AgentWindowSource::dev_agent(),
        Trail::new(),
        [failing, serving],
    );
    host.code_reloaded(&no_application());
    assert_eq!(
        failed.counts(),
        (1, 0, 0, 1),
        "the panicking hook is dropped"
    );
    assert_eq!(failed.reloads.load(Ordering::SeqCst), 1);
    assert_eq!(
        served.reloads.load(Ordering::SeqCst),
        1,
        "the next one is told"
    );
    assert!(host.is_serving());
    host.code_reloaded(&no_application());
    assert_eq!(failed.reloads.load(Ordering::SeqCst), 1, "never told again");
    assert_eq!(served.reloads.load(Ordering::SeqCst), 2);
    drop(host);
    assert_eq!(served.counts(), (1, 1, 0, 1), "detached once, then dropped");
}

impl Drop for Hook {
    fn drop(&mut self) {
        self.record.drops.fetch_add(1, Ordering::SeqCst);
        assert!(!self.panic_on_drop, "hook drop fails");
    }
}

fn hook(panic_in: PanicIn, panic_on_drop: bool) -> (Box<dyn DevAgentHook>, Arc<Record>) {
    let record = Arc::new(Record::default());
    let hook = Box::new(Hook {
        record: Arc::clone(&record),
        panic_in,
        panic_on_drop,
    });
    (hook, record)
}

/// A host that attached one hook.
fn host(panic_in: PanicIn, panic_on_drop: bool) -> (DevAgentHost, Arc<Record>) {
    let (hook, record) = hook(panic_in, panic_on_drop);
    (
        DevAgentHost::attach(AgentWindowSource::dev_agent(), Trail::new(), [hook]),
        record,
    )
}

/// A UI runtime with a root mounted and one frame committed.
fn ui_runtime() -> (UiRuntime, ScriptedSink) {
    let ui_runtime = UiRuntime::for_test();
    ui_runtime
        .attach_root_widget_to_for_test(
            ui_runtime.presentation_id(),
            &flui_widgets::Text::new("root"),
        )
        .expect("the root attaches");
    let mut sink = ScriptedSink::always_presents();
    frame(&ui_runtime, &mut sink);
    (ui_runtime, sink)
}

fn frame(ui_runtime: &UiRuntime, sink: &mut ScriptedSink) {
    let now = flui_scheduler::Instant::now();
    let _presented = ui_runtime.drive_frame(now, || {}, || ui_runtime.render_frame(sink));
}

/// Frames once more and says whether the UI runtime collected semantics.
fn collects_semantics(ui_runtime: &UiRuntime, sink: &mut ScriptedSink) -> bool {
    ui_runtime.request_redraw();
    frame(ui_runtime, sink);
    ui_runtime
        .pipeline_for_test()
        .with(|pipeline| pipeline.semantics_owner().is_some())
}

fn a_hook_panicking_in_attach_is_dropped_and_nothing_is_vended() {
    let (ui_runtime, mut sink) = ui_runtime();
    let (mut host, record) = host(PanicIn::Attach, false);
    assert!(!host.is_serving(), "a panicking attach attaches nothing");
    host.publish(&ui_runtime, ui_runtime.presentation_id());
    assert_eq!(
        record.counts(),
        (1, 0, 0, 1),
        "dropped, never handed a window"
    );
    assert!(
        !collects_semantics(&ui_runtime, &mut sink),
        "no semantics work"
    );
    drop(host);
    assert_eq!(record.counts(), (1, 0, 0, 1), "and never detached");
}

fn a_hook_that_does_not_serve_is_dropped_and_costs_nothing() {
    let (ui_runtime, mut sink) = ui_runtime();
    let (mut host, record) = host(PanicIn::Inert, false);
    assert!(!host.is_serving(), "an inert hook attaches nothing");
    assert!(
        host.vend(&ui_runtime, ui_runtime.presentation_id())
            .is_none()
    );
    host.publish(&ui_runtime, ui_runtime.presentation_id());
    assert_eq!(
        record.counts(),
        (1, 0, 0, 1),
        "asked once, handed nothing, dropped without a detach"
    );
    assert!(
        !collects_semantics(&ui_runtime, &mut sink),
        "no semantics work"
    );
    drop(host);
    assert_eq!(record.counts(), (1, 0, 0, 1));
}

fn a_hook_panicking_in_window_opened_is_dropped_with_the_window() {
    let (ui_runtime, mut sink) = ui_runtime();
    let (mut host, record) = host(PanicIn::WindowOpened, false);
    assert!(host.is_serving());
    host.publish(&ui_runtime, ui_runtime.presentation_id());
    assert_eq!(record.counts(), (1, 0, 1, 1), "the hook is dropped");
    assert!(!host.is_serving());
    host.publish(&ui_runtime, ui_runtime.presentation_id());
    drop(host);
    assert_eq!(
        record.counts(),
        (1, 0, 1, 1),
        "a later publish and the loop's end call nothing"
    );
    assert!(
        !collects_semantics(&ui_runtime, &mut sink),
        "the window went with the hook, and its semantics work with it"
    );
}

fn a_hook_panicking_in_detach_is_contained() {
    let (ui_runtime, mut sink) = ui_runtime();
    let (mut host, record) = host(PanicIn::Detach, false);
    host.publish(&ui_runtime, ui_runtime.presentation_id());
    drop(host);
    assert_eq!(record.counts(), (1, 1, 1, 1), "detached once, then dropped");
    frame(&ui_runtime, &mut sink);
}

fn a_hook_whose_drop_panics_too_is_contained() {
    let (ui_runtime, mut sink) = ui_runtime();
    let (mut host, record) = host(PanicIn::WindowOpened, true);
    host.publish(&ui_runtime, ui_runtime.presentation_id());
    assert_eq!(record.counts(), (1, 0, 1, 1));
    host.publish(&ui_runtime, ui_runtime.presentation_id());
    assert_eq!(record.counts(), (1, 0, 1, 1));
    frame(&ui_runtime, &mut sink);
}

fn a_detach_panicking_with_a_panicking_payload_is_contained() {
    let (ui_runtime, mut sink) = ui_runtime();
    let (mut host, record) = host(PanicIn::DetachWithPanickingPayload, false);
    host.publish(&ui_runtime, ui_runtime.presentation_id());
    drop(host);
    assert_eq!(
        record.counts(),
        (1, 1, 1, 1),
        "detached once, then the hook was dropped"
    );
    assert!(
        !collects_semantics(&ui_runtime, &mut sink),
        "no semantics work"
    );
}

fn a_hook_whose_drop_panics_is_contained_when_the_host_goes() {
    let (host, record) = host(PanicIn::Nowhere, true);
    drop(host);
    assert_eq!(record.counts(), (1, 1, 0, 1), "detached, then dropped");

    let (host, record) = self::host(PanicIn::Nowhere, true);
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _host = host;
        panic!("the host's owner unwinds");
    }));
    assert!(unwound.is_err(), "the owner's own panic still unwinds");
    assert_eq!(
        record.counts(),
        (1, 1, 0, 1),
        "the hook was detached and dropped during the unwind without aborting it"
    );
}

fn one_hooks_panic_leaves_the_others_served_in_order() {
    let (ui_runtime, mut sink) = ui_runtime();
    let (failing, failed) = hook(PanicIn::WindowOpened, false);
    let (serving, served) = hook(PanicIn::Nowhere, false);
    let mut host = DevAgentHost::attach(
        AgentWindowSource::dev_agent(),
        Trail::new(),
        [failing, serving],
    );
    host.publish(&ui_runtime, ui_runtime.presentation_id());
    assert_eq!(
        failed.counts(),
        (1, 0, 1, 1),
        "the panicking hook is dropped"
    );
    assert_eq!(
        served.counts(),
        (1, 0, 1, 0),
        "the next one is still handed the window"
    );
    assert!(host.is_serving());
    assert!(
        collects_semantics(&ui_runtime, &mut sink),
        "the window the serving hook keeps is read"
    );
    drop(host);
    assert_eq!(served.counts(), (1, 1, 1, 1), "detached once, then dropped");
    assert_eq!(
        failed.counts(),
        (1, 0, 1, 1),
        "nothing more reached the dropped one"
    );
}

fn a_published_window_is_read_until_the_host_detaches() {
    let (ui_runtime, mut sink) = ui_runtime();
    let (mut host, record) = host(PanicIn::Nowhere, false);
    host.publish(&ui_runtime, ui_runtime.presentation_id());
    assert_eq!(record.counts(), (1, 0, 1, 0));
    let window = record.windows.lock()[0].clone();
    assert_eq!(
        window.id().as_u64(),
        ui_runtime.presentation_id().as_u64(),
        "the handle is the presentation's"
    );
    assert!(
        window
            .lease(flui_protocol::session::ClientRole::Driver)
            .is_ok(),
        "the window admits a lease while open"
    );
    drop(window);
    assert!(
        collects_semantics(&ui_runtime, &mut sink),
        "a handed-over window is read"
    );
    drop(host);
    assert_eq!(record.counts(), (1, 1, 1, 1));
    assert!(
        !collects_semantics(&ui_runtime, &mut sink),
        "the hook let go of its windows at detach"
    );
}

fn nothing_is_vended_while_no_hook_serves() {
    let (ui_runtime, mut sink) = ui_runtime();
    let mut host = DevAgentHost::attach(
        AgentWindowSource::dev_agent(),
        Trail::new(),
        std::iter::empty(),
    );
    assert!(!host.is_serving());
    assert!(
        host.vend(&ui_runtime, ui_runtime.presentation_id())
            .is_none()
    );
    host.publish(&ui_runtime, ui_runtime.presentation_id());
    assert!(
        !collects_semantics(&ui_runtime, &mut sink),
        "no semantics work"
    );
}

#[test]
fn dev_agent_host_contains_its_hook() {
    crate::table_test::run_table(
        "dev_agent_host_contains_its_hook",
        &[
            (
                "a_hook_panicking_in_attach_is_dropped_and_nothing_is_vended",
                a_hook_panicking_in_attach_is_dropped_and_nothing_is_vended,
            ),
            (
                "a_hook_that_does_not_serve_is_dropped_and_costs_nothing",
                a_hook_that_does_not_serve_is_dropped_and_costs_nothing,
            ),
            (
                "a_hook_panicking_in_window_opened_is_dropped_with_the_window",
                a_hook_panicking_in_window_opened_is_dropped_with_the_window,
            ),
            (
                "a_hook_panicking_in_detach_is_contained",
                a_hook_panicking_in_detach_is_contained,
            ),
            (
                "a_hook_whose_drop_panics_too_is_contained",
                a_hook_whose_drop_panics_too_is_contained,
            ),
            (
                "a_detach_panicking_with_a_panicking_payload_is_contained",
                a_detach_panicking_with_a_panicking_payload_is_contained,
            ),
            (
                "a_hook_whose_drop_panics_is_contained_when_the_host_goes",
                a_hook_whose_drop_panics_is_contained_when_the_host_goes,
            ),
            (
                "one_hooks_panic_leaves_the_others_served_in_order",
                one_hooks_panic_leaves_the_others_served_in_order,
            ),
            (
                "a_published_window_is_read_until_the_host_detaches",
                a_published_window_is_read_until_the_host_detaches,
            ),
            (
                "nothing_is_vended_while_no_hook_serves",
                nothing_is_vended_while_no_hook_serves,
            ),
            (
                "a_hook_panicking_in_code_reloaded_is_dropped_alone",
                a_hook_panicking_in_code_reloaded_is_dropped_alone,
            ),
        ],
    );
}
