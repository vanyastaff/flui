//! `PageView` is a `Scrollable` with a page `SnapPolicy`: a release settles on
//! a page, the scroll keys turn pages, the pager admits the device kinds its
//! author names, and assistive technology reads which page is showing.
//!
//! The tests run on the scenario `Tester` except the ones whose read the
//! Tester lacks, which keep the widget harness (the `Harness` entry of
//! `docs/gaps.md` lists the reads):
//! `a_page_view_turns_pages_with_the_scroll_keys` asks the focus manager
//! whether a key was handled and where the focus went,
//! `assistive_technology_is_offered_only_the_turns_the_page_can_make` and
//! `a_turn_withdrawn_from_the_offer_is_refused_to_an_agent_too` read and send
//! a node's custom actions, and `a_page_view_settles_onto_its_page_through_the_channel`
//! observes the scroll position at the instant a nested-scroll probe hears the release.

use std::time::Duration;

use flui_animation::{SharedCurve, Vsync, curves};
use flui_foundation::TextDirection;
use flui_foundation::geometry::{Axis, Offset, Size};
use flui_interaction::events::{Code, Key, KeyPress, KeyState, Modifiers, NamedKey};
use flui_painting::styling::Color;
use flui_platform::input::capabilities::PointerKindSet;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::{ActionSequence, PointerDevice};
use flui_testing::fixture::Constrain;
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::matcher::{exists, gone};
use flui_testing::scenario::{Tester, find};
use flui_view::environment::VsyncScope;
use flui_view::prelude::*;
use flui_view::{BoxedView, ViewExt};
use flui_widgets::{ColoredBox, Directionality, PageController, PageView, ViewportFraction};

use crate::common::contact::Contact;
use crate::common::{LaidOut, lay_out_animated, pager_alternatives, tight};

const PAGE: f64 = 300.0;

fn pages(count: u8) -> Vec<BoxedView> {
    (0..count)
        .map(|index| {
            ColoredBox::new(Color::rgb(40 * index, 20, 30))
                .into_view()
                .boxed()
        })
        .collect()
}

/// `view` in a window of exactly one page.
fn show(view: impl IntoView) -> Tester {
    Tester::mount(Constrain::tight(Size::new(PAGE, PAGE)).child(view))
}

fn mount(view: PageView) -> (LaidOut, Vsync) {
    mount_tree(|vsync| VsyncScope::new(vsync, view).boxed())
}

fn mount_tree(build: impl FnOnce(Vsync) -> BoxedView) -> (LaidOut, Vsync) {
    let vsync = Vsync::new();
    let tree = build(vsync.clone());
    (
        lay_out_animated(tree, tight(PAGE, PAGE), vsync.clone()),
        vsync,
    )
}

fn settle(laid: &mut LaidOut) {
    for _ in 0..120 {
        laid.pump_for(Duration::from_millis(16));
    }
}

fn at(x: f64, y: f64) -> Offset<f64> {
    Offset::new(x, y)
}

fn point(at: Offset<f64>) -> LogicalPoint {
    LogicalPoint::new(at.dx, at.dy)
}

/// The points of a drag from `from` to `to`, in ten steps.
fn drag_points(from: Offset<f64>, to: Offset<f64>) -> Vec<Offset<f64>> {
    (0..=10)
        .map(|step| {
            let t = f64::from(step) / 10.0;
            at(
                from.dx + (to.dx - from.dx) * t,
                from.dy + (to.dy - from.dy) * t,
            )
        })
        .collect()
}

/// A drag from `from` to `to` that comes to rest before it lifts.
fn slow_drag(device: PointerDevice, from: Offset<f64>, to: Offset<f64>) -> ActionSequence {
    let points = drag_points(from, to);
    let mut pointer = Pointer::new(device, point(points[0])).down();
    for next in &points[1..] {
        pointer = pointer.move_to(point(*next), Duration::from_millis(16));
    }
    Gesture::new()
        .pointer(pointer.hold(Duration::from_millis(300)).up())
        .build()
}

