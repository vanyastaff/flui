//! Mounted drawer behavior through public handles, pointer input and painting.
//!
//! A drag is one touch contact the window's driver lease holds between steps,
//! so a test reads the drawer mid-drag and lifts or cancels the contact later.
//! The window takes input at its frame boundaries, so a contact's samples are
//! a frame ([`FRAME`]) apart and a drag's speed is its step per frame; the
//! drawer's settle reads that velocity. A drawer opens by a button that calls
//! its handle, as an application's menu button does. The panel is read from
//! the frame: its painted rect in the draw list, its `Material` surface (the
//! `RenderPhysicalModel` of elevation 1) and the scrim (the
//! `RenderDecoratedBox`) among the frame's render objects.
//!
//! Two tests stay on the widget harness, each doc naming the read the
//! scenario tester lacks: the release of the drawer's ticker registration at
//! unmount, and the build work of the frame that delivers a pointer move.

use crate::common;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use common::{lay_out_animated, tight};
use flui_material::{
    Drawer, DrawerHandle, InputDecoration, Scaffold, ScaffoldScope, TextButton, TextField, Theme,
    ThemeData,
};
use flui_objects::{RenderDecoratedBox, RenderPhysicalModel};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::locator::Locator;
use flui_protocol::wire;
use flui_rendering::layout::Mounted;
use flui_sdk::animation::Vsync;
use flui_sdk::interaction::FocusNode;
use flui_sdk::painting::DrawOp;
use flui_sdk::painting::styling::Color;
use flui_sdk::rendering::objects::{CrossAxisAlignment, MainAxisSize};
use flui_sdk::view::environment::VsyncScope;
use flui_sdk::view::environment::{MediaQuery, MediaQueryData};
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    Column, Focus, GestureDetector, SizedBox, Text, TextEditingController, WidgetsApp,
};
use flui_testing::frame::RenderGeometry;
use flui_testing::scenario::gesture::{Pointer, tap_at};
use flui_testing::scenario::{
    FRAME, Find, HeldPointer, TestError, TestWindow, Tester, WindowSpec, find, matcher,
};

#[derive(Clone, StatelessView)]
struct DrawerFlingProfile {
    provider: flui_sdk::interaction::GestureSettingsProvider,
    child: flui_sdk::view::BoxedView,
}

impl StatelessView for DrawerFlingProfile {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        flui_sdk::view::environment::GestureArenaScope::new(
            flui_sdk::view::environment::GestureArenaScope::of(ctx),
            self.child.clone(),
        )
        .settings(self.provider.clone())
    }
}

/// `view` in a `width` x `height` window.
fn mount(view: impl View, width: u32, height: u32) -> Tester {
    Tester::mount_in(view, TestWindow::new(WindowSpec::new(width, height)))
}

/// `scaffold` under the light theme.
fn light(scaffold: Scaffold) -> Theme {
    Theme::new(ThemeData::light(), scaffold)
}

/// The touch contact of the tests.
fn finger() -> HeldPointer {
    HeldPointer::touch()
}

/// The contact's move to `(x, y)`, its press there and its moves through `xs` along `y`, each
/// a zero-duration report.
fn pressed_path((x, y): (f64, f64), xs: &[f64]) -> Pointer {
    xs.iter().fold(
        finger().path(LogicalPoint::new(x, y)).down(),
        |path, &to| path.move_to(LogicalPoint::new(to, y), Duration::ZERO),
    )
}

/// The contact goes down at `(x, y)` and moves through `xs` along `y`, and stays down.
fn press_and_move(t: &mut Tester, at: (f64, f64), xs: &[f64]) {
    finger().play(t, pressed_path(at, xs));
}

/// [`press_and_move`], then the contact lifts at the last sample, in one step so the release
/// follows that sample.
fn stroke(t: &mut Tester, at: (f64, f64), xs: &[f64]) {
    finger().play(t, pressed_path(at, xs).up());
}

/// The held contact moves through `xs` along `y` in one step, each a zero-duration report.
fn move_through(t: &mut Tester, xs: &[f64], y: f64) {
    let Some((&first, rest)) = xs.split_first() else {
        return;
    };
    let path = rest
        .iter()
        .fold(finger().path(LogicalPoint::new(first, y)), |path, &to| {
            path.move_to(LogicalPoint::new(to, y), Duration::ZERO)
        });
    finger().play(t, path);
}

/// The left edge, in the window, of the rect painted in `color`.
fn painted_x(t: &mut Tester, color: Color) -> f64 {
    let rects = t.frame().draw_list().rects_of(color);
    rects
        .first()
        .expect("the authored rectangle is painted")
        .left()
}

/// The mounted drawer surfaces: a drawer's `Material` is the physical shape
/// of elevation 1.
fn drawer_panels(t: &mut Tester) -> Vec<RenderGeometry> {
    t.frame()
        .read_all::<Mounted<RenderPhysicalModel>, f64>(|surface| {
            surface.configuration().elevation()
        })
        .into_iter()
        .filter(|(_, elevation)| *elevation == 1.0)
        .map(|(panel, _)| panel)
        .collect()
}

/// Whether the scrim, the one decorated box these scaffolds mount, is up.
fn scrim_mounted(t: &mut Tester) -> bool {
    !t.frame()
        .render_all::<Mounted<RenderDecoratedBox>>()
        .is_empty()
}

/// The one mounted panel is `expected` wide and lies inside the `viewport`
/// wide window.
fn assert_drawer_panel_width(t: &mut Tester, expected: f64, viewport: f64) {
    let panels = drawer_panels(t);
    assert_eq!(panels.len(), 1, "one actual mounted drawer surface");
    let rect = panels[0].rect().expect("the panel is laid out");
    assert_eq!(rect.width(), expected);
    assert!(
        rect.left() >= -1e-9,
        "settled panel begins inside the viewport"
    );
    assert!(rect.left() + expected <= viewport + 1e-9);
}

pub fn drawer_settling_uses_the_captured_fling_profile() {
    drawer_settling_uses_profile(false);
}

pub fn open_drawer_settling_uses_the_captured_fling_profile() {
    drawer_settling_uses_profile(true);
}

/// A drawer released mid-drag keeps the finger's speed: on the frame that
/// delivers the release the panel shows exactly the finger's travel, and it
/// then moves at the speed the finger had.
pub fn a_drawer_release_keeps_finger_speed() {
    use flui_sdk::foundation::TextDirection::{Ltr, Rtl};
    use flui_sdk::widgets::{ColoredBox, Directionality};
    let color = Color::rgb(17, 83, 149);
    // A right-to-left start drawer opens from the right and an end drawer
    // from the left: the drag follows the finger and the fling keeps its
    // speed, mirrored.
    for (configured, viewport, end, direction) in [
        (150.0, 400, false, Ltr),
        (1200.0, 1320, false, Ltr),
        (304.0, 100, false, Ltr),
        (150.0, 400, true, Ltr),
        (1200.0, 1320, true, Ltr),
        (150.0, 400, false, Rtl),
        (150.0, 400, true, Rtl),
    ] {
        let drawer = Drawer::new()
            .width(configured)
            .child(SizedBox::height(400.0).child(ColoredBox::new(color)));
        let scaffold = if end {
            Scaffold::new().end_drawer(drawer)
        } else {
            Scaffold::new().drawer(drawer)
        };
        let mut t = mount(
            Directionality::new(direction, light(scaffold)),
            viewport,
            400,
        );
        let from_right = end != (direction == Rtl);
        let sign = if from_right { -1.0 } else { 1.0 };
        let start = if from_right {
            f64::from(viewport) - 5.0
        } else {
            5.0
        };
        let xs: Vec<f64> = (1..=5)
            .map(|i| start + sign * 15.0 * f64::from(i))
            .collect();
        // The release follows the last move at once, as a lifted finger's does.
        stroke(&mut t, (start, 200.0), &xs);
        // The finger travelled 75; the panel shows that much of itself.
        let panel = configured.min(f64::from(viewport));
        let seam = if from_right {
            f64::from(viewport) - 75.0
        } else {
            75.0 - panel
        };
        assert!(
            (painted_x(&mut t, color) - seam).abs() < 1e-9,
            "the release leaves the panel where the finger did"
        );
        let step = Duration::from_micros(100);
        let mut samples = Vec::new();
        for _ in 0..3 {
            t.pump_for(step);
            samples.push(painted_x(&mut t, color));
        }
        let pair = samples
            .windows(2)
            .find(|pair| pair[1] != pair[0])
            .expect("the drawer moves after release");
        let speed = (pair[1] - pair[0]) / step.as_secs_f64();
        // 15 px a frame.
        let finger = sign * 15.0 / FRAME.as_secs_f64();
        assert!(
            (speed - finger).abs() < finger.abs() / 10.0,
            "configured {configured}, viewport {viewport}, end {end}, {direction:?}: \
             painted speed {speed}, the finger's {finger}"
        );
        t.finish();
    }
}

