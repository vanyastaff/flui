//! Pull to refresh as a participant of the nested scroll channel
//! (ADR-0209): rows of the `nested_scroll_channel` table in
//! `contracts.rs`, each driven by touch and pen contacts where a contact
//! pulls, and its input-path matrix row in `gesture_alternatives`.
//!
//! The rows run on the scenario `Tester` except the ones whose read or verb it lacks, which keep
//! the widget harness (`LaidOut`; the `lay_out` entry of `docs/gaps.md` lists the reads):
//! - `refresh_during_refresh_is_refused`: a node's custom action by id and the focus manager's
//!   answer to a key;
//! - `refresh_indicator_with_a_visible_control`: `assert_gesture_alternatives` builds its rows on
//!   the harness.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use flui_animation::Vsync;
use flui_foundation::geometry::{Axis, Offset};
use flui_interaction::gesture::{GestureSettingsSource, RemainderHandoff};
use flui_objects::RenderCustomPaint;
use flui_platform::EventTime;
use flui_platform::input::keyboard::{Code, KeyEvent, KeyPress, KeyState, NamedKey};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::ScrollPhase;
use flui_rendering::layout::Mounted;
use flui_testing::a11y::{Action, ActionData, ActionRequest, TreeId};
use flui_testing::gesture_alternatives::{
    AlternativesSubject, GestureAlternativesCheck, assert_gesture_alternatives,
};
use flui_testing::replay::{PointerScript, TouchScript};
use flui_testing::scenario::Tester;
use flui_testing::scenario::gesture::{Gesture, Trackpad, Wheel};
use flui_view::environment::VsyncScope;
use flui_view::prelude::*;
use flui_widgets::{
    Alternative, ControlSpec, GestureAlternatives, RefreshController, RefreshIndicator,
    RefreshIndicatorPhase, RefreshIndicatorStyle, RefreshIntent, Row, ScrollController, ScrollView,
    SingleActivator, SingleChildScrollView, SizedBox,
};

use crate::common::{LaidOut, tight};
use crate::nested_scroll::{
    DEVICES, Device, at, framed, line, mounted, remainder_preset, seq, settle, show, slow,
};
use flui_testing::scenario::HeldPointer;

const FRAME: Duration = Duration::from_millis(16);
const LABEL: &str = "Refresh inbox";

// ---------------------------------------------------------------------------
// A refresh the test completes by hand
// ---------------------------------------------------------------------------

/// What the refreshes did: how many started, which completed, which were
/// dropped unfinished, and the gate that completes them.
#[derive(Default)]
struct Refreshes {
    started: Cell<u32>,
    done: Cell<bool>,
    dropped: Cell<u32>,
    waker: RefCell<Option<Waker>>,
}

impl Refreshes {
    fn new() -> Rc<Self> {
        Rc::new(Self::default())
    }

    /// Complete every refresh that runs: wake the driver, as an IO
    /// completion would between frames.
    fn complete(&self) {
        self.done.set(true);
        if let Some(waker) = self.waker.take() {
            waker.wake();
        }
    }
}

/// One refresh: pending until the gate opens; counts a drop before then.
struct Refresh {
    refreshes: Rc<Refreshes>,
    finished: bool,
}

impl Future for Refresh {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, ctx: &mut Context<'_>) -> Poll<()> {
        if self.refreshes.done.get() {
            self.finished = true;
            return Poll::Ready(());
        }
        *self.refreshes.waker.borrow_mut() = Some(ctx.waker().clone());
        Poll::Pending
    }
}

impl Drop for Refresh {
    fn drop(&mut self) {
        if !self.finished {
            self.refreshes.dropped.set(self.refreshes.dropped.get() + 1);
        }
    }
}

// ---------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------

fn alternatives() -> GestureAlternatives {
    GestureAlternatives::try_new(Alternative::VisibleControl(ControlSpec::new(
        RefreshIntent::command(LABEL),
        SizedBox::new(24.0, 24.0),
    )))
    .expect("one labelled command")
}

/// Content that counts its builds.
#[derive(Clone, StatelessView)]
struct Counted {
    builds: Rc<Cell<u32>>,
    axis: Axis,
}

impl std::fmt::Debug for Counted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Counted")
    }
}

impl StatelessView for Counted {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.builds.set(self.builds.get() + 1);
        match self.axis {
            Axis::Vertical => SizedBox::new(200.0, 1000.0),
            Axis::Horizontal => SizedBox::new(1000.0, 200.0),
        }
    }
}