struct Keys(std::rc::Rc<flui_interaction::focus::FocusManager>);

impl Keys {
    fn press(&self, code: Code, key: NamedKey) -> bool {
        self.press_key(code, Key::Named(key), Modifiers::NONE)
    }

    fn press_key(&self, code: Code, key: Key, modifiers: Modifiers) -> bool {
        let down = flui_interaction::testing::input::KeyEventBuilder::new(code)
            .state(KeyState::Down(KeyPress::First))
            .key(key.clone())
            .modifiers(modifiers)
            .build();
        let handled = self.0.dispatch_key_event(&down).is_handled();
        let up = flui_interaction::testing::input::KeyEventBuilder::new(code)
            .state(KeyState::Up)
            .key(key)
            .build();
        let _ = self.0.dispatch_key_event(&up);
        handled
    }
}

fn near(pixels: f64, target: f64) -> bool {
    (pixels - target).abs() < 1.0
}

/// Where a drag of `device` along `from` to `to` leaves a three-page pager.
fn rests(device: PointerDevice, from: f64, to: f64) -> f64 {
    let controller = PageController::new();
    let mut t = show(PageView::new(pager_alternatives(), pages(3)).controller(controller.clone()));
    t.perform(&slow_drag(device, at(from, 150.0), at(to, 150.0)));
    t.settle();
    let pixels = controller.position().extents_snapshot().pixels;
    t.finish();
    pixels
}

/// Red-check: the page snap rounding down on release leaves the long drag on page 0.
#[test]
fn a_release_settles_on_a_page() {
    for device in [PointerDevice::Touch, PointerDevice::Pen] {
        let short = rests(device, 250.0, 150.0);
        assert!(
            near(short, 0.0),
            "{device:?}: a short drag returns, at {short}"
        );
        let long = rests(device, 280.0, 80.0);
        assert!(
            near(long, PAGE),
            "{device:?}: past half a page, the next one, at {long}"
        );
    }
}

/// The pager's drag is axial: a drag along its axis turns the page, one
/// across drag.
#[test]
fn a_drag_across_the_axis_does_not_turn_the_page() {
    let horizontal = (at(280.0, 150.0), at(80.0, 150.0));
    let vertical = (at(150.0, 280.0), at(150.0, 80.0));
    for device in [PointerDevice::Touch, PointerDevice::Pen] {
        for (axis, along, across) in [
            (Axis::Horizontal, horizontal, vertical),
            (Axis::Vertical, vertical, horizontal),
        ] {
            let drag = |(from, to): (Offset<f64>, Offset<f64>)| {
                let controller = PageController::new();
                let mut t = show(
                    PageView::new(pager_alternatives(), pages(3))
                        .controller(controller.clone())
                        .scroll_direction(axis),
                );
                let contact = Contact::named("held-drag", device);
                let mut furthest = 0.0_f64;
                let points = drag_points(from, to);
                contact.press(&mut t, point(points[0]));
                for next in &points[1..] {
                    contact.move_to(&mut t, point(*next));
                    t.pump();
                    furthest = furthest.max(controller.position().extents_snapshot().pixels.abs());
                }
                t.pump_for(Duration::from_millis(300));
                contact.release(&mut t);
                t.settle();
                let page = controller.page();
                t.finish();
                (furthest, page)
            };
            let (_, page) = drag(along);
            assert_eq!(page, Some(1.0), "{device:?} {axis:?}: along the axis");
            let (furthest, page) = drag(across);
            assert_eq!(
                furthest, 0.0,
                "{device:?} {axis:?}: a drag across the axis never moves the pager"
            );
            assert_eq!(page, Some(0.0), "{device:?} {axis:?}: and turns no page");
        }
    }
}

