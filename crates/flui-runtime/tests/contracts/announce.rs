//! A mounted widget announces through its presentation (ADR-0204 §4), and a
//! presentation builds what assistive technology reads only while it listens.

use flui_foundation::trail::Trail;
use flui_protocol::session::ClientRole;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_runtime::presentation::PresentationWindow;
use flui_runtime::ui_runtime::UiRuntime;
use flui_semantics::{Announcer, Urgency};
use flui_view::prelude::*;

type Slot = Rc<std::cell::RefCell<Option<Announcer>>>;

#[derive(Clone, StatefulView)]
struct Announcing {
    slot: Slot,
}

struct AnnouncingState(Slot);

impl StatefulView for Announcing {
    type State = AnnouncingState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        AnnouncingState(Rc::clone(&self.slot))
    }
}

impl ViewState<Announcing> for AnnouncingState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        *self.0.borrow_mut() = ctx.announcer();
    }

    fn build(&self, _: &Announcing, _: &dyn BuildContext) -> impl IntoView {
        flui_widgets::SizedBox::new(10.0, 10.0)
    }
}

/// Records what a presentation publishes to assistive technology, which is
/// attached from the start.
#[derive(Default)]
struct Bridge {
    updates: std::cell::RefCell<Vec<accesskit::TreeUpdate>>,
}

impl flui_semantics::platform::PlatformAccessibility for Bridge {
    fn publish(&self, update: &accesskit::TreeUpdate) {
        self.updates.borrow_mut().push(update.clone());
    }
    fn is_active(&self) -> bool {
        true
    }
    fn set_activation_listener(
        &self,
        _: flui_semantics::platform::AccessibilityActivationListener,
    ) {
    }
    fn set_action_listener(&self, _: flui_semantics::platform::AccessibilityActionListener) {}

    fn assistive_focus_support(&self) -> flui_semantics::platform::AssistiveFocusSupport {
        flui_semantics::platform::AssistiveFocusSupport::Unreported
    }
}

struct Sink;

impl flui_runtime::sink::FrameSink for Sink {
    fn surface_size(&mut self) -> (u32, u32) {
        (40, 40)
    }
    fn submit(
        &mut self,
        _epoch: flui_foundation::FrameEpoch,
        _: flui_layer::ScenePublication,
    ) -> flui_runtime::sink::SubmitVerdict {
        flui_runtime::sink::SubmitVerdict::Presented
    }
}

/// An announcement from a mounted widget in an idle presentation requests a
/// frame, and that frame publishes the message as a live region's value
/// with nothing else redrawn; a message equal to the last one is published
/// as a change; an agent hears both through the announcement journal.
#[test]
fn an_idle_presentation_speaks_an_announcement() {
    let bridge = Rc::new(Bridge::default());
    let window = flui_native::headless_platform()
        .open_window(
            flui_platform::WindowOptions::default(),
            flui_testing::window_handler::RecordingWindowHandler::new(),
        )
        .expect("headless window");
    let wakes = Arc::new(AtomicUsize::new(0));
    let mut runtime = UiRuntime::try_new(
        PresentationWindow::new(window, Some(Rc::clone(&bridge) as Rc<_>)),
        1.0,
        flui_runtime::ui_runtime::RuntimeHostServices::new(
            {
                let wakes = Arc::clone(&wakes);
                Arc::new(move || {
                    wakes.fetch_add(1, Ordering::Relaxed);
                })
            },
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
            &flui_painting::FontCollection::new(),
            flui_scheduler::ClockSource::Platform,
        ),
    )
    .expect("runtime");
    let slot = Slot::default();
    runtime
        .attach_root_widget(&Announcing {
            slot: Rc::clone(&slot),
        })
        .expect("mount");
    let pump = |runtime: &mut UiRuntime| {
        let _ = runtime.pump(
            &mut flui_runtime::pump::SampledClock(web_time::Instant::now()),
            &mut Sink,
        );
    };
    pump(&mut runtime);
    pump(&mut runtime);
    let announcer = slot
        .borrow_mut()
        .clone()
        .expect("a presentation hands its widgets an announcer");
    let polite_value = || {
        bridge.updates.borrow_mut().last().and_then(|update| {
            update.nodes.iter().find_map(|(_, node)| {
                (node.role() == accesskit::Role::Label
                    && node.live() == Some(accesskit::Live::Polite))
                .then(|| node.value().map(str::to_owned))
                .flatten()
            })
        })
    };
    let published_before = bridge.updates.borrow_mut().len();
    let wakes_before = wakes.load(Ordering::Relaxed);

    announcer
        .announce("Message sent", Urgency::Polite)
        .expect("an open presentation accepts");
    assert!(
        wakes.load(Ordering::Relaxed) > wakes_before,
        "an idle presentation is woken for the announcement"
    );
    pump(&mut runtime);
    assert_eq!(
        bridge.updates.borrow_mut().len(),
        published_before + 1,
        "the frame publishes the announcement"
    );
    assert_eq!(polite_value().as_deref(), Some("Message sent"));
    assert_eq!(
        bridge
            .updates
            .borrow_mut()
            .last()
            .expect("an update")
            .nodes
            .len(),
        1,
        "only the announcer node changed"
    );

    announcer
        .announce("Message sent", Urgency::Polite)
        .expect("an open presentation accepts");
    pump(&mut runtime);
    let repeated = polite_value().expect("the repeat is published");
    assert_ne!(repeated, "Message sent", "a repeat changes the value");
    assert_eq!(repeated.trim_end_matches('\u{200B}'), "Message sent");

    // The announcer nodes stay out of an agent's reads; the journal is where
    // it hears what was said, one entry per announcement.
    let agent = runtime
        .dev_agent_window(runtime.presentation_id(), &Trail::new())
        .expect("the runtime hosts its primary presentation");
    let mut asked = agent
        .lease(ClientRole::Observer)
        .expect("the inbox has room");
    let _ = runtime.drain_commands();
    let lease = asked
        .try_take()
        .expect("the drain delivers the lease")
        .expect("the window admits an observer");
    let mut reply = lease
        .call::<flui_protocol::method::WindowAnnouncements>(
            flui_protocol::events::AnnouncementsParams::new(agent.id()),
        )
        .expect("the inbox has room");
    let _ = runtime.drain_commands();
    let journal = reply
        .try_take()
        .expect("the drain answers the request")
        .expect("the presentation is open");
    let heard: Vec<_> = journal
        .entries
        .iter()
        .map(|entry| (entry.urgency, entry.message.as_str()))
        .collect();
    assert_eq!(
        heard,
        [
            (
                flui_protocol::events::AnnouncementUrgency::Polite,
                "Message sent"
            ),
            (
                flui_protocol::events::AnnouncementUrgency::Polite,
                "Message sent"
            ),
        ]
    );
}