/// While the start drawer closes and the end drawer opens, the incoming
/// drawer's scrim covers the outgoing panel: a tap on a point the outgoing
/// panel still paints reaches the scrim, which closes the incoming drawer.
/// The end drawer opens by a button in the start panel, which opens it over
/// the closing start drawer as the handle does.
pub fn incoming_end_drawer_scrim_covers_the_outgoing_start_panel() {
    use flui_sdk::widgets::{ColoredBox, Semantics};

    let slot = Rc::new(RefCell::new(None));
    let taps = Rc::new(std::cell::Cell::new(0));
    let tapped = Rc::clone(&taps);
    let start_marker = Color::rgb(31, 79, 127);
    let end_marker = Color::rgb(173, 43, 89);
    let scaffold = Scaffold::new()
        .drawer(
            // The start panel holds the button that opens the end drawer.
            Drawer::new().width(150.0).child(
                Column::new(vec![
                    OpenButton {
                        label: FILTERS,
                        end: true,
                    }
                    .boxed(),
                    // Below the button, to the panel's foot.
                    SizedBox::height(352.0)
                        .child(
                            Semantics::new().label("Start panel").child(
                                GestureDetector::new()
                                    .on_tap(move |_| tapped.set(tapped.get() + 1))
                                    .child(ColoredBox::new(start_marker)),
                            ),
                        )
                        .boxed(),
                ])
                .cross_axis_alignment(CrossAxisAlignment::Stretch),
            ),
        )
        .end_drawer(
            Drawer::new()
                .width(150.0)
                .child(SizedBox::height(400.0).child(ColoredBox::new(end_marker))),
        )
        .body(HandleProbe {
            slot: Rc::clone(&slot),
        });
    let mut t = mount(light(scaffold), 400, 400);
    let handle = slot.borrow().clone().expect("mounted drawer handle");
    open(&mut t, false);
    t.settle();
    t.perform(&tap_at(LogicalPoint::new(20.0, 200.0)));
    assert_eq!(taps.get(), 1, "the open start panel receives this point");

    t.tap(&find::button(FILTERS));
    t.pump();
    t.pump();
    let start_x = painted_x(&mut t, start_marker);
    let end_x = painted_x(&mut t, end_marker);
    assert!(
        start_x < 0.0 && start_x + 150.0 > 20.0,
        "the outgoing start panel still covers the tested point: {start_x}"
    );
    assert!(
        (250.0..400.0).contains(&end_x),
        "the incoming end panel is not settled: {end_x}"
    );
    assert!(handle.is_end_drawer_open());
    t.perform(&tap_at(LogicalPoint::new(20.0, 200.0)));
    assert_eq!(
        taps.get(),
        1,
        "the incoming scrim intercepts the still-visible outgoing panel"
    );
    assert!(
        !handle.is_end_drawer_open(),
        "the same tap closes the incoming drawer"
    );
    t.finish();
}

fn drawer_settling_uses_profile(initially_open: bool) {
    for (min, max) in [(50.0, 100.0), (5000.0, 5000.0)] {
        let profile = |min, max| {
            flui_sdk::interaction::GestureSettings::default()
                .try_with_fling_velocity(min, max)
                .expect("valid fling range")
        };
        let source = flui_interaction::gesture::GestureSettingsSource::new(profile(min, max));
        let slot = Rc::new(RefCell::new(None));
        let probe = HandleProbe {
            slot: Rc::clone(&slot),
        };
        let mut t = mount(
            DrawerFlingProfile {
                provider: source.provider(),
                child: light(Scaffold::new().drawer(Drawer::new()).body(probe)).boxed(),
            },
            400,
            800,
        );
        let handle = slot.borrow().clone().expect("mounted drawer handle");
        if initially_open {
            open(&mut t, false);
            t.settle();
        }
        for attempt in 0..2 {
            let start = if initially_open { 250.0 } else { 5.0 };
            let direction = if initially_open { -1.0 } else { 1.0 };
            let xs: Vec<f64> = [20.0, 40.0, 60.0, 80.0, 100.0]
                .map(|distance| start + direction * distance)
                .to_vec();
            press_and_move(&mut t, (start, 400.0), &xs);
            if attempt == 0 {
                source.replace(profile(50.0, 2000.0));
            }
            finger().release(&mut t);
            t.settle();
            let expected = if attempt == 0 {
                initially_open
            } else {
                !initially_open
            };
            assert_eq!(
                handle.is_drawer_open(),
                expected,
                "edge/panel {initially_open}: the admitted range suppresses old velocity, then the next contact recovers"
            );
            assert_eq!(
                drawer_panels(&mut t).len(),
                usize::from(expected),
                "settled panel geometry agrees"
            );
        }
        t.finish();
    }
}

/// Captures the ambient [`DrawerHandle`] into `slot` on every build, so a
/// test reads the drawers' state through the handle an application gets from
/// [`ScaffoldScope::of`], and shows the buttons [`open`] taps.
#[derive(Clone, StatelessView)]
struct HandleProbe {
    slot: Rc<RefCell<Option<DrawerHandle>>>,
}

impl StatelessView for HandleProbe {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let _prev = self.slot.borrow_mut().replace(ScaffoldScope::of(ctx));
        Column::new(vec![
            OpenButton {
                label: MENU,
                end: false,
            }
            .boxed(),
            OpenButton {
                label: END_MENU,
                end: true,
            }
            .boxed(),
        ])
        .main_axis_size(MainAxisSize::Min)
        .cross_axis_alignment(CrossAxisAlignment::Start)
    }
}

/// The button that opens the start drawer.
const MENU: &str = "Menu";
/// The button that opens the end drawer from the body.
const END_MENU: &str = "End menu";
/// The button in the start panel that opens the end drawer.
const FILTERS: &str = "Filters";

/// A button that opens the scaffold's start drawer, or its end drawer when
/// `end`, as an application's menu button does: the drawers resolve their
/// state on the owner's turn an input runs on.
#[derive(Clone, StatelessView)]
struct OpenButton {
    label: &'static str,
    end: bool,
}

impl StatelessView for OpenButton {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let handle = ScaffoldScope::of(ctx);
        let end = self.end;
        TextButton::new(Text::new(self.label)).on_pressed(move |_ctx| {
            if end {
                handle.open_end_drawer();
            } else {
                handle.open_drawer();
            }
        })
    }
}

/// Opens the start drawer, or the end drawer when `end`, by its button.
fn open(t: &mut Tester, end: bool) {
    t.tap(&find::button(if end { END_MENU } else { MENU }));
}