/// A pager is a leaf of the nested scroll channel and its page snap settles
/// through it: a connection above it hears the drag's steps, the release,
/// then the settle onto the page as the same sequence's `SideEffect` steps,
/// and the end once the page is reached. It stays on the harness: it reads the
/// scroll position at the instant the probe hears the release, which the
/// Tester does not give (`docs/gaps.md`).
#[test]
fn a_page_view_settles_onto_its_page_through_the_channel() {
    use std::cell::Cell;
    use std::rc::Rc;

    use flui_widgets::{NestedScroll, ScrollCause, ScrollEndReason};

    use crate::nested_scroll::{Probe, Seen};

    for device in [PointerDevice::Touch, PointerDevice::Pen] {
        let controller = PageController::new();
        let probe = Probe::new();
        let connection = probe.connection();
        let pager = PageView::new(pager_alternatives(), pages(3)).controller(controller.clone());
        let mut t = show(NestedScroll::new(connection, pager));
        let released_at = Rc::new(Cell::new(f64::NAN));
        {
            let (released_at, controller) = (Rc::clone(&released_at), controller.clone());
            probe.set_observe(move |seen| {
                if matches!(seen, Seen::Released(_)) {
                    released_at.set(controller.position().extents_snapshot().pixels);
                }
            });
        }
        t.perform(&slow_drag(device, at(280.0, 150.0), at(80.0, 150.0)));
        t.settle();
        let landed = controller.position().extents_snapshot().pixels;
        assert!(
            near(landed, PAGE),
            "{device:?}: on the next page, at {landed}"
        );

        let started = probe.started();
        assert_eq!(
            started.len(),
            1,
            "{device:?}: one sequence: {:?}",
            probe.seen()
        );
        let sequence = started[0];
        assert_eq!(
            probe.ended(),
            vec![(sequence, ScrollEndReason::Released)],
            "{device:?}: it ends once, released"
        );
        let released = released_at.get();
        assert!(
            released > 0.0 && released < landed - 1.0,
            "{device:?}: the drag left the pager short of the page, at {released}"
        );
        let seen = probe.seen();
        let lift = seen
            .iter()
            .position(|seen| matches!(seen, Seen::Released(_)))
            .expect("the contact was released");
        let settle_steps: Vec<_> = seen[lift..]
            .iter()
            .filter_map(|seen| match seen {
                Seen::Pre(step) => Some(*step),
                _ => None,
            })
            .collect();
        assert!(
            !settle_steps.is_empty()
                && settle_steps
                    .iter()
                    .all(|step| step.sequence == sequence && step.cause == ScrollCause::SideEffect),
            "{device:?}: the snap settles in the release's sequence: {settle_steps:?}"
        );
        let settled: f64 = settle_steps.iter().map(|step| step.available.x).sum();
        assert!(
            (settled - (landed - released)).abs() < 0.5,
            "{device:?}: the settle's steps carry it from the release to the page: \
             {settled} of {}",
            landed - released
        );
        t.finish();
    }
}

#[test]
fn a_page_view_turns_pages_with_the_scroll_keys() {
    let controller = PageController::new();
    let (mut laid, _vsync) = mount(
        PageView::new(pager_alternatives(), pages(4))
            .controller(controller.clone())
            .autofocus(true),
    );
    laid.tick();
    let keys = Keys(laid.focus_manager());
    let pixels = || controller.position().extents_snapshot().pixels;

    for (code, key, expected) in [
        (Code::ArrowRight, NamedKey::ArrowRight, PAGE),
        (Code::PageDown, NamedKey::PageDown, 2.0 * PAGE),
        (Code::ArrowLeft, NamedKey::ArrowLeft, PAGE),
        (Code::PageUp, NamedKey::PageUp, 0.0),
        (Code::End, NamedKey::End, 3.0 * PAGE),
        (Code::Home, NamedKey::Home, 0.0),
    ] {
        assert!(keys.press(code, key), "{code:?} is handled");
        settle(&mut laid);
        assert_eq!(pixels(), expected, "{code:?}");
    }
    controller.jump_to_page(3);
    laid.tick();
    assert!(
        keys.press_key(Code::Space, Key::character(" "), Modifiers::SHIFT),
        "Shift+Space goes back a page"
    );
    settle(&mut laid);
    assert_eq!(pixels(), 2.0 * PAGE);

    // A key the pager cannot act on bubbles past it: the enclosing focus
    // traversal takes it to the pager's alternatives, and no page turns.
    let pager_focus = laid.focus_manager().primary_focus();
    controller.jump_to_page(0);
    laid.tick();
    keys.press(Code::ArrowLeft, NamedKey::ArrowLeft);
    settle(&mut laid);
    assert_eq!(pixels(), 0.0, "before the first page, left moves nothing");
    assert_ne!(
        laid.focus_manager().primary_focus().map(|node| node.id()),
        pager_focus.map(|node| node.id()),
        "and bubbles past the pager"
    );
}

