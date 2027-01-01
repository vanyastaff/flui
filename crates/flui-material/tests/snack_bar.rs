//! `SnackBar`/`ScaffoldMessenger`/`Scaffold` snack-bar-slot end to end: the window's frame
//! clock drives the 250 ms entrance/exit controller, and each snack bar's display timer sleeps
//! on the window's virtual clock.
//!
//! Pure queue/state-machine mechanics (FIFO drain, the wedge pin, reason
//! once-only, `clearSnackBars` semantics) are covered synchronously at the
//! `MessengerCore` unit level in
//! `crates/flui-material/src/scaffold_messenger.rs`'s own test module: this
//! file additionally covers what only a real mounted tree proves: the
//! `Scaffold` slot mounting/unmounting on a real clock, real pointer dispatch
//! through `SnackBarAction`, the frames a resting snack bar asks for, and which
//! of several scaffolds shows the bar.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use flui_material::{
    Scaffold, ScaffoldMessenger, ScaffoldMessengerHandle, ScaffoldMessengerScope, SnackBar,
    SnackBarAction, SnackBarClosedReason, Theme, ThemeData,
};
use flui_objects::{RenderParagraph, RenderPhysicalModel};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::GestureOptions;
use flui_rendering::layout::Mounted;
use flui_sdk::animation::MotionOverride;
use flui_sdk::foundation::geometry::Rect;
use flui_sdk::painting::styling::Color;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{ColoredBox, Column, Expanded, SizedBox, Text};
use flui_testing::scenario::gesture::{Gesture, Pointer, tap_at};
use flui_testing::scenario::matcher::{disabled, enabled, gone};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

/// The shared entrance/exit transition's duration —
/// `ENTRY_TRANSITION_DURATION` in `scaffold_messenger.rs`.
const ENTRY: Duration = Duration::from_millis(250);
/// One frame of the window's clock.
const FRAME: Duration = Duration::from_millis(16);
/// The elevation of a snack bar's own `Material`, `crate::snack_bar`'s `DEFAULT_ELEVATION`.
const SNACK_BAR_ELEVATION: f64 = 6.0;

/// Pumps whole frames carrying `millis` of virtual time past its end, with headroom for one
/// extra frame.
fn pump_ms(t: &mut Tester, millis: u64) {
    let frames = u32::try_from(millis / 16 + 2).expect("a test's wait fits in u32 frames");
    t.pump_for(FRAME * frames);
}

/// A mouse moves to `at` with no button down.
fn hover(t: &mut Tester, at: LogicalPoint) {
    t.perform(&Gesture::new().pointer(Pointer::mouse(at)).build());
}

/// A tappable, visibly-sized marker body — `Scaffold`'s body slot is loosely
/// constrained (see the `Scaffold` docs), so a bare `ColoredBox`
/// alone would collapse to zero size.
fn body_marker() -> impl IntoView {
    SizedBox::new(400.0, 500.0).child(ColoredBox::new(Color::rgb(10, 20, 30)))
}

/// Captures the ambient [`ScaffoldMessengerHandle`] into `slot` on every
/// build: how the test reaches `ScaffoldMessengerScope::of` from outside the
/// tree.
#[derive(Clone, StatelessView)]
struct HandleProbe {
    slot: Rc<RefCell<Option<ScaffoldMessengerHandle>>>,
}

impl StatelessView for HandleProbe {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let _prev = std::mem::replace(
            &mut *self.slot.borrow_mut(),
            ScaffoldMessengerScope::maybe_of(ctx),
        );
        SizedBox::shrink()
    }
}

/// `ScaffoldMessenger` over one or more `Scaffold`s (each given an equal `Expanded` share of
/// the height, behind a `HandleProbe` sibling so the test can drive the shared handle), and
/// the slot the handle is captured in. Each `Scaffold::size` requires BOUNDED constraints from
/// its parent (see `scaffold.rs`'s own debug assertion) — `Expanded` is what gives every one
/// of several stacked scaffolds a finite share, rather than each claiming the Column's full
/// loose height.
fn messenger_over(
    scaffolds: Vec<Scaffold>,
) -> (impl View, Rc<RefCell<Option<ScaffoldMessengerHandle>>>) {
    let handle_slot: Rc<RefCell<Option<ScaffoldMessengerHandle>>> = Rc::new(RefCell::new(None));
    let mut children: Vec<BoxedView> = vec![
        HandleProbe {
            slot: Rc::clone(&handle_slot),
        }
        .boxed(),
    ];
    children.extend(
        scaffolds
            .into_iter()
            .map(|scaffold| Expanded::new(scaffold).boxed()),
    );
    (
        Theme::new(
            ThemeData::light(),
            ScaffoldMessenger::new(Column::new(children)),
        ),
        handle_slot,
    )
}