/// A list under a refresh indicator, its refreshes and the content's
/// builds.
struct Inbox {
    list: ScrollController,
    refresh: RefreshController,
    refreshes: Rc<Refreshes>,
    builds: Rc<Cell<u32>>,
    /// The horizontal pager of [`show_on_a_pager`](Self::show_on_a_pager).
    pager: ScrollController,
}

impl Inbox {
    fn new() -> Self {
        Self {
            pager: ScrollController::new(),
            list: ScrollController::new(),
            refresh: RefreshController::new(),
            refreshes: Refreshes::new(),
            builds: Rc::new(Cell::new(0)),
        }
    }

    fn view(&self, axis: Axis) -> RefreshIndicator {
        let refreshes = Rc::clone(&self.refreshes);
        RefreshIndicator::new(
            alternatives(),
            SingleChildScrollView::new()
                .controller(self.list.clone())
                .scroll_direction(axis)
                .child(Counted {
                    builds: Rc::clone(&self.builds),
                    axis,
                }),
        )
        .axis(axis)
        .controller(self.refresh.clone())
        .on_refresh(move |_ctx| {
            refreshes.started.set(refreshes.started.get() + 1);
            Refresh {
                refreshes: Rc::clone(&refreshes),
                finished: false,
            }
        })
    }

    fn mount(&self, axis: Axis) -> LaidOut {
        let vsync = Vsync::new();
        mounted(
            VsyncScope::new(vsync.clone(), self.view(axis)).boxed(),
            vsync,
        )
    }

    /// Mounted in a window of the content's size.
    fn show(&self, axis: Axis) -> Tester {
        show(300.0, 300.0, self.view(axis))
    }

    /// Mounted under a [`RefreshIndicatorStyle`] whose builder is `style`.
    fn show_styled(
        &self,
        style: impl Fn(RefreshIndicatorPhase) -> Option<BoxedView> + 'static,
    ) -> Tester {
        show(
            300.0,
            300.0,
            RefreshIndicatorStyle::new(style, self.view(Axis::Vertical)),
        )
    }

    /// Mounted under a preset that hands a latched leaf's remainder on at
    /// its edge within the sequence.
    fn show_handing_off_at_the_edge(&self) -> Tester {
        let presets = remainder_preset(RemainderHandoff::AtEdgeWithinSequence);
        show(
            300.0,
            300.0,
            crate::scroll::FlingProfile {
                provider: GestureSettingsSource::new(presets).provider(),
                child: self.view(Axis::Vertical).boxed(),
            },
        )
    }

    /// Mounted on the first of three pages of a horizontal pager.
    fn show_on_a_pager(&self) -> Tester {
        let pages = Row::new(vec![
            SizedBox::new(300.0, 300.0)
                .child(self.view(Axis::Vertical))
                .boxed(),
            SizedBox::new(300.0, 300.0).boxed(),
            SizedBox::new(300.0, 300.0).boxed(),
        ]);
        show(
            300.0,
            300.0,
            SingleChildScrollView::new()
                .controller(self.pager.clone())
                .scroll_direction(Axis::Horizontal)
                .child(pages),
        )
    }

    fn started(&self) -> u32 {
        self.refreshes.started.get()
    }
}

/// `script` replayed, with the largest pull seen after any step.
fn replay_watching(laid: &mut LaidOut, inbox: &Inbox, script: &PointerScript) -> f64 {
    let most = Cell::new(0.0_f64);
    laid.replay_with(script, |_, _| {
        most.set(most.get().max(inbox.refresh.pull_distance_px()));
    });
    most.get()
}

/// A slow pull down from near the top by `distance`.
fn pull(device: Device, distance: f64) -> PointerScript {
    slow(device, at(100.0, 40.0), at(100.0, 40.0 + distance))
}

/// A contact through `points`, `sample` between moves and held still for `hold` before it
/// lifts, with the largest pull seen after any of its points.
fn drag_watching(
    t: &mut Tester,
    inbox: &Inbox,
    device: Device,
    points: &[Offset<f64>],
    sample: Duration,
    hold: Duration,
) -> f64 {
    let most = Cell::new(0.0_f64);
    seq::drag_stepped(t, device, points, sample, hold, |_| {
        most.set(most.get().max(inbox.refresh.pull_distance_px()));
    });
    most.get()
}

/// [`pull`] on the scenario tester, with the largest pull seen.
fn pull_watching(t: &mut Tester, inbox: &Inbox, device: Device, distance: f64) -> f64 {
    let points = line(at(100.0, 40.0), at(100.0, 40.0 + distance), 10);
    drag_watching(t, inbox, device, &points, FRAME, Duration::from_millis(300))
}