#[test]
fn an_arrow_across_the_axis_is_not_a_page_key() {
    let controller = PageController::new();
    let mut t = show(
        PageView::new(pager_alternatives(), pages(3))
            .controller(controller.clone())
            .autofocus(true),
    );
    t.press_keys(&["ArrowDown"]);
    t.settle();
    assert_eq!(controller.page(), Some(0.0), "no page turns");
    t.finish();
}

/// Red-check: a Left key stepping back in a right-to-left pager.
#[test]
fn arrow_keys_follow_the_reading_direction_and_the_axis() {
    for (direction, forward) in [
        (TextDirection::Ltr, "ArrowRight"),
        (TextDirection::Rtl, "ArrowLeft"),
    ] {
        let controller = PageController::new();
        let mut t = show(Directionality::new(
            direction,
            PageView::new(pager_alternatives(), pages(3))
                .controller(controller.clone())
                .autofocus(true),
        ));
        t.press_keys(&[forward]);
        t.settle();
        assert_eq!(controller.page(), Some(1.0), "{direction:?}: forward");
        t.finish();
    }

    let controller = PageController::new();
    let mut t = show(
        PageView::new(pager_alternatives(), pages(3))
            .controller(controller.clone())
            .scroll_direction(Axis::Vertical)
            .autofocus(true),
    );
    t.press_keys(&["ArrowDown"]);
    t.settle();
    assert_eq!(controller.page(), Some(1.0), "a vertical pager: down");
    t.press_keys(&["PageDown"]);
    t.settle();
    assert_eq!(controller.page(), Some(2.0), "and PageDown");
    t.finish();
}

#[test]
fn allowed_devices_name_who_may_turn_the_page() {
    let drag_page = |view: PageView, device: PointerDevice| {
        let controller = PageController::new();
        let mut t = show(view.controller(controller.clone()));
        t.perform(&slow_drag(device, at(280.0, 150.0), at(80.0, 150.0)));
        t.settle();
        t.finish();
        controller.page()
    };
    let touch_only =
        || PageView::new(pager_alternatives(), pages(3)).allowed_devices(PointerKindSet::TOUCH);
    assert_eq!(drag_page(touch_only(), PointerDevice::Touch), Some(1.0));
    assert_eq!(
        drag_page(touch_only(), PointerDevice::Mouse),
        Some(0.0),
        "a mouse drag is refused"
    );
    assert_eq!(
        drag_page(
            PageView::new(pager_alternatives(), pages(3)),
            PointerDevice::Mouse
        ),
        Some(0.0),
        "the default leaves a mouse drag to selection"
    );
    assert_eq!(
        drag_page(
            PageView::new(pager_alternatives(), pages(3)).allowed_devices(PointerKindSet::all()),
            PointerDevice::Mouse
        ),
        Some(1.0),
        "a page view that names every device takes the mouse"
    );

    // A page view that names no devices asks the subtree's behavior.
    use std::rc::Rc;
    #[derive(Debug)]
    struct EveryDevice;
    impl flui_widgets::ScrollBehavior for EveryDevice {
        fn drag_devices(&self, _details: &flui_widgets::ScrollBehaviorDetails) -> PointerKindSet {
            PointerKindSet::all()
        }
    }
    let behavior: Rc<dyn flui_widgets::ScrollBehavior> = Rc::new(EveryDevice);
    let configured = |device: PointerDevice| {
        let controller = PageController::new();
        let view = PageView::new(pager_alternatives(), pages(3)).controller(controller.clone());
        let mut t = show(flui_widgets::ScrollConfiguration::new(
            Rc::clone(&behavior),
            view,
        ));
        t.perform(&slow_drag(device, at(280.0, 150.0), at(80.0, 150.0)));
        t.settle();
        t.finish();
        controller.page()
    };
    assert_eq!(configured(PointerDevice::Touch), Some(1.0));
    assert_eq!(
        configured(PointerDevice::Mouse),
        Some(1.0),
        "the behavior admits a mouse drag"
    );
}