/// The scrim is a tappable `ColoredBox` (`RenderDecoratedBox`) that closes
/// the drawer on tap (`drawerBarrierDismissible`, default `true`), and stays
/// gone once the close fling settles — not just reported as closed via
/// [`DrawerHandle::is_drawer_open`], but actually unmounted, so a stale
/// alpha-0 scrim can never sit there eating every body tap after the drawer
/// visually looks closed.
///
/// Red-check: give the open panel's scrim detector no `on_tap` (the scrim
/// mounts, and the tap leaves the drawer open).
/// ```diff
/// src/drawer.rs
/// -        scrim_detector = scrim_detector.on_tap(move |_ctx| close_core.close());
/// +        let _ = close_core;
/// ```
pub fn scrim_mounts_when_open_and_a_tap_closes_the_drawer() {
    let handle_slot: Rc<RefCell<Option<DrawerHandle>>> = Rc::new(RefCell::new(None));
    let probe = HandleProbe {
        slot: Rc::clone(&handle_slot),
    };
    let mut t = mount(
        light(
            Scaffold::new()
                .drawer(Drawer::new())
                // Exercise an explicitly widened edge activation region.
                .drawer_edge_drag_width(400.0)
                .body(probe),
        ),
        400,
        800,
    );
    let handle = handle_slot
        .borrow()
        .clone()
        .expect("HandleProbe captures the handle on its first build");

    // Open via a full-width drag past the fling-free threshold (value > 0.5).
    // Two moves: the first crosses the recognizer's slop, the second
    // carries the value well past 0.5 so `_settle` opens regardless of
    // the velocity the samples give.
    stroke(&mut t, (5.0, 400.0), &[30.0, 395.0]);
    t.settle();

    assert!(
        scrim_mounted(&mut t),
        "the scrim must mount once the drawer is open"
    );
    assert!(
        handle.is_drawer_open(),
        "settling the open drag must report the drawer open"
    );

    // Tap the scrim, away from the panel itself (panel occupies the left
    // `width` pixels once open; tap near the right edge, clear of it).
    t.perform(&tap_at(LogicalPoint::new(390.0, 400.0)));

    assert!(
        !handle.is_drawer_open(),
        "the scrim tap must call close(), which reports the drawer closed immediately \
         (before any fling animation runs)"
    );

    t.settle();
    assert!(
        !scrim_mounted(&mut t),
        "once the close fling actually settles, the scrim must unmount — a stuck, \
         alpha-0-but-still-hit-testable scrim would otherwise eat every body tap forever"
    );
    t.finish();
}

/// The settle logic's two branches disagree here, which is the whole point:
/// the drag is released **below** the halfway mark, so the position branch
/// would close the drawer, while a qualifying opening velocity flings it
/// open. Velocity is checked first, so open is the correct outcome — and
/// observing it proves the release velocity the samples carry reaches the
/// recognizer.
///
/// Every other drag test in this file releases *past* 0.5, where both
/// branches agree and the measured velocity is unobservable.
///
/// Red-check: pass `settle` a zero velocity on release (the position decides,
/// and the drawer closes instead).
/// ```diff
/// src/drawer.rs
/// -                                details.fling_velocity().pixels_per_second.dx
/// +                                0.0
/// ```
pub fn a_fast_release_below_halfway_flings_the_drawer_open_rather_than_snapping_shut() {
    let handle_slot: Rc<RefCell<Option<DrawerHandle>>> = Rc::new(RefCell::new(None));
    let probe = HandleProbe {
        slot: Rc::clone(&handle_slot),
    };

    let mut t = mount(
        light(
            Scaffold::new()
                .drawer(Drawer::new())
                // Exercise an explicitly widened edge activation region.
                .drawer_edge_drag_width(400.0)
                .body(probe),
        ),
        400,
        800,
    );
    let handle = handle_slot
        .borrow()
        .clone()
        .expect("HandleProbe captures the handle on its first build");

    // Three moves so the least-squares fit gets its `MIN_SAMPLE_SIZE` (3)
    // samples; the first also spends the recognizer's slop. The last lands at
    // position branch snaps on. At 30 px a frame the release velocity is
    // about 1900 px/s, far above the drawer's 365 px/s
    // `_kMinFlingVelocity`.
    stroke(&mut t, (5.0, 400.0), &[40.0, 70.0, 100.0]);
    t.settle();

    assert!(
        handle.is_drawer_open(),
        "a fast opening release must fling the drawer open even though it was \
         let go below halfway; reporting closed means the release velocity \
         reaching `_settle` was zero"
    );
    t.finish();
}

pub fn cancelled_fast_edge_drag_settles_closed_below_halfway() {
    cancelled_fast_drag_settles_by_position(false);
}

pub fn cancelled_fast_panel_drag_settles_open_above_halfway() {
    cancelled_fast_drag_settles_by_position(true);
}

fn cancelled_fast_drag_settles_by_position(initially_open: bool) {
    let handle_slot = Rc::new(RefCell::new(None));
    let probe = HandleProbe {
        slot: Rc::clone(&handle_slot),
    };
    let mut t = mount(
        light(Scaffold::new().drawer(Drawer::new()).body(probe)),
        400,
        800,
    );
    let handle = handle_slot
        .borrow()
        .clone()
        .expect("drawer handle captured");
    let (start, xs) = if initially_open {
        open(&mut t, false);
        t.settle();
        assert!(handle.is_drawer_open());
        (250.0, [215.0, 185.0, 155.0])
    } else {
        (5.0, [40.0, 70.0, 100.0])
    };
    press_and_move(&mut t, (start, 400.0), &xs);
    finger().cancel(&mut t);
    t.settle();
    assert_eq!(
        handle.is_drawer_open(),
        initially_open,
        "cancellation must settle from position instead of the last fast movement"
    );
    assert_eq!(
        scrim_mounted(&mut t),
        initially_open,
        "the settled scrim must agree with the drawer's open state"
    );

    // A fresh completed gesture must still use its measured velocity and
    // settle to the opposite endpoint after cancellation cleared the contact.
    stroke(&mut t, (start, 400.0), &xs);
    t.settle();
    assert_eq!(
        handle.is_drawer_open(),
        !initially_open,
        "a completed gesture after cancellation must still commit its release"
    );
    assert_eq!(
        scrim_mounted(&mut t),
        !initially_open,
        "the recovered gesture must settle the visible drawer too"
    );
    t.finish();
}

fn constrained_drawer_drag(end: bool, viewport: u32, configured: f64, travel: f64) {
    let slot = Rc::new(RefCell::new(None));
    let probe = HandleProbe {
        slot: Rc::clone(&slot),
    };
    let drawer = Drawer::new()
        .width(configured)
        .child(SizedBox::new(1.0, 800.0));
    let scaffold = if end {
        Scaffold::new().end_drawer(drawer).body(probe)
    } else {
        Scaffold::new().drawer(drawer).body(probe)
    };
    let mut t = mount(light(scaffold), viewport, 800);
    let width = f64::from(viewport);
    let handle = slot.borrow().clone().expect("mounted drawer handle");
    let x = |distance: f64| if end { width - distance } else { distance };
    let xs = [travel.min(40.0), travel * 0.8, travel].map(x);
    press_and_move(&mut t, (x(5.0), 400.0), &xs);
    finger().cancel(&mut t);
    t.settle();
    assert!(
        if end {
            handle.is_end_drawer_open()
        } else {
            handle.is_drawer_open()
        },
        "cancel settles beyond half of the actual constrained panel"
    );
    assert_drawer_panel_width(&mut t, configured.min(width), width);
    let xs = [travel - 35.0, travel * 0.3, 5.0].map(x);
    press_and_move(&mut t, (x(travel), 400.0), &xs);
    finger().cancel(&mut t);
    t.settle();
    assert!(
        !if end {
            handle.is_end_drawer_open()
        } else {
            handle.is_drawer_open()
        },
        "reverse cancelled contact settles closed"
    );
    assert_eq!(drawer_panels(&mut t).len(), 0);
    open(&mut t, end);
    t.settle();
    assert_drawer_panel_width(&mut t, configured.min(width), width);
    t.finish();
}

pub fn narrow_start_drawer_cancel_uses_its_actual_panel_extent() {
    constrained_drawer_drag(false, 100, 304.0, 95.0);
}

pub fn narrow_end_drawer_cancel_uses_its_actual_panel_extent() {
    constrained_drawer_drag(true, 100, 304.0, 95.0);
}

pub fn smaller_configured_drawer_keeps_its_declared_panel_extent() {
    constrained_drawer_drag(false, 100, 50.0, 95.0);
}

