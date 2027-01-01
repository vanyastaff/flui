//! A frame that publishes semantics its author got wrong fails the test that ran it, on a bare
//! [`HeadlessHost`] as on a tester.

use std::time::Duration;

use flui_foundation::panic::CaughtPanic;
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_testing::scenario::{TestWindow, Tester};
use flui_view::ViewExt;
use flui_widgets::{Semantics, SizedBox};

const FRAME: Duration = Duration::from_millis(16);

/// What a caught failure says.
fn text_of(failure: &CaughtPanic) -> &str {
    failure.text().unwrap_or_default()
}

/// A link that declares a checked state, which `link` does not support in
/// WAI-ARIA 1.2: the publication leaves it out and reports an author error.
fn checked_link() -> flui_view::BoxedView {
    Semantics::new()
        .role(flui_semantics::SemanticsRole::Link)
        .toggled(flui_semantics::Toggled::On)
        .label("link")
        .child(SizedBox::new(40.0, 24.0))
        .boxed()
}

/// `HeadlessHost::pump` fails a frame that shows two nodes claiming focus, a finding about the tree
/// and not about one node.
#[test]
fn a_bare_host_frame_fails_on_an_ambiguous_focus() {
    let focused = |label: &'static str| {
        Semantics::new()
            .container(true)
            .focused(true)
            .label(label)
            .child(SizedBox::new(20.0, 20.0))
            .boxed()
    };
    let mut host = HeadlessHost::new(HeadlessWindow::new(40, 40));
    host.attach(&flui_widgets::Column::new(vec![focused("one"), focused("two")]).boxed())
        .expect("a fresh host has no root");
    host.enable_semantics();
    let payload = flui_foundation::panic::catch(|| host.pump(FRAME))
        .expect_err("two nodes that claim focus fail the frame");
    assert!(
        text_of(&payload).contains("AmbiguousFocus"),
        "the pump raised something else: {}",
        text_of(&payload)
    );
}

/// `HeadlessHost::pump` fails a frame whose semantics publication found an
/// author error, in whichever window published it.
///
/// Fails against a host that leaves the check to the tester around it: the frame publishes the link
/// without its state and the pump returns.
#[test]
fn a_bare_host_frame_fails_on_an_attribute_its_role_does_not_support() {
    let mut primary = HeadlessHost::new(HeadlessWindow::new(40, 24));
    primary
        .attach(&checked_link())
        .expect("a fresh host has no root");
    primary.enable_semantics();
    let payload = flui_foundation::panic::catch(|| primary.pump(FRAME))
        .expect_err("the primary window's author error fails its frame");
    assert!(
        text_of(&payload).contains("semantics publication found errors"),
        "the pump raised something else: {}",
        text_of(&payload)
    );

    let mut host = HeadlessHost::new(HeadlessWindow::new(40, 24));
    host.attach(&SizedBox::new(40.0, 24.0).boxed())
        .expect("a fresh host has no root");
    let second = host.open_window(HeadlessWindow::new(40, 24));
    host.attach_to(second, &checked_link())
        .expect("a freshly opened window has no root yet");
    host.enable_semantics_on(second);
    let payload = flui_foundation::panic::catch(|| host.pump(FRAME))
        .expect_err("a secondary window's author error fails the frame");
    assert!(
        text_of(&payload).contains("InapplicableAttribute"),
        "the pump raised something else: {}",
        text_of(&payload)
    );

    // Both windows at once: one failure names both, and neither window's
    // findings are left to fail a later, clean frame.
    let mut both = HeadlessHost::new(HeadlessWindow::new(40, 24));
    both.attach(&checked_link())
        .expect("a fresh host has no root");
    both.enable_semantics();
    let second = both.open_window(HeadlessWindow::new(40, 24));
    both.attach_to(second, &checked_link())
        .expect("a freshly opened window has no root yet");
    both.enable_semantics_on(second);
    let payload = flui_foundation::panic::catch(|| both.pump(FRAME))
        .expect_err("both windows' author errors fail the frame");
    let text = text_of(&payload);
    assert_eq!(
        text.matches("attribute: Toggled").count(),
        2,
        "one failure reports each window's finding: {text}"
    );
    let _clean = both.pump(Duration::ZERO);
}

/// Turning semantics off while the finding is being logged, as a subscriber of the log may, does
/// not hide it: the frame still fails.
#[test]
fn a_log_subscriber_that_turns_semantics_off_does_not_hide_a_finding() {
    thread_local! {
        #[cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local, reason = "Const initializer; Android std macro false positive: https://github.com/rust-lang/rust-clippy/issues/13422"))]
        static PIPELINE: std::cell::RefCell<Option<flui_rendering::pipeline::PipelineCell>> =
            const { std::cell::RefCell::new(None) };
    }

    /// Turns semantics off at each warning about it.
    struct TurnsSemanticsOff;
    impl tracing::Subscriber for TurnsSemanticsOff {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            if event.metadata().target().starts_with("flui_semantics") {
                PIPELINE.with(|cell| {
                    if let Some(pipeline) = cell.borrow().as_ref() {
                        pipeline.with_mut(|owner| owner.set_semantics_enabled(false));
                    }
                });
            }
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    let mut t = Tester::mount_unobserved(checked_link(), TestWindow::default());
    PIPELINE.set(Some(t.platform().pipeline_owner()));
    t.platform().enable_semantics();
    let failure = tracing::subscriber::with_default(TurnsSemanticsOff, || {
        flui_foundation::panic::catch(|| t.pump())
    })
    .expect_err("the frame left the link's checked state out");
    let collects = t
        .platform()
        .pipeline_owner()
        .with(flui_rendering::pipeline::PipelineOwner::semantics_enabled);
    PIPELINE.set(None);
    assert!(!collects, "the subscriber heard the finding");
    assert!(
        text_of(&failure).contains("attribute: Toggled"),
        "{}",
        text_of(&failure)
    );
    t.finish_unchecked("the frame failed on purpose");
}