#[test]
fn a_refused_device_does_not_stop_a_pager_in_motion() {
    let press = || {
        Gesture::new()
            .pointer(
                Pointer::mouse(LogicalPoint::new(150.0, 150.0))
                    .down()
                    .hold(Duration::from_millis(50))
                    .up(),
            )
            .build()
    };
    let rests_at = |view: PageView| {
        let controller = PageController::new();
        let mut t = show(view.controller(controller.clone()));
        controller.animate_to_page(
            1,
            Duration::from_millis(1000),
            SharedCurve::new(curves::LINEAR),
        );
        t.pump_for(Duration::from_millis(1));
        t.pump_for(Duration::from_millis(100));
        t.perform(&press());
        t.settle();
        t.finish();
        controller.page()
    };
    assert_eq!(
        rests_at(
            PageView::new(pager_alternatives(), pages(3)).allowed_devices(PointerKindSet::all())
        ),
        Some(0.0),
        "a press on the moving pager holds it, and it settles back"
    );
    assert_eq!(
        rests_at(
            PageView::new(pager_alternatives(), pages(3)).allowed_devices(PointerKindSet::TOUCH)
        ),
        Some(1.0),
        "a mouse press the pager refuses leaves its motion alone"
    );
}

/// A share of the viewport that is not finite and positive is refused where
/// it is made, so no page view mounts with one; a valid share sets the page
/// length of both the controller and the page snap.
#[test]
fn a_viewport_fraction_that_is_not_finite_and_positive_is_refused() {
    for fraction in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN, 0.0, -0.5] {
        let refused = ViewportFraction::try_new(fraction).expect_err("refused");
        assert!(
            refused.fraction().is_nan() || refused.fraction() == fraction,
            "the error names {fraction}"
        );
    }

    let half = ViewportFraction::try_new(0.5).expect("a positive share");
    let controller = PageController::with_params(1, half);
    let mut t = show(PageView::new(pager_alternatives(), pages(4)).controller(controller.clone()));
    assert_eq!(controller.page(), Some(1.0));
    assert!(near(
        controller.position().extents_snapshot().pixels,
        PAGE / 2.0
    ));
    t.perform(&slow_drag(
        PointerDevice::Touch,
        at(250.0, 150.0),
        at(120.0, 150.0),
    ));
    t.settle();
    let page = controller.page().expect("laid out");
    assert!(
        (page - page.round()).abs() < 1e-6,
        "a release rests on a half-viewport page, at page {page}"
    );
    t.finish();
}

#[test]
fn the_controller_jumps_and_animates_to_a_page() {
    let controller = PageController::new();
    let mut t = show(PageView::new(pager_alternatives(), pages(4)).controller(controller.clone()));
    assert_eq!(controller.page(), Some(0.0));

    controller.jump_to_page(2);
    assert_eq!(controller.page(), Some(2.0));

    controller.animate_to_page(
        1,
        Duration::from_millis(200),
        SharedCurve::new(curves::LINEAR),
    );
    t.pump_for(Duration::from_millis(1));
    t.pump_for(Duration::from_millis(100));
    let midway = controller.page().expect("laid out");
    assert!(midway < 2.0 && midway > 1.0, "mid-flight at {midway}");
    t.settle();
    assert_eq!(controller.page(), Some(1.0));
    t.finish();
}