/// The window the messenger's scaffolds share: 400 by 1600.
fn messenger_window() -> TestWindow {
    TestWindow::new(WindowSpec::new(400, 1600))
}

/// Mounts [`messenger_over`] `scaffolds` and returns the tester with the captured handle.
fn mount_with_scaffolds(scaffolds: Vec<Scaffold>) -> (Tester, ScaffoldMessengerHandle) {
    let (tree, handle_slot) = messenger_over(scaffolds);
    let t = Tester::mount_in(tree, messenger_window());
    let handle = handle_slot
        .borrow()
        .clone()
        .expect("ScaffoldMessengerHandle must be published by ScaffoldMessenger");
    (t, handle)
}

/// The window bounds of every mounted snack bar's own `Material`: a `RenderPhysicalModel` at
/// elevation `6.0`, distinctive among this tree's other surfaces (`Scaffold`'s own root
/// `Material` and every button's have elevation `0.0`), so they say whether a snack bar is
/// mounted, how many, and where, without downcasting to `SnackBarPresenter`.
fn snack_bar_materials(t: &mut Tester) -> Vec<Rect> {
    t.frame()
        .read_all::<Mounted<RenderPhysicalModel>, f64>(|surface| {
            surface.configuration().elevation()
        })
        .into_iter()
        .filter(|(_, elevation)| *elevation == SNACK_BAR_ELEVATION)
        .map(|(surface, _)| surface.rect().expect("a laid-out snack bar"))
        .collect()
}

fn snack_bar_material_count(t: &mut Tester) -> usize {
    snack_bar_materials(t).len()
}

/// The centre of the one mounted snack bar.
fn snack_bar_centre(t: &mut Tester) -> LogicalPoint {
    let bars = snack_bar_materials(t);
    let [bar] = bars.as_slice() else {
        panic!("one visible bar, found {bars:?}");
    };
    LogicalPoint::new(bar.center().x, bar.center().y)
}

#[test]
fn snack_bar_keeps_its_display_duration_under_reduced_motion() {
    let (mut t, handle) = mount_with_scaffolds(vec![Scaffold::new().body(body_marker())]);
    t.platform().set_motion(MotionOverride::Reduce);
    t.pump();
    let closed = Rc::new(RefCell::new(Vec::new()));
    let observed = Rc::clone(&closed);
    handle
        .show_snack_bar(SnackBar::new(Text::new("Saved")).duration(Duration::from_millis(800)))
        .on_closed(move |_ctx, reason| observed.borrow_mut().push(reason));
    pump_ms(&mut t, 400);
    assert_eq!(
        snack_bar_material_count(&mut t),
        1,
        "the real mounted bar remains visible during its display interval"
    );
    assert!(closed.borrow().is_empty());
    pump_ms(&mut t, 500);
    assert_eq!(snack_bar_material_count(&mut t), 0);
    assert_eq!(&*closed.borrow(), &[SnackBarClosedReason::Timeout]);
    t.finish();
}

#[test]
fn snack_bar_display_timer_pauses_while_hovered() {
    let (mut t, handle) = mount_with_scaffolds(vec![Scaffold::new().body(body_marker())]);
    let closed = Rc::new(RefCell::new(Vec::new()));
    let recorded = Rc::clone(&closed);
    handle
        .show_snack_bar(SnackBar::new(Text::new("Saved")).duration(Duration::from_millis(800)))
        .on_closed(move |_ctx, reason| recorded.borrow_mut().push(reason));
    pump_ms(&mut t, 450);
    let centre = snack_bar_centre(&mut t);
    hover(&mut t, centre);
    pump_ms(&mut t, 5_000);
    assert_eq!(
        snack_bar_material_count(&mut t),
        1,
        "hover preserves the visible bar"
    );
    assert!(
        closed.borrow().is_empty(),
        "hover cannot consume the display duration"
    );
    hover(&mut t, LogicalPoint::new(10.0, 10.0));
    pump_ms(&mut t, 300);
    assert_eq!(
        snack_bar_material_count(&mut t),
        1,
        "resume keeps the unconsumed remainder"
    );
    pump_ms(&mut t, 900);
    assert_eq!(snack_bar_material_count(&mut t), 0);
    assert_eq!(&*closed.borrow(), &[SnackBarClosedReason::Timeout]);
    t.finish();
}