/// A fast drag down from near the top that lifts while moving, with the largest pull seen.
fn fling_watching(t: &mut Tester, inbox: &Inbox, device: Device) -> f64 {
    let points = line(at(100.0, 40.0), at(100.0, 200.0), 6);
    drag_watching(
        t,
        inbox,
        device,
        &points,
        Duration::from_millis(8),
        Duration::ZERO,
    )
}

/// The window running for as long as the old suites' 120 frames: a refresh that has not
/// completed keeps its spinner turning, so the tester has no still frame to wait for.
fn rest(t: &mut Tester) {
    t.pump_for(Duration::from_millis(1920));
}

// ---------------------------------------------------------------------------
// Rows
// ---------------------------------------------------------------------------

/// A drag past the threshold at the top refreshes exactly once and leaves
/// the list where it was; only the overlay rebuilds while it pulls, and the
/// pull settles back after the release.
pub(crate) fn pull_past_threshold_refreshes_once() {
    for device in DEVICES {
        let inbox = Inbox::new();
        let mut t = inbox.show(Axis::Vertical);
        // A first, short pull: dragging the list gives it the focus, which
        // rebuilds it once.
        pull_watching(&mut t, &inbox, device, 40.0);
        t.settle();
        assert_eq!(
            inbox.started(),
            0,
            "{device:?}: a short pull refreshes nothing"
        );
        let builds = inbox.builds.get();

        let most = pull_watching(&mut t, &inbox, device, 180.0);
        assert!(
            most >= 80.0,
            "{device:?}: the drag pulled past the threshold, {most}"
        );
        assert_eq!(
            inbox.list.pixels(),
            0.0,
            "{device:?}: the list stays at its top"
        );
        assert_eq!(
            inbox.builds.get(),
            builds,
            "{device:?}: a pull rebuilds the overlay, not the content"
        );
        t.pump();
        assert_eq!(inbox.started(), 1, "{device:?}: the release refreshes");
        assert!(inbox.refresh.is_refreshing(), "{device:?}");
        rest(&mut t);
        assert_eq!(inbox.started(), 1, "{device:?}: once");
        assert_eq!(
            inbox.refresh.pull_distance_px(),
            0.0,
            "{device:?}: settled back"
        );
        assert!(
            inbox.refresh.is_refreshing(),
            "{device:?}: until the future completes"
        );
        inbox.refreshes.complete();
        t.finish();
    }
}

/// Content smaller than the window on both axes is pulled from anywhere in the window: the room
/// beside and below it belongs to the scroll view.
pub(crate) fn a_pull_beside_short_content_refreshes() {
    for device in DEVICES {
        let inbox = Inbox::new();
        let refreshes = Rc::clone(&inbox.refreshes);
        let mut t = show(
            300.0,
            300.0,
            RefreshIndicator::new(
                alternatives(),
                SingleChildScrollView::new()
                    .controller(inbox.list.clone())
                    .child(SizedBox::new(100.0, 40.0)),
            )
            .controller(inbox.refresh.clone())
            .on_refresh(move |_ctx| {
                refreshes.started.set(refreshes.started.get() + 1);
                std::future::ready(())
            }),
        );
        let points = line(at(250.0, 100.0), at(250.0, 280.0), 10);
        let most = drag_watching(
            &mut t,
            &inbox,
            device,
            &points,
            FRAME,
            Duration::from_millis(300),
        );
        assert!(
            most >= 80.0,
            "{device:?}: the drag pulled past the threshold, {most}"
        );
        t.settle();
        assert_eq!(inbox.started(), 1, "{device:?}: the release refreshes");
        t.finish();
    }
}