pub fn ordinary_drawer_keeps_its_configured_extent_in_a_wider_viewport() {
    constrained_drawer_drag(false, 400, 304.0, 250.0);
}

fn resizable_drawer_tree(width: f64, slot: Rc<RefCell<Option<DrawerHandle>>>) -> impl View {
    Theme::new(
        ThemeData::light(),
        flui_sdk::widgets::Align::new(flui_sdk::painting::Alignment::CENTER_LEFT).child(
            SizedBox::new(width, 800.0).child(
                Scaffold::new()
                    .drawer(Drawer::new())
                    .body(HandleProbe { slot }),
            ),
        ),
    )
}

pub fn retained_drawer_recomputes_its_extent_after_a_collapsed_resize() {
    let slot = Rc::new(RefCell::new(None));
    let mut t = mount(resizable_drawer_tree(400.0, Rc::clone(&slot)), 400, 800);
    let handle = slot.borrow().clone().expect("mounted drawer handle");
    // Keep a captured contact alive while its panel's available width collapses.
    press_and_move(&mut t, (5.0, 400.0), &[]);
    t.replace_root(resizable_drawer_tree(0.0, Rc::clone(&slot)));
    move_through(&mut t, &[40.0, 95.0], 400.0);
    finger().cancel(&mut t);
    t.settle();
    assert!(!handle.is_drawer_open());
    t.replace_root(resizable_drawer_tree(100.0, slot));
    press_and_move(&mut t, (5.0, 400.0), &[40.0, 70.0, 95.0]);
    finger().cancel(&mut t);
    t.settle();
    assert!(
        handle.is_drawer_open(),
        "same retained handle observes resized drag"
    );
    assert_drawer_panel_width(&mut t, 100.0, 400.0);
    t.finish();
}

/// An open drawer closes without the swipe by the button its scrim is, and that button says nothing of a gesture inside
/// the panel: a card dragged there has no other way. A drawer whose scrim does not close it leaves the swipe the one way.
pub fn a_drawer_closes_without_its_swipe_by_the_button_its_scrim_is() {
    use flui_protocol::audit::AuditRule;
    use flui_sdk::widgets::{DragSlot, GestureDetector, Text};

    let slot = Rc::new(RefCell::new(None));
    let card = GestureDetector::new()
        .drag(DragSlot::horizontal().on_update(|_, _| {}))
        .child(Text::new("Card"));
    let page = light(
        Scaffold::new()
            .drawer(Drawer::new().child(card))
            .body(HandleProbe {
                slot: Rc::clone(&slot),
            }),
    );
    let mut t = mount(page, 400, 800);
    let handle = slot.borrow().clone().expect("mounted drawer handle");
    open(&mut t, false);
    t.settle();
    assert!(handle.is_drawer_open());
    let Err(TestError::AuditFailed { report, .. }) = t.try_audit(&[AuditRule::NoAlternative])
    else {
        panic!("the card is dragged and offers nothing");
    };
    let found: Vec<&str> = report
        .findings
        .iter()
        .map(|finding| finding.detail.as_str())
        .collect();
    assert!(
        matches!(*found, [one] if one.contains("\"Card\" takes a horizontal drag")),
        "the card alone is found, not the panel's own drag: {found:#?}"
    );
    let names: Vec<String> = t
        .snapshot()
        .nodes
        .iter()
        .filter_map(|node| node.node().name.clone())
        .collect();
    let place = |name: &str| names.iter().position(|read| read == name);
    assert!(
        place("Card").is_some() && place("Card") < place("Dismiss"),
        "a reader meets the panel before the scrim: {names:?}"
    );
    t.semantics_action(&find::button("Dismiss"), wire::ActionName::Invoke);
    t.settle();
    assert!(!handle.is_drawer_open());
    t.finish();

    let held = flui_material::DrawerController::new(
        flui_sdk::view::GlobalKey::new(),
        flui_material::DrawerAlignment::Start,
        Drawer::new(),
    )
    .is_open(true)
    .barrier_dismissible(false);
    let mut t = mount(Theme::new(ThemeData::light(), held), 400, 800);
    t.expect_finding(AuditRule::NoAlternative, "only the swipe closes it");
    t.finish();
}

/// A drawer resolves its reading edge against the ambient direction: a
/// right-to-left start drawer's closed edge strip is on the right and widens by
/// the right safe-area inset, its panel rounds the corners facing the interior
/// (the left ones), and a direction flip while it is open moves the panel to
/// the other side at the same progress, rounding the other corners.
pub fn a_drawer_mirrors_its_strip_inset_and_corners_with_the_reading_direction() {
    use flui_sdk::foundation::TextDirection::{self, Ltr, Rtl};
    use flui_sdk::geometry::{EdgeInsets, Point, RRect};
    use flui_sdk::widgets::Directionality;

    // The panel's fill: the outline of its `Material`, in its own coordinates.
    fn panel_outline(t: &mut Tester, fill: Color) -> RRect {
        t.frame()
            .draw_list()
            .iter()
            .find_map(|command| match &command.op {
                DrawOp::RRect { rrect, paint } if paint.color == fill => {
                    Some(*command.payload(*rrect))
                }
                _ => None,
            })
            .expect("the open panel paints its Material's outline")
    }
    // Which corners of the 304 x 400 panel the outline rounds off: top left,
    // top right, bottom right, bottom left.
    fn rounded_corners(outline: RRect) -> [bool; 4] {
        [(1.0, 1.0), (303.0, 1.0), (303.0, 399.0), (1.0, 399.0)]
            .map(|(x, y)| !outline.contains(Point::new(x, y)))
    }
    // The window, with a safe area of `insets`.
    fn window(insets: EdgeInsets) -> TestWindow {
        TestWindow::new(WindowSpec::new(400, 400).safe_area(insets))
    }
    // A panel flush with the right side faces the interior with its left
    // corners, one flush with the left side with its right corners.
    const FACING_LEFT: [bool; 4] = [true, false, false, true];
    const FACING_RIGHT: [bool; 4] = [false, true, true, false];

    // The subtree below the `Directionality` is preserved across
    // replacements, so a flip reaches the drawer only through its
    // dependencies.
    let tree = |direction: TextDirection, slot: Rc<RefCell<Option<DrawerHandle>>>| {
        Directionality::new(
            direction,
            crate::rebuild_exactness::StaticChild {
                inner: light(
                    Scaffold::new()
                        .drawer(Drawer::new().child(SizedBox::height(400.0)))
                        .body(HandleProbe { slot }),
                )
                .boxed(),
            },
        )
    };
    let fill = ThemeData::light().color_scheme.surface_container_low;
    let slot = Rc::new(RefCell::new(None));
    // Right inset 40, left inset 0.
    let mut t = Tester::mount_in(
        tree(Rtl, Rc::clone(&slot)),
        window(EdgeInsets::new(0.0, 40.0, 0.0, 0.0)),
    );
    let handle = slot.borrow().clone().expect("mounted drawer handle");

    // 50 from the right edge: inside the strip of 20 plus the right inset,
    // outside one that took the left inset. A leftward drag opens it.
    stroke(&mut t, (350.0, 200.0), &[300.0, 200.0, 100.0]);
    t.settle();
    assert!(
        handle.is_drawer_open(),
        "a leftward drag from the right inset opens it"
    );
    let panel = drawer_panels(&mut t)[0].rect().expect("laid out");
    assert_eq!(panel.left(), 400.0 - 304.0, "flush with the right side");
    assert_eq!(
        rounded_corners(panel_outline(&mut t, fill)),
        FACING_LEFT,
        "rounded toward the interior, on the left"
    );

    t.replace_root(tree(Ltr, Rc::clone(&slot)));
    t.pump();
    assert!(handle.is_drawer_open(), "a flip keeps the drawer open");
    let panel = drawer_panels(&mut t)[0].rect().expect("laid out");
    assert_eq!(panel.left(), 0.0, "flush with the left side");
    assert_eq!(
        rounded_corners(panel_outline(&mut t, fill)),
        FACING_RIGHT,
        "rounded toward the interior, on the right"
    );
    t.finish();

    // A controller outside a scaffold, under a preserved subtree: nothing
    // above it rebuilds its `Drawer`, so the corners flip only because the
    // drawer depends on the side its controller publishes.
    let controller = |direction: TextDirection| {
        Directionality::new(
            direction,
            crate::rebuild_exactness::StaticChild {
                inner: Theme::new(
                    ThemeData::light(),
                    flui_material::DrawerController::new(
                        flui_sdk::view::GlobalKey::new(),
                        flui_material::DrawerAlignment::Start,
                        Drawer::new().child(SizedBox::height(400.0)),
                    )
                    .is_open(true),
                )
                .boxed(),
            },
        )
    };
    let mut t = mount(controller(Ltr), 400, 400);
    assert_eq!(rounded_corners(panel_outline(&mut t, fill)), FACING_RIGHT);
    t.replace_root(controller(Rtl));
    assert_eq!(
        rounded_corners(panel_outline(&mut t, fill)),
        FACING_LEFT,
        "a standalone controller's drawer follows the flip"
    );
    t.finish();

    // A drawer with no controller above it is a start drawer: rounded toward
    // the interior from the reading start, and, under a preserved subtree, a
    // flip reaches it through its own dependency on the direction.
    let bare = |direction: TextDirection| {
        Directionality::new(
            direction,
            crate::rebuild_exactness::StaticChild {
                inner: Theme::new(
                    ThemeData::light(),
                    flui_sdk::widgets::Align::new(flui_sdk::painting::Alignment::TOP_LEFT)
                        .child(Drawer::new().child(SizedBox::height(400.0))),
                )
                .boxed(),
            },
        )
    };
    let mut t = mount(bare(Ltr), 400, 400);
    assert_eq!(rounded_corners(panel_outline(&mut t, fill)), FACING_RIGHT);
    t.replace_root(bare(Rtl));
    assert_eq!(
        rounded_corners(panel_outline(&mut t, fill)),
        FACING_LEFT,
        "a drawer outside a controller follows the flip"
    );
    t.finish();

    // A drawer flush with the left side (left-to-right start, right-to-left
    // end) widens its strip by the left inset: 50 from the left edge is inside
    // 20 plus 40, and a rightward drag opens it.
    for (direction, end) in [(Ltr, false), (Rtl, true)] {
        let slot = Rc::new(RefCell::new(None));
        let drawer = Drawer::new().child(SizedBox::height(400.0));
        let scaffold = if end {
            Scaffold::new().end_drawer(drawer)
        } else {
            Scaffold::new().drawer(drawer)
        };
        // Left inset 40, right inset 0.
        let mut t = Tester::mount_in(
            Directionality::new(
                direction,
                light(scaffold.body(HandleProbe {
                    slot: Rc::clone(&slot),
                })),
            ),
            window(EdgeInsets::new(0.0, 0.0, 0.0, 40.0)),
        );
        let handle = slot.borrow().clone().expect("mounted drawer handle");
        stroke(&mut t, (50.0, 200.0), &[100.0, 200.0, 300.0]);
        t.settle();
        let opened = if end {
            handle.is_end_drawer_open()
        } else {
            handle.is_drawer_open()
        };
        assert!(
            opened,
            "{direction:?}, end {end}: a rightward drag from the left inset opens it"
        );
        t.finish();
    }
}