#[test]
fn unmounting_a_hovered_snack_bar_releases_its_timer_pause() {
    let (mut t, handle) = mount_with_scaffolds(vec![Scaffold::new().body(body_marker())]);
    let closed = Rc::new(Cell::new(None));
    let recorded = Rc::clone(&closed);
    handle
        .show_snack_bar(SnackBar::new(Text::new("Saved")).duration(Duration::from_millis(800)))
        .on_closed(move |_ctx, reason| recorded.set(Some(reason)));
    pump_ms(&mut t, 450);
    let centre = snack_bar_centre(&mut t);
    hover(&mut t, centre);
    pump_ms(&mut t, 1_000);
    assert_eq!(closed.get(), None);

    let (without_scaffold, slot) = messenger_over(Vec::new());
    t.replace_root(without_scaffold);
    t.pump();
    assert!(
        slot.borrow().as_ref().expect("retained scope") == &handle,
        "only the Scaffold unmounts; its messenger and accepted timer survive"
    );
    pump_ms(&mut t, 1_300);
    assert_eq!(closed.get(), Some(SnackBarClosedReason::Timeout));
    t.finish();
}

/// The action closes the bar with the `Action` reason and fires once. Input reaches the window
/// at its frames, so the second press comes after the frame that rebuilt the closing bar's
/// action disabled; it is sent with its actionability checks skipped, so it reaches the action
/// that must not fire again.
#[test]
fn action_press_closes_the_snack_bar_and_is_single_fire() {
    let action_presses = Arc::new(AtomicUsize::new(0));
    let action_presses_for_cb = Arc::clone(&action_presses);

    let (mut t, handle) = mount_with_scaffolds(vec![Scaffold::new().body(body_marker())]);

    handle.show_snack_bar(
        SnackBar::new(Text::new("Saved")).action(SnackBarAction::new("UNDO", move |_ctx| {
            action_presses_for_cb.fetch_add(1, Ordering::SeqCst);
        })),
    );
    pump_ms(&mut t, ENTRY.as_millis() as u64);
    assert_eq!(snack_bar_material_count(&mut t), 1);

    let action = find::button("UNDO");
    let at = t.rect(&action).center();
    t.tap(&action);
    assert_eq!(
        action_presses.load(Ordering::SeqCst),
        1,
        "the action must fire on press"
    );

    // The pressed action must reject another contact.
    let mut forced = GestureOptions::default();
    forced.force = true;
    t.with(forced).tap(&action);
    assert_eq!(action_presses.load(Ordering::SeqCst), 1);

    pump_ms(&mut t, ENTRY.as_millis() as u64);
    assert_eq!(
        snack_bar_material_count(&mut t),
        0,
        "pressing the action must close the snack bar (SnackBarClosedReason::Action)"
    );
    t.expect(&action, gone());

    // After dismissal the same point no longer reaches the action.
    t.perform(&tap_at(at));
    assert_eq!(
        action_presses.load(Ordering::SeqCst),
        1,
        "a press after the action closed the snack bar must not re-fire it"
    );
    t.finish();
}

/// A completion that runs in another presentation cannot write this one's signal: the signal
/// lives in the first window's graph, and the snack bar closes in the second's.
#[test]
fn a_snack_bar_completion_cannot_write_another_presentations_signal() {
    let signal_slot = Rc::new(RefCell::new(None));
    let captured = Rc::clone(&signal_slot);
    let probe =
        crate::common::SignalProbe::new(move |crate::common::ProbeSignals { count, .. }| {
            *captured.borrow_mut() = Some(count);
            SizedBox::shrink()
        });
    let first = Tester::mount_in(probe.view(), TestWindow::new(WindowSpec::new(100, 100)));
    let count = signal_slot.borrow().expect("signal initialized");
    let (second, handle) = mount_with_scaffolds(Vec::new());
    let outcome = Rc::new(RefCell::new(None));
    let recorded = Rc::clone(&outcome);
    handle
        .show_snack_bar(SnackBar::new(Text::new("foreign")))
        .on_closed(move |ctx, _reason| {
            *recorded.borrow_mut() = Some(count.set(ctx, 1));
        });

    handle.remove_current_snack_bar();
    assert!(matches!(
        *outcome.borrow(),
        Some(Err(flui_sdk::view::SignalError::ForeignGraph { .. }))
    ));
    assert_eq!(probe.value(), Ok(0));
    second.finish();
    first.finish();
}