/// Under a `RefreshIndicatorStyle` the style builds the indicator from the
/// phase: the pull's share of the threshold grows with the pull, capped at
/// one, and the release that refreshes asks for the refreshing indicator.
/// The content never rebuilds for it (ADR-0235).
pub(crate) fn a_refresh_style_rebuilds_its_indicator_as_the_pull_grows() {
    let phases = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&phases);
    let inbox = Inbox::new();
    let mut t = inbox.show_styled(move |phase| {
        seen.borrow_mut().push(phase);
        None
    });
    // A first, short pull: dragging the list gives it the focus, which
    // rebuilds it once.
    pull_watching(&mut t, &inbox, Device::Touch, 40.0);
    t.settle();
    phases.borrow_mut().clear();
    let builds = inbox.builds.get();
    pull_watching(&mut t, &inbox, Device::Touch, 180.0);
    t.pump();
    assert!(inbox.refresh.is_refreshing(), "the release refreshes");
    t.pump();
    let progress: Vec<f64> = phases
        .borrow()
        .iter()
        .filter_map(|phase| match phase {
            RefreshIndicatorPhase::Pulling { progress } => Some(*progress),
            _ => None,
        })
        .collect();
    assert!(
        progress.len() > 2,
        "the style follows the pull: {progress:?}"
    );
    assert!(
        progress.windows(2).all(|pair| pair[0] <= pair[1]),
        "the share grows with the pull: {progress:?}"
    );
    assert_eq!(progress.last(), Some(&1.0), "capped at the threshold");
    assert_eq!(
        phases.borrow().last(),
        Some(&RefreshIndicatorPhase::Refreshing),
        "the release refreshes"
    );
    assert_eq!(inbox.builds.get(), builds, "the content never rebuilds");
    inbox.refreshes.complete();
    t.finish();
}

/// A drag released short of the threshold refreshes nothing and settles
/// back over frames, not at once; a finger reversing its pull gives it back
/// before the list moves.
pub(crate) fn pull_released_short_settles_back() {
    for device in DEVICES {
        let inbox = Inbox::new();
        let mut t = inbox.show(Axis::Vertical);

        let most = pull_watching(&mut t, &inbox, device, 60.0);
        assert!(most > 0.0, "{device:?}: the drag pulled");
        assert!(most < 80.0, "{device:?}: short of the threshold, {most}");
        // The first frame anchors the settling run; the next one moves it.
        t.pump();
        t.pump();
        let settling = inbox.refresh.pull_distance_px();
        assert!(
            settling > 0.0 && settling < most,
            "{device:?}: the pull settles back over frames, {settling} of {most}"
        );
        t.settle();
        assert_eq!(
            inbox.refresh.pull_distance_px(),
            0.0,
            "{device:?}: and comes to rest"
        );
        assert_eq!(inbox.started(), 0, "{device:?}: nothing refreshed");

        // Down past the threshold, then back up: the pull is given back.
        let mut points = line(at(100.0, 40.0), at(100.0, 200.0), 8);
        points.extend(
            line(at(100.0, 200.0), at(100.0, 30.0), 8)
                .into_iter()
                .skip(1),
        );
        let most = drag_watching(
            &mut t,
            &inbox,
            device,
            &points,
            FRAME,
            Duration::from_millis(300),
        );
        assert!(most >= 80.0, "{device:?}: it was past the threshold");
        t.settle();
        assert_eq!(
            inbox.started(),
            0,
            "{device:?}: a pull given back refreshes nothing"
        );
        assert_eq!(
            inbox.list.pixels(),
            0.0,
            "{device:?}: the contact stays the pull's"
        );
        t.finish();
    }
}