/// A direction flip in the middle of a drag keeps the drawer's progress and
/// moves it to the other side, and the contact's next move is signed by the
/// new side: toward the interior from the left now opens it further.
pub fn a_direction_flip_mid_drag_keeps_progress_and_signs_the_next_move_by_the_new_side() {
    use flui_sdk::foundation::TextDirection::{self, Ltr, Rtl};
    use flui_sdk::widgets::{ColoredBox, Directionality};

    let color = Color::rgb(17, 83, 149);
    let tree = |direction: TextDirection| {
        Directionality::new(
            direction,
            crate::rebuild_exactness::StaticChild {
                inner: light(Scaffold::new().drawer(
                    Drawer::new().child(SizedBox::height(400.0).child(ColoredBox::new(color))),
                ))
                .boxed(),
            },
        )
    };
    let mut t = mount(tree(Rtl), 400, 400);

    // A right-to-left start drawer opens leftward from the right edge: 152
    // of 304 shown.
    press_and_move(&mut t, (395.0, 200.0), &[365.0, 335.0, 305.0, 275.0, 243.0]);
    let shown_from_right = 400.0 - painted_x(&mut t, color);
    assert!(
        shown_from_right > 100.0 && shown_from_right < 200.0,
        "mid-drag: {shown_from_right} shown"
    );

    t.replace_root(tree(Ltr));
    t.pump();
    let shown_from_left = painted_x(&mut t, color) + 304.0;
    assert!(
        (shown_from_left - shown_from_right).abs() < 1e-6,
        "the flip keeps progress: {shown_from_right} shown from the right, \
         {shown_from_left} from the left"
    );

    move_through(&mut t, &[273.0], 200.0);
    t.pump();
    assert!(
        (painted_x(&mut t, color) + 304.0 - (shown_from_left + 30.0)).abs() < 1e-6,
        "a rightward move opens the now-left drawer by its distance"
    );
    finger().cancel(&mut t);
    t.finish();
}

/// A drawer removed from the scaffold while open takes its open state with
/// it: the handle reports no open drawer, and a drawer configured again
/// starts closed, with no scrim over the body.
pub fn a_drawer_removed_while_open_comes_back_closed() {
    let handle_slot: Rc<RefCell<Option<DrawerHandle>>> = Rc::new(RefCell::new(None));
    let probe = HandleProbe {
        slot: Rc::clone(&handle_slot),
    };
    let with_drawer = || light(Scaffold::new().drawer(Drawer::new()).body(probe.clone()));
    let mut t = mount(with_drawer(), 400, 800);
    let handle = handle_slot
        .borrow()
        .clone()
        .expect("HandleProbe captures the handle on its first build");
    open(&mut t, false);
    t.settle();
    assert!(handle.is_drawer_open(), "the drawer opened");

    t.replace_root(light(Scaffold::new().body(probe.clone())));
    t.pump();
    assert!(!handle.has_drawer(), "the drawer is no longer configured");
    assert!(
        !handle.is_drawer_open(),
        "a scaffold without a drawer has no open drawer"
    );

    t.replace_root(with_drawer());
    t.settle();
    assert!(handle.has_drawer());
    assert!(
        !handle.is_drawer_open(),
        "a drawer configured again starts closed"
    );
    assert!(
        !scrim_mounted(&mut t),
        "no scrim covers the body of a scaffold whose drawer came back"
    );
    t.finish();
}

/// A drawer opened by its handle and then dragged past halfway toward closed
/// reports itself closed the moment it crosses, and never reports open a
/// second time on the way.
pub fn dragging_an_opened_drawer_past_halfway_reports_it_closed() {
    let handle_slot: Rc<RefCell<Option<DrawerHandle>>> = Rc::new(RefCell::new(None));
    let reports: Rc<RefCell<Vec<bool>>> = Rc::new(RefCell::new(Vec::new()));
    let probe = HandleProbe {
        slot: Rc::clone(&handle_slot),
    };
    let record = Rc::clone(&reports);
    let mut t = mount(
        light(
            Scaffold::new()
                .drawer(Drawer::new())
                .on_drawer_changed(move |_ctx, opened| record.borrow_mut().push(opened))
                .body(probe),
        ),
        400,
        800,
    );
    let handle = handle_slot
        .borrow()
        .clone()
        .expect("HandleProbe captures the handle on its first build");
    open(&mut t, false);
    t.settle();
    assert_eq!(*reports.borrow(), [true], "opening reports open once");

    // From x=250 on the 304-wide panel to x=30: well past halfway even after
    // the recognizer's slop, and the finger stays down.
    press_and_move(&mut t, (250.0, 400.0), &[215.0, 185.0, 155.0, 100.0, 30.0]);
    assert_eq!(
        *reports.borrow(),
        [true, false],
        "the drag reports the crossing, and only the crossing"
    );
    assert!(!handle.is_drawer_open(), "the scaffold heard it close");
    finger().cancel(&mut t);
    t.settle();
    t.finish();
}