/// Once the last assistive technology leaves, the presentation builds and
/// sends nothing more, an announcement included; when one attaches again,
/// the next frame sends the whole tree once. The bridges that drop their tree
/// when the last one leaves (Android, AT-SPI, iOS) rely on both: a fragment
/// sent after the attach would reach an adapter holding no tree.
#[test]
fn semantics_stop_with_the_last_listener_and_restart_whole() {
    let bridge = Rc::new(flui_native::testing::FakeAccessibility::new());
    let window = flui_native::headless_platform()
        .open_window(
            flui_platform::WindowOptions::default(),
            flui_testing::window_handler::RecordingWindowHandler::new(),
        )
        .expect("headless window");
    let mut runtime = UiRuntime::try_new(
        PresentationWindow::new(window, Some(Rc::clone(&bridge) as Rc<_>)),
        1.0,
        flui_runtime::ui_runtime::RuntimeHostServices::new(
            Arc::new(|| {}),
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
            &flui_painting::FontCollection::new(),
            flui_scheduler::ClockSource::Platform,
        ),
    )
    .expect("runtime");
    let slot = Slot::default();
    runtime
        .attach_root_widget(&Announcing {
            slot: Rc::clone(&slot),
        })
        .expect("mount");
    let pump = |runtime: &mut UiRuntime| {
        let _ = runtime.pump(
            &mut flui_runtime::pump::SampledClock(web_time::Instant::now()),
            &mut Sink,
        );
    };
    pump(&mut runtime);
    assert_eq!(
        bridge.sent_count(),
        0,
        "nothing is built before anyone listens"
    );

    bridge.set_active(true);
    pump(&mut runtime);
    assert_eq!(
        (bridge.sent_count(), bridge.sent_whole_count()),
        (1, 1),
        "the attach is answered with the whole tree"
    );

    bridge.set_active(false);
    pump(&mut runtime);
    let detached = (bridge.sent_count(), bridge.sent_whole_count());
    let announcer = slot
        .borrow_mut()
        .clone()
        .expect("a presentation hands its widgets an announcer");
    announcer
        .announce("Nobody hears this", Urgency::Polite)
        .expect("an open presentation accepts");
    pump(&mut runtime);
    pump(&mut runtime);
    assert_eq!(
        (bridge.sent_count(), bridge.sent_whole_count()),
        detached,
        "no update is built while nobody listens"
    );

    bridge.set_active(true);
    pump(&mut runtime);
    assert_eq!(
        (bridge.sent_count(), bridge.sent_whole_count()),
        (detached.0 + 1, detached.1 + 1),
        "the reattach is answered with one update, the whole tree"
    );
}

/// Assistive technology is told of a tree whose frame the screen never showed: a window whose GPU
/// fails, or which nothing shows, stays readable.
///
/// Fails when a frame's accessibility update waits for a verdict that shows the frame.
#[test]
fn a_frame_nobody_saw_is_still_told_to_assistive_technology() {
    use flui_runtime::sink::SubmitVerdict;

    for verdict in [
        SubmitVerdict::Failed,
        SubmitVerdict::Refused,
        SubmitVerdict::DeviceLost,
        SubmitVerdict::NotShown,
    ] {
        let bridge = Rc::new(Bridge::default());
        let window = flui_native::headless_platform()
            .open_window(
                flui_platform::WindowOptions::default(),
                flui_testing::window_handler::RecordingWindowHandler::new(),
            )
            .expect("headless window");
        let mut runtime = UiRuntime::try_new(
            PresentationWindow::new(window, Some(Rc::clone(&bridge) as Rc<_>)),
            1.0,
            flui_runtime::ui_runtime::RuntimeHostServices::new(
                Arc::new(|| {}),
                Arc::new(std::sync::atomic::AtomicBool::new(false)),
                &flui_painting::FontCollection::new(),
                flui_scheduler::ClockSource::Platform,
            ),
        )
        .expect("runtime");
        runtime
            .attach_root_widget(&flui_widgets::Text::new("balance due"))
            .expect("mount text");

        let mut sink = flui_runtime::testing::ScriptedSink::new(move |_, _| verdict);
        let shown = runtime
            .pump(
                &mut flui_runtime::pump::SampledClock(web_time::Instant::now()),
                &mut sink,
            )
            .presented();

        assert!(!shown, "{verdict:?}: the frame is not shown");
        assert!(
            bridge.updates.borrow().iter().any(|update| update
                .nodes
                .iter()
                .any(|(_, node)| node.value() == Some("balance due"))),
            "{verdict:?}: the text of the frame reaches assistive technology"
        );
    }
}