/// A wheel and a fling into the top never pull; a cancelled contact past
/// the threshold settles back without refreshing, and a press the arena
/// gives to a pager pulls nothing and leaves the next pull its refresh. A
/// trackpad pan and its momentum are `a_trackpad_pan_and_its_momentum_never_pull`.
pub(crate) fn pull_to_refresh_ignores_wheel_and_fling_and_resets_on_loss() {
    let inbox = Inbox::new();
    let mut t = inbox.show(Axis::Vertical);
    for _ in 0..2 {
        t.perform(&seq::notch(at(100.0, 150.0), -3.0));
        assert_eq!(inbox.refresh.pull_distance_px(), 0.0, "a wheel never pulls");
    }
    t.settle();
    assert_eq!(inbox.started(), 0, "a wheel refreshes nothing");
    t.finish();

    for device in DEVICES {
        let inbox = Inbox::new();
        let mut t = inbox.show(Axis::Vertical);
        inbox.list.jump_to(300.0).expect("no build is running");
        t.pump();
        let most = fling_watching(&mut t, &inbox, device);
        t.settle();
        assert_eq!(
            inbox.list.pixels(),
            0.0,
            "{device:?}: the fling reached the top"
        );
        assert_eq!(most, 0.0, "{device:?}: and pulled nothing");
        t.finish();
    }

    // A preset that hands the remainder on at the edge within the contact
    // offers a fling's own steps past the top too: the drag that reaches
    // the top pulls on, its fling does not.
    for device in DEVICES {
        let inbox = Inbox::new();
        let mut t = inbox.show_handing_off_at_the_edge();
        inbox.list.jump_to(60.0).expect("no build is running");
        t.pump();
        let most = pull_watching(&mut t, &inbox, device, 110.0);
        t.settle();
        assert!(
            most > 0.0,
            "{device:?}: the drag past the top pulls on, {most}"
        );
        assert_eq!(inbox.started(), 0, "{device:?}: short of the threshold");

        inbox.list.jump_to(300.0).expect("no build is running");
        t.pump();
        let most = fling_watching(&mut t, &inbox, device);
        t.settle();
        assert_eq!(
            inbox.list.pixels(),
            0.0,
            "{device:?}: the fling reached the top"
        );
        assert_eq!(most, 0.0, "{device:?}: its run past the top pulls nothing");
        t.finish();
    }

    let inbox = Inbox::new();
    let mut t = inbox.show(Axis::Vertical);
    let most = Cell::new(0.0_f64);
    let contact = HeldPointer::touch();
    contact.press(&mut t, seq::point(at(100.0, 40.0)));
    for to in [at(100.0, 120.0), at(100.0, 220.0)] {
        t.pump();
        contact.move_to(&mut t, seq::point(to));
        most.set(most.get().max(inbox.refresh.pull_distance_px()));
    }
    t.pump();
    contact.cancel(&mut t);
    let most = most.get();
    assert!(
        most >= 80.0,
        "the cancelled contact was past the threshold, {most}"
    );
    t.settle();
    assert_eq!(
        inbox.refresh.pull_distance_px(),
        0.0,
        "a cancelled pull settles back"
    );
    assert_eq!(inbox.started(), 0, "nothing refreshed");
    t.finish();

    // Lost to another gesture: a press that stops the list flinging toward
    // its top, whose contact a pager's drag then takes, pulls nothing and
    // refreshes nothing, and the next pull refreshes as usual.
    for device in DEVICES {
        let inbox = Inbox::new();
        let mut t = inbox.show_on_a_pager();
        inbox.list.jump_to(400.0).expect("no build is running");
        t.pump();
        t.perform(&seq::fling(device, at(100.0, 40.0), at(100.0, 200.0)));
        t.pump();
        t.pump();
        let moving = inbox.list.pixels();
        t.pump();
        assert!(
            inbox.list.pixels() < moving,
            "{device:?}: the list flings toward its top"
        );
        let most = drag_watching(
            &mut t,
            &inbox,
            device,
            &line(at(250.0, 150.0), at(60.0, 150.0), 10),
            FRAME,
            Duration::from_millis(300),
        );
        t.settle();
        assert!(
            inbox.pager.pixels() > 100.0,
            "{device:?}: the pager took the contact, at {}",
            inbox.pager.pixels()
        );
        assert_eq!(most, 0.0, "{device:?}: the lost press pulled nothing");
        assert_eq!(inbox.started(), 0, "{device:?}: and refreshed nothing");

        inbox.pager.jump_to(0.0).expect("no build is running");
        inbox.list.jump_to(0.0).expect("no build is running");
        t.pump();
        pull_watching(&mut t, &inbox, device, 180.0);
        t.pump();
        assert_eq!(
            inbox.started(),
            1,
            "{device:?}: the next pull past the threshold refreshes"
        );
        inbox.refreshes.complete();
        t.finish();
    }
}