/// A failed action stays claimed, publishes disabled semantics on the next frame, and does not
/// prevent a newly mounted action from being pressed. The panic unwinds through the tap that
/// delivered it, which poisons the tester: its end runs no checks, and says so. Input reaches
/// the window at its frames, so the second contact comes after the frame that published the
/// failed action disabled; it is sent with its actionability checks skipped, so it reaches the
/// action that must not retry.
#[test]
fn action_callback_panic_disables_the_button_and_fresh_action_progresses() {
    let calls = Rc::new(Cell::new(0));
    let callback_calls = Rc::clone(&calls);
    let themed = |child: BoxedView| Theme::new(ThemeData::light(), child);
    let mut t = Tester::mount_in(
        themed(
            SnackBarAction::new("UNDO", move |_ctx| -> () {
                callback_calls.set(callback_calls.get() + 1);
                panic!("action failed");
            })
            .boxed(),
        ),
        TestWindow::new(WindowSpec::new(160, 48)),
    );
    let undo = find::button("UNDO");
    t.expect(&undo, enabled());
    let failure = flui_sdk::foundation::panic::catch(|| {
        t.tap(&undo);
    })
    .expect_err("the action panic must propagate");
    assert_eq!(
        failure.payload().downcast_ref::<&str>(),
        Some(&"action failed")
    );
    assert_eq!(calls.get(), 1);

    let mut forced = GestureOptions::default();
    forced.force = true;
    t.with(forced).tap(&undo);
    assert_eq!(calls.get(), 1);
    t.pump();
    t.expect(&undo, disabled());

    // Remove the old state rather than merely updating its configuration:
    // the one-shot claim belongs to the retained action state.
    t.replace_root(themed(SizedBox::new(160.0, 48.0).boxed()));
    t.pump();
    let fresh_calls = Rc::clone(&calls);
    t.replace_root(themed(
        SnackBarAction::new("RETRY", move |_ctx| {
            fresh_calls.set(fresh_calls.get() + 1);
        })
        .boxed(),
    ));
    t.pump();
    let retry = find::button("RETRY");
    t.tap(&retry);
    assert_eq!(calls.get(), 2, "a fresh action must still receive input");
    t.pump();
    t.expect(&retry, disabled());
    let report = t
        .try_finish()
        .expect_err("a tap unwound, so the end runs no checks");
    assert!(
        report.unpassed.is_empty()
            && report
                .skipped
                .as_deref()
                .is_some_and(|why| why.contains("poisoned")),
        "the end skips its checks for the unwound tap alone:\n{report}"
    );
}

#[test]
fn a_completion_panic_still_advances_the_accepted_snack_bar_queue() {
    let (mut t, handle) = mount_with_scaffolds(vec![Scaffold::new().body(body_marker())]);
    let first_calls = Rc::new(Cell::new(0));
    let recorded = Rc::clone(&first_calls);
    handle
        .show_snack_bar(SnackBar::new(Text::new("first")))
        .on_closed(move |_ctx, reason| -> () {
            assert_eq!(reason, SnackBarClosedReason::Remove);
            recorded.set(recorded.get() + 1);
            panic!("first completion failed");
        });
    let second_reason = Rc::new(Cell::new(None));
    let recorded = Rc::clone(&second_reason);
    handle
        .show_snack_bar(SnackBar::new(Text::new("second")).duration(Duration::from_millis(64)))
        .on_closed(move |_ctx, reason| recorded.set(Some(reason)));
    pump_ms(&mut t, 300);
    assert_eq!(snack_bar_material_count(&mut t), 1);
    let payload = flui_sdk::foundation::panic::catch(|| {
        handle.remove_current_snack_bar();
    })
    .expect_err("the completion failure must reach the caller");
    assert_eq!(
        payload.payload().downcast_ref::<&str>(),
        Some(&"first completion failed")
    );
    assert_eq!(first_calls.get(), 1);
    pump_ms(&mut t, 300);
    assert_eq!(
        snack_bar_material_count(&mut t),
        1,
        "the accepted second bar entered"
    );
    pump_ms(&mut t, 500);
    assert_eq!(second_reason.get(), Some(SnackBarClosedReason::Timeout));
    assert_eq!(snack_bar_material_count(&mut t), 0);
    let third_reason = Rc::new(Cell::new(None));
    let recorded = Rc::clone(&third_reason);
    handle
        .show_snack_bar(SnackBar::new(Text::new("third")))
        .on_closed(move |_ctx, reason| recorded.set(Some(reason)));
    pump_ms(&mut t, 300);
    assert_eq!(snack_bar_material_count(&mut t), 1);
    handle.remove_current_snack_bar();
    t.pump();
    assert_eq!(third_reason.get(), Some(SnackBarClosedReason::Remove));
    assert_eq!(snack_bar_material_count(&mut t), 0);
    assert_eq!(first_calls.get(), 1);
    t.finish();
}