#[test]
fn assistive_technology_reads_the_page_showing() {
    let controller = PageController::new();
    let mut t = show(PageView::new(pager_alternatives(), pages(3)).controller(controller.clone()));
    t.expect(&find::text("Page 1 of 3"), exists());

    controller.jump_to_page(2);
    t.pump();
    t.pump();
    t.expect(&find::text("Page 3 of 3"), exists());
    t.expect(&find::text("Page 1 of 3").all(), gone());
    t.finish();
}

#[test]
fn the_page_label_comes_from_the_widgets_localizations() {
    use flui_platform::Locale;
    use flui_widgets::{
        BoxedLocalizationsDelegate, BoxedWidgetsLocalizations, DefaultWidgetsLocalizations,
        Localizations, LocalizationsDelegate, WidgetsLocalizations,
    };

    #[derive(Debug)]
    struct German;
    impl WidgetsLocalizations for German {
        fn text_direction(&self) -> TextDirection {
            TextDirection::Ltr
        }
        fn reorder_item_to_start(&self) -> &'static str {
            DefaultWidgetsLocalizations.reorder_item_to_start()
        }
        fn reorder_item_to_end(&self) -> &'static str {
            DefaultWidgetsLocalizations.reorder_item_to_end()
        }
        fn reorder_item_up(&self) -> &'static str {
            DefaultWidgetsLocalizations.reorder_item_up()
        }
        fn reorder_item_down(&self) -> &'static str {
            DefaultWidgetsLocalizations.reorder_item_down()
        }
        fn reorder_item_left(&self) -> &'static str {
            DefaultWidgetsLocalizations.reorder_item_left()
        }
        fn reorder_item_right(&self) -> &'static str {
            DefaultWidgetsLocalizations.reorder_item_right()
        }
        fn copy_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.copy_button_label()
        }
        fn cut_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.cut_button_label()
        }
        fn paste_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.paste_button_label()
        }
        fn select_all_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.select_all_button_label()
        }
        fn look_up_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.look_up_button_label()
        }
        fn search_web_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.search_web_button_label()
        }
        fn share_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.share_button_label()
        }
        fn more_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.more_button_label()
        }
        fn back_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.back_button_label()
        }
        fn delete_button_tooltip(&self) -> &'static str {
            DefaultWidgetsLocalizations.delete_button_tooltip()
        }
        fn radio_button_unselected_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.radio_button_unselected_label()
        }
        fn search_results_found(&self) -> &'static str {
            DefaultWidgetsLocalizations.search_results_found()
        }
        fn no_results_found(&self) -> &'static str {
            DefaultWidgetsLocalizations.no_results_found()
        }
        fn context_menu_button_label(&self, target: Option<&str>) -> String {
            DefaultWidgetsLocalizations.context_menu_button_label(target)
        }
        fn page_label(&self, page: usize, page_count: usize) -> String {
            format!("Seite {page} von {page_count}")
        }
        fn scroll_position_label(&self) -> &'static str {
            "Bildlaufposition"
        }
        fn autoplay_pause_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.autoplay_pause_label()
        }
        fn reorder_item_moved(&self, item: Option<&str>, position: usize, count: usize) -> String {
            DefaultWidgetsLocalizations.reorder_item_moved(item, position, count)
        }
        fn autoplay_resume_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.autoplay_resume_label()
        }
        fn minimize_window_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.minimize_window_label()
        }
        fn maximize_window_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.maximize_window_label()
        }
        fn restore_window_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.restore_window_label()
        }
        fn close_window_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.close_window_label()
        }
        fn modal_barrier_dismiss_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.modal_barrier_dismiss_label()
        }
        fn menu_dismiss_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.menu_dismiss_label()
        }
        fn select_row_label(&self, row: usize) -> String {
            DefaultWidgetsLocalizations.select_row_label(row)
        }
    }
    #[derive(Debug)]
    struct GermanDelegate;
    impl LocalizationsDelegate for GermanDelegate {
        type Resources = BoxedWidgetsLocalizations;
        fn is_supported(&self, _locale: &Locale) -> bool {
            true
        }
        fn load(&self, _locale: &Locale) -> Self::Resources {
            BoxedWidgetsLocalizations::new(German)
        }
    }

    let mut t = show(Localizations::new(
        Locale::try_new("de", None::<&str>).expect("valid German locale"),
        vec![BoxedLocalizationsDelegate::new(GermanDelegate)],
        PageView::new(pager_alternatives(), pages(3)),
    ));
    t.expect(&find::text("Seite 1 von 3"), exists());
    t.expect(&find::text("Page 1 of 3").all(), gone());
    t.expect(&find::text("Bildlaufposition"), exists());
    t.expect(&find::text("Scroll position").all(), gone());
    t.finish();
}