/// A trackpad pan and its momentum toward the top never pull, though the same pan and the same
/// momentum the other way scroll the list.
pub(crate) fn a_trackpad_pan_and_its_momentum_never_pull() {
    let inbox = Inbox::new();
    let mut t = inbox.show(Axis::Vertical);
    let most = Rc::new(Cell::new(0.0_f64));
    let _watch = inbox.refresh.listenable().listen(Rc::new({
        let (most, refresh) = (Rc::clone(&most), inbox.refresh.clone());
        move || most.set(most.get().max(refresh.pull_distance_px()))
    }));
    let cursor = LogicalPoint::new(100.0, 150.0);
    let pan = |steps: u32, dy: f64| {
        Gesture::new()
            .trackpad((0..steps).fold(Trackpad::at(cursor), |pad, _| pad.hold(FRAME).pan(0.0, dy)))
            .build()
    };
    let momentum = |steps: u32, dy: f64| {
        let wheel = (0..steps).fold(
            Wheel::at(cursor)
                .precise()
                .in_phase(ScrollPhase::MomentumBegan, 0.0, 0.0),
            |wheel, _| {
                wheel
                    .hold(FRAME)
                    .in_phase(ScrollPhase::MomentumChanged, 0.0, dy)
            },
        );
        Gesture::new()
            .wheel(wheel.in_phase(ScrollPhase::MomentumEnded, 0.0, 0.0))
            .build()
    };
    // The controls: the same pan and the same momentum the other way scroll the list, so the
    // ones below reach it and are taken past the top.
    t.perform(&pan(4, 25.0));
    let panned = inbox.list.pixels();
    assert!(
        panned > 0.0 && panned <= 100.0,
        "a trackpad pan toward the bottom scrolls the list: {panned}"
    );
    t.perform(&momentum(3, 16.0));
    let coasted = inbox.list.pixels();
    assert!(
        coasted > panned && coasted <= 150.0,
        "its momentum scrolls the list further: {panned} to {coasted}"
    );
    t.perform(&pan(8, -25.0));
    t.perform(&momentum(12, -400.0 / 12.0));
    t.settle();
    assert_eq!(
        most.get(),
        0.0,
        "a trackpad pan and its momentum never pull"
    );
    assert_eq!(inbox.started(), 0, "and refresh nothing");
    assert_eq!(inbox.list.pixels(), 0.0, "the list is back at its top");
    t.finish();
}

/// While a refresh runs, a pull reveals nothing and refreshes nothing, and
/// so do assistive technology's action and the refresh key.
pub(crate) fn refresh_during_refresh_is_refused() {
    let inbox = Inbox::new();
    let mut laid = inbox.mount(Axis::Vertical);
    laid.enable_semantics();
    laid.replay(&pull(Device::Touch, 180.0));
    settle(&mut laid);
    assert_eq!(inbox.started(), 1);

    let most = replay_watching(&mut laid, &inbox, &pull(Device::Touch, 180.0));
    settle(&mut laid);
    assert_eq!(most, 0.0, "a pull while refreshing reveals nothing");
    invoke_refresh_action(&mut laid);
    focus_row_and_press_f5(&mut laid);
    settle(&mut laid);
    assert_eq!(inbox.started(), 1, "and nothing refreshes again");
    assert!(inbox.refresh.is_refreshing());
}

/// The future `on_refresh` returned completes between frames; the refresh
/// ends when the next frame polls it, never inside the event that completed
/// it, and the next pull refreshes again.
pub(crate) fn refresh_completion_arrives_on_the_next_frame() {
    let inbox = Inbox::new();
    let mut t = inbox.show(Axis::Vertical);
    pull_watching(&mut t, &inbox, Device::Touch, 180.0);
    rest(&mut t);
    assert!(inbox.refresh.is_refreshing());

    inbox.refreshes.complete();
    assert!(
        inbox.refresh.is_refreshing(),
        "the completion waits for the frame"
    );
    t.pump();
    assert!(!inbox.refresh.is_refreshing(), "the next frame delivers it");
    assert_eq!(inbox.refreshes.dropped.get(), 0);

    pull_watching(&mut t, &inbox, Device::Pen, 180.0);
    t.pump();
    assert_eq!(inbox.started(), 2, "the next pull refreshes");
    inbox.refreshes.complete();
    t.finish();
}

/// Unmounting the indicator mid-refresh drops its future unfinished and
/// leaves its controller idle; a later completion reaches nothing.
pub(crate) fn unmount_mid_refresh_cancels_it() {
    let inbox = Inbox::new();
    let mut t = inbox.show(Axis::Vertical);
    pull_watching(&mut t, &inbox, Device::Touch, 180.0);
    t.pump();
    assert!(inbox.refresh.is_refreshing());

    t.replace_root(framed(300.0, 300.0, SizedBox::new(300.0, 300.0)));
    assert_eq!(
        inbox.refreshes.dropped.get(),
        1,
        "the refresh's future is dropped"
    );
    assert!(
        !inbox.refresh.is_refreshing(),
        "the controller shows it idle"
    );
    inbox.refreshes.complete();
    t.settle();
    assert!(!inbox.refresh.is_refreshing());
    assert_eq!(inbox.started(), 1);
    t.finish();
}