/// A negative, NaN or infinite width or elevation still lays the panel out
/// at a finite width inside the space it is offered, and casts no shadow.
pub fn a_drawer_with_an_unusable_width_or_elevation_lays_out_finite() {
    use flui_sdk::geometry::Size;
    use flui_testing::fixture::Constrain;

    for (width, elevation, expected_width) in [
        (-40.0, -3.0, 0.0),
        (f64::NAN, f64::NAN, 0.0),
        (f64::INFINITY, f64::INFINITY, 300.0),
    ] {
        let mut t = Tester::mount(Theme::new(
            ThemeData::light(),
            Constrain::loose(Size::new(300.0, 300.0)).child(
                Drawer::new()
                    .width(width)
                    .elevation(elevation)
                    .child(SizedBox::new(10.0, 10.0)),
            ),
        ));
        let surfaces = t
            .frame()
            .read_all::<Mounted<RenderPhysicalModel>, f64>(|surface| {
                surface.configuration().elevation()
            });
        let [(panel, cast)] = surfaces.as_slice() else {
            panic!("the drawer mounts one Material surface: {surfaces:?}");
        };
        let size = panel.size.expect("the panel is laid out");
        assert!(
            size.width.is_finite() && size.height.is_finite(),
            "width {width}, elevation {elevation}: the panel is {size:?}"
        );
        assert_eq!(size.width, expected_width, "width {width}");
        assert_eq!(*cast, 0.0, "elevation {elevation} casts no shadow");
        t.finish();
    }
}

// ============================================================================
// On the widget harness
// ============================================================================

/// `scaffold` under the light theme and a `MediaQuery`, with `vsync` as the
/// registry its drawer controllers register with: the widget harness ticks
/// only what registers there.
fn themed_animated(scaffold: Scaffold, vsync: &Vsync) -> impl View {
    VsyncScope::new(
        vsync.clone(),
        MediaQuery::new(
            MediaQueryData::default(),
            Theme::new(ThemeData::light(), scaffold),
        ),
    )
}

/// Enough pumps for a fling across the drawer's whole range to settle: a
/// spring simulation, measured at 36 `FRAME`-sized ticks (~576 ms) to reach
/// `AnimationStatus::ReverseSettled`, with generous margin.
const FLING_SETTLE_PUMPS: usize = 60;

/// [`drawer_panels`] on the widget harness.
#[expect(
    deprecated,
    reason = "ADR-0400: the grab test on the widget harness finds the panels by render type"
)]
fn harness_panels(laid: &common::LaidOut) -> Vec<flui_sdk::foundation::RenderId> {
    laid.find_all_by_render_type("RenderPhysicalModel")
        .into_iter()
        .filter(|&id| laid.render_node(id).get::<f64>("elevation") == Ok(1.0))
        .collect()
}

/// Grabbing a closing drawer stops its run where it is, and the contact then
/// settles it by its release, cancellation or drag.
///
/// Stays on the widget harness: its last check reads that the unmount
/// releases the drawer's ticker registration, and the scenario tester reads
/// the tickers that run, not the ones registered.
pub fn grabbing_a_closing_drawer_preserves_its_panel() {
    fn cancel_start() {
        grabbing_closing_drawer(false, InterruptedContact::Cancel, 32, true);
    }
    fn release_start() {
        grabbing_closing_drawer(false, InterruptedContact::Release, 32, true);
    }
    fn cancel_end() {
        grabbing_closing_drawer(true, InterruptedContact::Cancel, 32, true);
    }
    fn release_end() {
        grabbing_closing_drawer(true, InterruptedContact::Release, 32, true);
    }
    fn close_start() {
        grabbing_closing_drawer(false, InterruptedContact::DragClosed, 32, true);
    }
    fn close_end() {
        grabbing_closing_drawer(true, InterruptedContact::DragClosed, 32, true);
    }
    fn cancel_start_below_half() {
        grabbing_closing_drawer(false, InterruptedContact::Cancel, 128, false);
    }
    fn release_start_below_half() {
        grabbing_closing_drawer(false, InterruptedContact::Release, 128, false);
    }
    fn cancel_end_below_half() {
        grabbing_closing_drawer(true, InterruptedContact::Cancel, 128, false);
    }
    fn release_end_below_half() {
        grabbing_closing_drawer(true, InterruptedContact::Release, 128, false);
    }
    common::run_cases(&[
        ("cancel_start", cancel_start),
        ("release_start", release_start),
        ("cancel_end", cancel_end),
        ("release_end", release_end),
        ("close_start", close_start),
        ("close_end", close_end),
        ("cancel_start_below_half", cancel_start_below_half),
        ("release_start_below_half", release_start_below_half),
        ("cancel_end_below_half", cancel_end_below_half),
        ("release_end_below_half", release_end_below_half),
    ]);
}

enum InterruptedContact {
    Cancel,
    Release,
    DragClosed,
}

fn grabbing_closing_drawer(
    end: bool,
    finish: InterruptedContact,
    closing_millis: u64,
    above_half: bool,
) {
    use flui_sdk::painting::styling::Color;
    use flui_sdk::widgets::ColoredBox;

    let vsync = Vsync::new();
    let slot = Rc::new(RefCell::new(None));
    let marker = Color::rgb(17, 83, 149);
    let drawer = Drawer::new()
        .width(150.0)
        .child(SizedBox::height(400.0).child(ColoredBox::new(marker)));
    let scaffold = if end {
        Scaffold::new().end_drawer(drawer)
    } else {
        Scaffold::new().drawer(drawer)
    }
    .body(HandleProbe {
        slot: Rc::clone(&slot),
    });
    let mut laid = lay_out_animated(
        themed_animated(scaffold, &vsync),
        tight(400.0, 400.0),
        vsync.clone(),
    );
    let handle = slot.borrow().clone().expect("drawer handle captured");
    laid.enter_owner_scope(|| {
        if end {
            handle.open_end_drawer();
        } else {
            handle.open_drawer();
        }
    });
    laid.pump_for(Duration::ZERO);
    assert_eq!(
        harness_panels(&laid).len(),
        1,
        "opening mounts at zero before the first advancing frame"
    );
    assert_eq!(
        drawer_scene_sample(laid.layer_tree().expect("scene"), marker).0,
        if end { 400.0 } else { -150.0 },
        "the newly mounted panel starts outside the viewport"
    );
    for _ in 0..FLING_SETTLE_PUMPS {
        laid.pump_for(FRAME);
    }
    let open_x = if end { 250.0 } else { 0.0 };
    assert_eq!(
        drawer_scene_sample(laid.layer_tree().expect("scene"), marker).0,
        open_x
    );

    laid.enter_owner_scope(|| {
        if end {
            handle.close_end_drawer();
        } else {
            handle.close_drawer();
        }
    });
    laid.pump_for(Duration::ZERO);
    laid.pump_for(Duration::from_millis(closing_millis));
    let before = drawer_scene_sample(laid.layer_tree().expect("scene"), marker).0;
    let fraction = if end {
        (400.0 - before) / 150.0
    } else {
        (before + 150.0) / 150.0
    };
    assert!(
        fraction > 0.0 && fraction < 1.0,
        "closing panel is interior: {fraction}"
    );
    assert_eq!(
        fraction > 0.5,
        above_half,
        "independent painted position at {closing_millis}ms: {fraction}"
    );

    let contact_x = if end { 395.0 } else { 5.0 };
    laid.dispatch_pointer_down(contact_x, 200.0);
    laid.pump();
    assert_eq!(
        drawer_scene_sample(laid.layer_tree().expect("scene"), marker).0,
        before,
        "a contact stops the closing run without removing or moving the panel"
    );
    let direction = if end { 1.0 } else { -1.0 };
    let reopened = match finish {
        InterruptedContact::Cancel => {
            laid.dispatch_pointer_cancel();
            above_half
        }
        InterruptedContact::Release => {
            laid.dispatch_pointer_up(contact_x, 200.0);
            above_half
        }
        InterruptedContact::DragClosed => {
            laid.dispatch_pointer_move_after(contact_x + direction * 300.0, 200.0, FRAME);
            laid.pump();
            laid.dispatch_pointer_cancel();
            false
        }
    };
    for _ in 0..FLING_SETTLE_PUMPS {
        laid.pump_for(FRAME);
    }
    if !reopened {
        assert!(
            harness_panels(&laid).is_empty(),
            "a closed settle removes the panel"
        );
        laid.enter_owner_scope(|| {
            if end {
                handle.open_end_drawer();
            } else {
                handle.open_drawer();
            }
        });
        for _ in 0..FLING_SETTLE_PUMPS {
            laid.pump_for(FRAME);
        }
    }
    assert_eq!(
        drawer_scene_sample(laid.layer_tree().expect("scene"), marker).0,
        open_x
    );
    assert!(if end {
        handle.is_end_drawer_open()
    } else {
        handle.is_drawer_open()
    });

    // A fresh contact can close the retained panel after interruption recovery.
    laid.dispatch_pointer_down(contact_x, 200.0);
    laid.dispatch_pointer_move_after(contact_x + direction * 30.0, 200.0, FRAME);
    laid.pump();
    laid.dispatch_pointer_move_after(contact_x + direction * 130.0, 200.0, FRAME);
    laid.pump();
    laid.dispatch_pointer_up(contact_x + direction * 130.0, 200.0);
    for _ in 0..FLING_SETTLE_PUMPS {
        laid.pump_for(FRAME);
    }
    assert!(
        harness_panels(&laid).is_empty(),
        "the next drag closes and unmounts the panel"
    );
    laid.pump_widget(SizedBox::shrink());
    assert!(
        vsync.is_empty(),
        "unmount releases the drawer's registration"
    );
}