/// A shown snack bar is a status message: one `Status` node a screen reader
/// announces politely when it appears, carrying the bar's text.
///
#[test]
fn a_shown_snack_bar_is_announced_as_a_polite_status() {
    let (mut t, handle) = mount_with_scaffolds(vec![Scaffold::new().body(body_marker())]);
    let _controller = handle.show_snack_bar(SnackBar::new(Text::new("Saved")));
    pump_ms(&mut t, 300);

    let tree = t.platform().accessibility_tree();
    let status = tree
        .find(flui_testing::a11y::Role::Status)
        .unwrap_or_else(|error| panic!("{error}\n{}", tree.describe()));
    assert_eq!(
        status.live(),
        Some(flui_testing::a11y::Live::Polite),
        "{}",
        tree.describe()
    );
    assert!(
        !tree.find_all_by_label("Saved").is_empty(),
        "the bar's text is announced\n{}",
        tree.describe()
    );
    t.finish();
}

/// A snack bar at rest asks for no frame: once its entrance has settled,
/// nothing on screen changes until its display timer fires, so the UI
/// runtime produces no frame between the two. The timer still fires on the
/// virtual clock and closes the bar with `Timeout`. The window's frames over
/// three seconds of rest are read from the frame report of that move of the
/// clock: a frame asked for is a frame produced.
#[test]
fn a_resting_snack_bar_schedules_no_frame_until_its_timeout() {
    let (mut t, handle) = mount_with_scaffolds(vec![Scaffold::new().body(body_marker())]);
    let closed = Rc::new(RefCell::new(Vec::new()));
    let recorded = Rc::clone(&closed);
    handle
        .show_snack_bar(SnackBar::new(Text::new("Saved")).duration(Duration::from_millis(4_000)))
        .on_closed(move |_ctx, reason| recorded.borrow_mut().push(reason));
    // The entrance settles within its 250 ms; the frame after it polls the
    // display timer's task once, which arms its deadline.
    pump_ms(&mut t, 300);
    assert_eq!(snack_bar_material_count(&mut t), 1, "the entrance settled");
    t.pump_for(Duration::from_secs(3));
    let produced = t.frame().report().pipeline.frames_produced;
    assert_eq!(
        produced, 0,
        "a resting snack bar asked for {produced} frames"
    );
    assert_eq!(snack_bar_material_count(&mut t), 1);
    assert!(
        closed.borrow().is_empty(),
        "the display duration has not passed"
    );
    // The clock past the deadline: the timer fires on the clock, not on a count of frames.
    t.pump_for(Duration::from_millis(1_000));
    pump_ms(&mut t, ENTRY.as_millis() as u64);
    assert_eq!(snack_bar_material_count(&mut t), 0);
    assert_eq!(&*closed.borrow(), &[SnackBarClosedReason::Timeout]);
    t.finish();
}

/// A scaffold nested in another scaffold's body shows a shown snack bar
/// once, in the outer scaffold: only the root of a messenger's nested
/// scaffolds presents its snack bars.
#[test]
fn a_nested_scaffold_leaves_the_snack_bar_to_the_outer_one() {
    const INNER_HEIGHT: f64 = 300.0;
    let (mut t, handle) =
        mount_with_scaffolds(vec![Scaffold::new().body(
            SizedBox::new(400.0, INNER_HEIGHT).child(Scaffold::new().body(body_marker())),
        )]);
    let _controller = handle.show_snack_bar(SnackBar::new(Text::new("Saved")));
    pump_ms(&mut t, 300);
    let bars = snack_bar_materials(&mut t);
    let [bar] = bars.as_slice() else {
        panic!("one scaffold of the nested pair shows the snack bar, found {bars:?}");
    };
    assert!(
        bar.top() > INNER_HEIGHT,
        "the bar sits at the outer scaffold's bottom edge, below the inner scaffold"
    );
    t.finish();
}