/// A horizontal indicator pulls right from the left edge of a horizontal
/// list, and a vertical drag on it pulls nothing.
pub(crate) fn horizontal_pull_refreshes_from_the_left_edge() {
    for device in DEVICES {
        let inbox = Inbox::new();
        let mut t = inbox.show(Axis::Horizontal);
        let most = pull_watching(&mut t, &inbox, device, 180.0);
        t.settle();
        assert_eq!(most, 0.0, "{device:?}: a vertical drag pulls nothing");
        assert_eq!(inbox.started(), 0);

        let most = drag_watching(
            &mut t,
            &inbox,
            device,
            &line(at(20.0, 100.0), at(200.0, 100.0), 10),
            FRAME,
            Duration::from_millis(300),
        );
        assert!(most >= 80.0, "{device:?}: a drag right pulls, {most}");
        t.pump();
        assert_eq!(inbox.started(), 1, "{device:?}: and refreshes");
        inbox.refreshes.complete();
        t.finish();
    }
}

/// Under right-to-left text a horizontal list starts on the right: the
/// indicator pulls left from there, shows itself along the right side, and
/// an overscroll at the list's end, on the left, pulls nothing.
pub(crate) fn horizontal_pull_refreshes_from_the_reading_start_under_rtl() {
    use flui_foundation::TextDirection;
    use flui_widgets::Directionality;

    for device in DEVICES {
        let inbox = Inbox::new();
        let mut t = show(
            300.0,
            300.0,
            Directionality::new(TextDirection::Rtl, inbox.view(Axis::Horizontal)),
        );
        t.pump();

        // At the end, on the left: a finger moving right overscrolls there.
        let end = inbox.list.max_scroll_extent();
        inbox.list.jump_to(end).expect("no build is running");
        t.pump();
        let most = drag_watching(
            &mut t,
            &inbox,
            device,
            &line(at(100.0, 100.0), at(280.0, 100.0), 10),
            FRAME,
            Duration::from_millis(300),
        );
        t.settle();
        assert_eq!(
            inbox.list.pixels(),
            end,
            "{device:?}: the list stays at its end"
        );
        assert_eq!(most, 0.0, "{device:?}: the list's end pulls nothing");
        assert_eq!(inbox.started(), 0);
        t.finish();
    }

    for device in DEVICES {
        let inbox = Inbox::new();
        let mut t = show(
            300.0,
            300.0,
            Directionality::new(TextDirection::Rtl, inbox.view(Axis::Horizontal)),
        );
        t.pump();

        // At the start, on the right: a finger moving left pulls.
        let spinner_left = Cell::new(f64::NAN);
        let most = Cell::new(0.0_f64);
        seq::drag_stepped_with(
            &mut t,
            device,
            &line(at(280.0, 100.0), at(100.0, 100.0), 10),
            FRAME,
            Duration::from_millis(300),
            |t, _| {
                let pull = inbox.refresh.pull_distance_px();
                if pull > most.get() {
                    most.set(pull);
                    if let Some(spinner) =
                        t.frame().render_all::<Mounted<RenderCustomPaint>>().last()
                    {
                        spinner_left.set(spinner.rect().expect("a laid out spinner").left());
                    }
                }
            },
        );
        assert!(
            most.get() >= 80.0,
            "{device:?}: a drag left pulls, {}",
            most.get()
        );
        assert!(
            spinner_left.get() > 150.0,
            "{device:?}: the indicator shows on the right, at {}",
            spinner_left.get()
        );
        t.pump();
        assert_eq!(inbox.started(), 1, "{device:?}: and refreshes");
        inbox.refreshes.complete();
        t.finish();
    }
}

/// A rebuild with another controller, `on_refresh` and threshold hands the
/// running refresh to the new controller, leaves the old one idle, and the
/// next pull answers to the new threshold and calls the new callback.
pub(crate) fn a_replaced_configuration_takes_over_the_refresh() {
    let first = Inbox::new();
    let second = Inbox {
        list: first.list.clone(),
        refresh: RefreshController::new(),
        refreshes: Refreshes::new(),
        builds: Rc::clone(&first.builds),
        pager: first.pager.clone(),
    };
    let mut t = first.show(Axis::Vertical);
    pull_watching(&mut t, &first, Device::Touch, 180.0);
    rest(&mut t);
    assert!(first.refresh.is_refreshing());

    // The same root shape as the mount: the indicator's state stays and takes the new
    // configuration, where another root type would replace the whole tree.
    t.replace_root(framed(
        300.0,
        300.0,
        second.view(Axis::Vertical).threshold_px(140.0),
    ));
    assert!(
        !first.refresh.is_refreshing(),
        "the old controller is left idle"
    );
    assert!(
        second.refresh.is_refreshing(),
        "the new one shows the running refresh"
    );
    first.refreshes.complete();
    t.pump();
    assert!(
        !second.refresh.is_refreshing(),
        "its completion reaches the new one"
    );

    pull_watching(&mut t, &second, Device::Touch, 130.0);
    t.settle();
    assert_eq!(second.started(), 0, "the new threshold holds");
    pull_watching(&mut t, &second, Device::Touch, 200.0);
    rest(&mut t);
    assert_eq!(first.started(), 1, "the old callback is not called again");
    assert_eq!(second.started(), 1, "the next refresh calls the new one");
    second.refreshes.complete();
    t.finish();
}