/// Observe the authored rectangle in the committed scene, including the
/// compositor ancestors that move and fade a retained picture.
fn drawer_scene_sample(
    tree: &flui_layer::LayerTree,
    color: flui_sdk::painting::styling::Color,
) -> (f64, f64) {
    use flui_layer::Layer;
    use flui_sdk::geometry::Point;
    use flui_sdk::painting::DrawOp;
    for (_, node) in tree.iter() {
        let Layer::Picture(picture) = node.layer() else {
            continue;
        };
        for command in picture.picture() {
            let DrawOp::Rect { rect, paint } = &command.op else {
                continue;
            };
            if paint.color.to_rgba_f32_array()[..3] != color.to_rgba_f32_array()[..3] {
                continue;
            }
            let (x, y) = command.transform.transform_point(rect.left(), rect.top());
            let mut point = Point::new(x, y);
            let mut alpha = f64::from(paint.color.opacity());
            let mut parent = node.parent();
            while let Some(id) = parent {
                let ancestor = tree.get(id).expect("scene parent exists");
                match ancestor.layer() {
                    Layer::Transform(layer) => point = layer.transform_point(point),
                    Layer::Offset(layer) => point += layer.offset(),
                    Layer::Opacity(layer) => {
                        point += layer.offset();
                        alpha *= layer.alpha();
                    }
                    _ => {}
                }
                parent = ancestor.parent();
            }
            return (point.x, alpha);
        }
    }
    panic!("authored rectangle must exist in the committed scene");
}

/// Dragging a drawer and letting its settle run moves the panel and the
/// scrim by one value without rebuilding: no frame that delivers a move, and
/// no frame of the settle, builds an element, and a tap on the visible panel
/// or the scrim lands where each is painted.
///
/// Stays on the widget harness: it reads the build work of the frame that
/// delivers each pointer move, and the scenario tester's frame report covers
/// the frames of a clock move, not the ones an action runs.
pub fn drawer_slides_without_rebuilding_per_frame() {
    use flui_sdk::geometry::Offset;
    use flui_sdk::painting::styling::Color;

    use flui_sdk::widgets::ColoredBox;
    use flui_testing::replay::PointerScript;

    for (end, settling_frames, panel_tap, both) in [
        (false, 0, false, false),
        (true, 0, false, false),
        (false, 0, true, false),
        (true, 0, true, false),
        (false, 8, true, false),
        (true, 8, true, false),
        (true, 8, true, true),
    ] {
        let vsync = Vsync::new();
        let taps = Rc::new(std::cell::Cell::new(0));
        let tapped = Rc::clone(&taps);
        let marker = Color::rgb(17, 83, 149);
        let scrim = Color::rgba(63, 11, 109, 180);
        let drawer = Drawer::new().width(150.0).child(
            GestureDetector::new()
                .on_tap(move |_| tapped.set(tapped.get() + 1))
                .child(SizedBox::height(400.0).child(ColoredBox::new(marker))),
        );
        let scaffold = if both {
            Scaffold::new().drawer(Drawer::new()).end_drawer(drawer)
        } else if end {
            Scaffold::new().end_drawer(drawer)
        } else {
            Scaffold::new().drawer(drawer)
        }
        .drawer_scrim_color(scrim);
        let mut laid = lay_out_animated(
            themed_animated(scaffold, &vsync),
            tight(400.0, 400.0),
            vsync.clone(),
        );
        laid.pump_for(FRAME);
        let built = |laid: &mut common::LaidOut| {
            laid.with_build_owner_mut(|owner| owner.last_frame_build_report())
        };
        let start = if end { 395.0 } else { 5.0 };
        let finish = start + if end { -80.0 } else { 80.0 };
        let drag = PointerScript::drag(
            Offset::new(start, 200.0),
            Offset::new(finish, 200.0),
            5,
            Duration::from_millis(10),
        );
        let mut previous_at = Duration::ZERO;
        for (index, event) in drag.pointer_events().iter().enumerate() {
            laid.pump_for(event.at.saturating_sub(previous_at));
            previous_at = event.at;
            // The early moves win the gesture arena and mount the panel.
            // Later moves update render geometry even across the open-state
            // threshold. Two slots additionally need one ordering update.
            let before = (4..=5)
                .contains(&index)
                .then(|| drawer_scene_sample(laid.layer_tree().expect("dragging panel"), marker).0);
            laid.dispatch_pointer_event(&event.to_event());
            if let Some(before) = before {
                laid.pump_for(Duration::ZERO);
                if !(both && index == 5) {
                    let report = built(&mut laid);
                    assert_eq!(
                        report.elements_built, 0,
                        "end {end}, move {index}, prior panel x {before}: an interior pointer move must not rebuild the drawer: {report:?}"
                    );
                }
                assert!(
                    !vsync.has_running(),
                    "drag geometry is observed before a settling run starts"
                );
                let scene = laid.layer_tree().expect("committed dragging panel");
                let x = drawer_scene_sample(scene, marker).0;
                let directed_travel = (x - before) * if end { -1.0 } else { 1.0 };
                assert!(
                    (directed_travel - 16.0).abs() < 1e-6,
                    "panel follows this pointer move: {directed_travel}"
                );
                let value = if end {
                    (400.0 - x) / 150.0
                } else {
                    (x + 150.0) / 150.0
                };
                let alpha = drawer_scene_sample(scene, scrim).1;
                assert!(
                    (alpha - value * f64::from(scrim.opacity())).abs() <= 1.0 / 255.0,
                    "dragged panel and scrim consume the same value"
                );
            }
        }
        assert!(
            vsync.has_running(),
            "the release must start a settling animation"
        );
        // Consume the status change that mounts the panel before measuring
        // running frames. a frame never dirties the logical root itself.
        laid.pump_for(FRAME);
        let mut previous = drawer_scene_sample(laid.layer_tree().expect("mounted panel"), marker).0;
        for _ in 0..settling_frames {
            laid.pump_for(FRAME);
            let report = built(&mut laid);
            assert_eq!(
                report.elements_built, 0,
                "end {end}: running drawer rebuilt: {report:?}"
            );
            let scene = laid.layer_tree().expect("committed drawer scene");
            let x = drawer_scene_sample(scene, marker).0;
            assert!(
                (x - previous) * if end { -1.0 } else { 1.0 } > 0.0,
                "the panel must move toward its open edge"
            );
            let value = if end {
                (400.0 - x) / 150.0
            } else {
                (x + 150.0) / 150.0
            };
            let alpha = drawer_scene_sample(scene, scrim).1;
            assert!(
                (alpha - value * f64::from(scrim.opacity())).abs() <= 1.0 / 255.0,
                "scrim alpha follows the same motion"
            );
            previous = x;
        }
        if settling_frames == 0 {
            let open_fraction = if end {
                (400.0 - previous) / 150.0
            } else {
                (previous + 150.0) / 150.0
            };
            assert!(
                (0.3..0.6).contains(&open_fraction),
                "hit testing is exercised on a partly revealed panel"
            );
        }
        if panel_tap {
            laid.replay(&PointerScript::tap(Offset::new(
                if end { 380.0 } else { 20.0 },
                200.0,
            )));
            assert_eq!(taps.get(), 1, "the visible panel receives its tap");
        }
        laid.replay(&PointerScript::tap(Offset::new(
            if both {
                5.0
            } else if end {
                20.0
            } else {
                380.0
            },
            200.0,
        )));
        laid.pump_for(FRAME);
        let before_close = drawer_scene_sample(laid.layer_tree().expect("closing panel"), marker).0;
        laid.pump_for(FRAME);
        let after_close = drawer_scene_sample(laid.layer_tree().expect("closing panel"), marker).0;
        assert!(
            (after_close - before_close) * if end { 1.0 } else { -1.0 } > 0.0,
            "scrim tap closes the panel"
        );
        assert_eq!(
            built(&mut laid).elements_built,
            0,
            "closing value ticks do not rebuild"
        );
    }
}