/// The bar's insets follow the reading direction: the message begins 24 from the reading start
/// and the action ends 12 from the reading end, so under RTL no text touches the window's edge.
#[test]
fn the_insets_follow_the_reading_direction() {
    use flui_sdk::foundation::TextDirection;
    use flui_sdk::widgets::Directionality;

    for direction in [TextDirection::Ltr, TextDirection::Rtl] {
        let (tree, handle_slot) = messenger_over(vec![Scaffold::new().body(body_marker())]);
        let mut t = Tester::mount_in(Directionality::new(direction, tree), messenger_window());
        let handle = handle_slot
            .borrow()
            .clone()
            .expect("ScaffoldMessengerHandle must be published by ScaffoldMessenger");
        let _controller = handle.show_snack_bar(
            SnackBar::new(Text::new("Deleted")).action(SnackBarAction::new("Undo", |_ctx| {})),
        );
        t.pump_for(ENTRY + FRAME * 2);

        let message = t
            .frame()
            .read_all::<RenderParagraph, bool>(|text| text.plain_text().as_ref() == "Deleted")
            .into_iter()
            .find(|(_, is_message)| *is_message)
            .and_then(|(area, _)| area.rect())
            .expect("the message is laid out");
        let action = t.rect(&find::button("Undo"));
        let (before_message, after_action) = match direction {
            TextDirection::Ltr => (message.left(), 400.0 - (action.x + action.width)),
            TextDirection::Rtl => (400.0 - message.right(), action.x),
        };
        assert_eq!(
            (before_message, after_action),
            (24.0, 12.0),
            "{direction:?}"
        );
        t.finish();
    }
}

#[test]
fn snack_bar_action_stays_enabled_on_queued_replacement_and_scopes_hide_to_own_entry() {
    let (mut t, handle) = mount_with_scaffolds(vec![Scaffold::new().body(body_marker())]);
    let first_taps = Rc::new(Cell::new(0_u32));
    let second_taps = Rc::new(Cell::new(0_u32));
    let first_taps_cb = Rc::clone(&first_taps);
    let second_taps_cb = Rc::clone(&second_taps);
    let handle_in_action = handle.clone();

    let _first = handle.show_snack_bar(
        SnackBar::new(Text::new("First"))
            .duration(Duration::from_secs(10))
            .action(SnackBarAction::new("Retry", move |_ctx| {
                first_taps_cb.set(first_taps_cb.get() + 1);
                // Replace the current snack bar from inside on_pressed; the
                // post-callback hide must be scoped to `first` and must NOT
                // immediately dismiss the newly promoted `second` snack bar.
                handle_in_action.remove_current_snack_bar();
            })),
    );
    let _second = handle.show_snack_bar(
        SnackBar::new(Text::new("Second"))
            .duration(Duration::from_secs(10))
            .action(SnackBarAction::new("Retry", move |_ctx| {
                second_taps_cb.set(second_taps_cb.get() + 1);
            })),
    );
    t.pump_for(ENTRY + FRAME * 2);

    // Tap the first snack bar's action button.
    let btn1 = t.rect(&find::button("Retry"));
    t.perform(&tap_at(LogicalPoint::new(
        btn1.x + btn1.width / 2.0,
        btn1.y + btn1.height / 2.0,
    )));
    // Allow entrance of queued second; if hide was not scoped to `first`'s entry_id,
    // `second` would already be dismissed.
    pump_ms(&mut t, 400);
    assert_eq!(first_taps.get(), 1);

    // The promoted second snack bar must still be visible and its action button enabled.
    let btn2 = t.rect(&find::button("Retry"));
    t.perform(&tap_at(LogicalPoint::new(
        btn2.x + btn2.width / 2.0,
        btn2.y + btn2.height / 2.0,
    )));
    pump_ms(&mut t, 400);
    assert_eq!(
        second_taps.get(),
        1,
        "queued second SnackBarAction must remain visible and enabled after first replaced itself"
    );
    t.finish();
}