/// Alternatives whose first command does not perform `RefreshIntent` are
/// reported: the pull would perform it without refreshing.
pub(crate) fn a_first_command_without_the_refresh_intent_is_reported() {
    #[derive(Debug, Clone, Copy)]
    struct Reload;
    impl flui_widgets::Intent for Reload {}

    let alternatives = GestureAlternatives::try_new(Alternative::VisibleControl(ControlSpec::new(
        flui_widgets::GestureCommand::new(LABEL, Reload),
        SizedBox::new(24.0, 24.0),
    )))
    .expect("one labelled command");
    let ((), log) = flui_testing::log_capture::capture(|| {
        let t = show(
            300.0,
            300.0,
            RefreshIndicator::new(
                alternatives,
                SingleChildScrollView::new().child(SizedBox::new(200.0, 1000.0)),
            ),
        );
        t.finish();
    });
    assert!(
        log.records()
            .iter()
            .any(|record| record.target == "flui.a11y"
                && record.message.contains("does not perform RefreshIntent")),
        "the misplaced command is reported:\n{log}"
    );
}

// ---------------------------------------------------------------------------
// Alternatives
// ---------------------------------------------------------------------------

/// Matrix row: `RefreshIndicator` with a visible Refresh control. The pull,
/// the custom action, F5 and the platform's reload chord in the row, and
/// the control pressed with a mouse, a finger and a dwell pointer each start
/// one refresh; Escape starts none.
pub(crate) fn refresh_indicator_with_a_visible_control() {
    assert_gesture_alternatives(&GestureAlternativesCheck::new(
        "RefreshIndicator / visible control",
        tight(300.0, 300.0),
        TouchScript::new("pull")
            .down(1, at(100.0, 40.0))
            .wait(FRAME)
            .move_to(1, at(100.0, 120.0))
            .wait(FRAME)
            .move_to(1, at(100.0, 220.0))
            .wait(Duration::from_millis(300))
            .up(1)
            .build()
            .expect("one whole contact"),
        || {
            let inbox = Inbox::new();
            let view = inbox.view(Axis::Vertical);
            let refreshes = Rc::clone(&inbox.refreshes);
            AlternativesSubject::new(view, &alternatives(), move || refreshes.started.get())
        },
    ));
}

// ---------------------------------------------------------------------------
// Paths
// ---------------------------------------------------------------------------

fn invoke_refresh_action(laid: &mut LaidOut) {
    let (target, id) = {
        let tree = laid.a11y_tree().expect("semantics are enabled");
        tree.nodes()
            .find_map(|node| {
                node.raw()
                    .custom_actions()
                    .iter()
                    .find(|action| action.description == LABEL)
                    .map(|action| (node.id(), action.id))
            })
            .expect("the row offers the refresh action")
    };
    laid.invoke_semantics_action(ActionRequest {
        action: Action::CustomAction,
        target_tree: TreeId::ROOT,
        target_node: target,
        data: Some(ActionData::CustomAction(id)),
    })
    .expect("the action resolves");
}

fn press(laid: &LaidOut, activator: &SingleActivator) {
    let manager = laid.focus_manager();
    for state in [KeyState::Down(KeyPress::First), KeyState::Up] {
        let event = KeyEvent::new(
            state,
            activator.trigger().clone(),
            Code::Unidentified,
            EventTime::from_nanos(0),
        )
        .with_modifiers(activator.modifiers());
        let _ = manager.dispatch_key_event(&event);
    }
}

fn focus_row_and_press_f5(laid: &mut LaidOut) {
    for _ in 0..16 {
        press(laid, &SingleActivator::named(NamedKey::Tab));
        laid.pump();
        let in_row = laid.a11y_tree().and_then(|tree| {
            tree.focus().map(|node| {
                node.raw()
                    .custom_actions()
                    .iter()
                    .any(|action| action.description == LABEL)
            })
        });
        if in_row == Some(true) {
            press(laid, &SingleActivator::named(NamedKey::F5));
            return;
        }
    }
    panic!("Tab never reached the refresh row");
}