/// An open drawer has the focus as a dialog does: Tab goes round its controls and past none of the
/// page it covers, Escape closes it, and the focus is back on the button that opened it.
pub fn an_open_drawer_has_the_focus_until_it_closes() {
    const ITEMS: [&str; 2] = ["Inbox", "Sent"];
    let slot: Rc<RefCell<Option<DrawerHandle>>> = Rc::new(RefCell::new(None));
    let panel = || {
        let item = |label| TextButton::new(Text::new(label)).on_pressed(|_ctx| {});
        Drawer::new().child(Column::new(ITEMS.map(|label| item(label).boxed()).to_vec()))
    };
    let probe = HandleProbe {
        slot: Rc::clone(&slot),
    };
    let page = Scaffold::new().drawer(panel()).body(probe);
    let mut t = mount(WidgetsApp::new(light(page)), 400, 800);
    let handle = slot.borrow().clone().expect("the page built");
    let has_focus = |t: &mut Tester, label| t.expect(&find::button(label), matcher::focused());

    t.press_keys(&["Tab"]);
    has_focus(&mut t, MENU);
    t.press_keys(&["Enter"]);
    t.settle();
    assert!(handle.is_drawer_open(), "Enter pressed the button");
    for label in [ITEMS[0], ITEMS[1], ITEMS[0]] {
        has_focus(&mut t, label);
        t.press_keys(&["Tab"]);
    }

    t.press_keys(&["Escape"]);
    assert!(!handle.is_drawer_open(), "Escape closed it");
    has_focus(&mut t, MENU);
    // The panel is still sliding out.
    t.press_keys(&["Tab"]);
    has_focus(&mut t, END_MENU);
    t.settle();
    has_focus(&mut t, END_MENU);

    // One that closes before a frame mounted its panel takes nothing.
    t.replace_root(WidgetsApp::new(light(
        Scaffold::new()
            .drawer(panel())
            .body(TextButton::new(Text::new("Blink")).on_pressed(move |_ctx| {
                handle.open_drawer();
                handle.close_drawer();
            })),
    )));
    t.settle();
    t.press_keys(&["Tab", "Enter"]);
    t.settle();
    has_focus(&mut t, "Blink");
    t.finish();
}

/// A panel a finger brought out gives the focus to the field that asks for it, once it is let go.
/// A drawer whose opener is gone gives the focus to the page as it closes.
pub fn a_drawer_swiped_out_focuses_its_field_and_then_the_page() {
    let field = InputDecoration {
        label_text: Some("Search".to_string()),
        ..InputDecoration::default()
    };
    let page = |action: &'static str, archived: bool| {
        let find_mail = TextField::new(TextEditingController::new())
            .decoration(field.clone())
            .autofocus(true);
        let header = TextButton::new(Text::new("Account")).on_pressed(|_ctx| {});
        let action = TextButton::new(Text::new(action)).on_pressed(|_ctx| {});
        // Under another parent the page's button is another element.
        let action = if archived {
            action.boxed()
        } else {
            SizedBox::height(60.0).child(action).boxed()
        };
        WidgetsApp::new(light(
            Scaffold::new()
                .drawer(Drawer::new().child(Column::new((header, find_mail))))
                .drawer_edge_drag_width(400.0)
                .body(action),
        ))
    };
    let mut t = mount(page("Archive", false), 400, 800);
    t.press_keys(&["Tab"]);
    t.expect(&find::button("Archive"), matcher::focused());

    let finger = finger();
    finger.press(&mut t, LogicalPoint::new(5.0, 400.0));
    for x in [30.0, 200.0, 395.0] {
        finger.move_to(&mut t, LogicalPoint::new(x, 400.0));
    }
    t.expect(&find::button("Archive"), matcher::focused());
    finger.release(&mut t);
    t.settle();
    let search = Find::from_locator(Locator::role(wire::Role::TextInput).name("Search"));
    t.expect(&search, matcher::focused());

    t.replace_root(page("Delete", true));
    // A field keeps Escape to itself.
    t.press_keys(&["Tab", "Escape"]);
    t.settle();
    t.expect(&find::button("Delete"), matcher::focused());
    t.finish();
}

/// A listener that panics as the focus leaves a drawer that closes leaves no panel Tab goes into.
pub fn a_closed_drawer_takes_no_focus_after_a_listener_that_panics() {
    let slot: Rc<RefCell<Option<DrawerHandle>>> = Rc::new(RefCell::new(None));
    let probe = HandleProbe {
        slot: Rc::clone(&slot),
    };
    let item = TextButton::new(Text::new("Inbox")).on_pressed(|_ctx| {});
    let opener = FocusNode::with_debug_label("opener");
    let page = Scaffold::new()
        .drawer(Drawer::new().child(item))
        .drawer_edge_drag_width(400.0)
        .body(Focus::new(probe).focus_node(Rc::clone(&opener)));
    let mut t = mount(WidgetsApp::new(light(page)), 400, 800);
    let handle = slot.borrow().clone().expect("the page built");
    let _ = opener.request_focus();
    stroke(&mut t, (5.0, 400.0), &[30.0, 395.0]);
    t.settle();
    t.expect(&find::button("Inbox"), matcher::focused());

    let watched = Rc::downgrade(&opener);
    let defect = opener.subscribe(move || {
        let has_it = watched
            .upgrade()
            .is_some_and(|node| node.has_primary_focus());
        assert!(!has_it, "the application's defect");
    });
    let closed =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| t.press_keys(&["Escape"])));
    assert!(closed.is_err(), "the panic goes on");
    assert!(!handle.is_drawer_open());
    assert!(opener.has_primary_focus());
    drop(defect);
    // The panel is still sliding out.
    for button in [MENU, END_MENU] {
        t.press_keys(&["Tab"]);
        t.expect(&find::button(button), matcher::focused());
    }
    t.press_keys(&["Tab"]);
    assert!(opener.has_primary_focus(), "round, and not into the panel");
    t.finish_unchecked("the listener's panic went through a step");
}