/// The custom actions a page view's node offers, with the ids they are
/// published under.
fn offered_turns(laid: &LaidOut) -> Vec<(String, i32, flui_testing::a11y::NodeId)> {
    let tree = laid.a11y_tree().expect("published semantics");
    tree.nodes()
        .flat_map(|node| {
            let id = node.id();
            node.raw()
                .custom_actions()
                .iter()
                .map(|action| (action.description.clone(), action.id, id))
                .collect::<Vec<_>>()
        })
        .collect()
}

fn labels(offered: &[(String, i32, flui_testing::a11y::NodeId)]) -> Vec<&str> {
    offered.iter().map(|(label, ..)| label.as_str()).collect()
}

fn request_turn(
    laid: &LaidOut,
    (_, id, node): &(String, i32, flui_testing::a11y::NodeId),
) -> Result<(), flui_testing::a11y::InvokeActionError> {
    laid.invoke_semantics_action(flui_testing::a11y::ActionRequest {
        action: flui_testing::a11y::Action::CustomAction,
        target_tree: flui_testing::a11y::TreeId::ROOT,
        target_node: *node,
        data: Some(flui_testing::a11y::ActionData::CustomAction(*id)),
    })
}

#[test]
fn assistive_technology_is_offered_only_the_turns_the_page_can_make() {
    let controller = PageController::new();
    let (mut laid, _vsync) =
        mount(PageView::new(pager_alternatives(), pages(3)).controller(controller.clone()));
    laid.enable_semantics();
    laid.tick();
    assert_eq!(
        labels(&offered_turns(&laid)),
        ["Next page"],
        "the first page has nothing before it"
    );

    controller.jump_to_page(1);
    laid.tick();
    laid.tick();
    assert_eq!(
        labels(&offered_turns(&laid)),
        ["Previous page", "Next page"],
        "a middle page turns both ways"
    );

    controller.jump_to_page(2);
    laid.tick();
    laid.tick();
    assert_eq!(
        labels(&offered_turns(&laid)),
        ["Previous page"],
        "the last page has nothing after it"
    );
}

#[test]
fn a_turn_withdrawn_from_the_offer_is_refused_to_an_agent_too() {
    let controller = PageController::with_params(1, ViewportFraction::FULL);
    let (mut laid, _vsync) =
        mount(PageView::new(pager_alternatives(), pages(3)).controller(controller.clone()));
    laid.enable_semantics();
    laid.tick();
    let offered = offered_turns(&laid);
    let next = offered
        .iter()
        .find(|(label, ..)| label == "Next page")
        .expect("a middle page offers the way on")
        .clone();

    // The page moves; the platform has not been told yet, so the request
    // still names an action it was shown. The gate refuses it at delivery.
    controller.jump_to_page(2);
    let _ = request_turn(&laid, &next);
    assert_eq!(
        controller.page(),
        Some(2.0),
        "a turn on from the last page does nothing"
    );

    // Once the offer is republished, the request names nothing at all.
    laid.tick();
    laid.tick();
    assert!(
        request_turn(&laid, &next).is_err(),
        "an agent's request for a withdrawn turn does not resolve"
    );
    assert_eq!(controller.page(), Some(2.0));
}
