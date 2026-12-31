//! A drag on a platform that recognises the drag gesture itself, as UIKit does
//! (ADR-0586): the lift of a press starts the draggable's drag, whatever its
//! trigger and whatever menu shares the press.

use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::{EdgeInsets, Offset, Rect};
use flui_foundation::{IdMint, PressId};
use flui_interaction::drag::{AllowedActions, DragItem, DragTrigger};
use flui_interaction::events::{
    PointerEvent, PointerKind, make_cancel_event_for_id, make_down_event_for_id,
    make_move_event_for_id, make_up_event_for_id,
};
use flui_interaction::ids::PointerId;
use flui_painting::Alignment;
use flui_painting::styling::Color;
use flui_platform::PlatformInput;
use flui_platform::transfer::data::TransferActions;
use flui_platform::transfer::drag::OsDragEnd;
use flui_protocol::wire::Role;
use flui_runtime::presentation::PointerResampling;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};
use flui_view::prelude::*;
use flui_widgets::{
    Align, Alternative, ColoredBox, CommandAppearance, ContextMenuArea, DragCommands, Draggable,
    GestureAlternatives, GestureCommand, GestureDetector, Intent, ListView, MenuSpec, Padding,
    SizedBox, Text, WidgetsApp,
};

/// Shorter than any long press, and longer.
const SOON: Duration = Duration::from_millis(16);
const LATE: Duration = Duration::from_millis(800);
/// The card in the window, and the press on it.
const CARD: Rect = Rect::from_ltrb(20.0, 30.0, 120.0, 80.0);
const ON_THE_CARD: (f64, f64) = (60.0, 50.0);

#[derive(Clone, Debug)]
struct Delete;

impl Intent for Delete {}

type Events = Rc<RefCell<Vec<String>>>;

/// What the card's drag offers.
#[derive(Clone, Copy)]
enum Offers {
    /// Text, inside the application and out of it.
    Text,
    /// Text, inside the application alone.
    InTheApp,
    /// A value of the application, which nothing outside reads.
    AValue,
    /// Nothing: the application panics as it makes the items.
    APanic,
}

/// What shares the press with the card's drag.
#[derive(Clone, Copy, PartialEq)]
enum Around {
    Nothing,
    /// A long press of its own.
    LongPress,
    /// A context menu.
    Menu,
    /// A menu of the application, noted as it opens and closes and never shown.
    NotedMenu,
    /// A list that scrolls.
    List,
}

struct Scene {
    trigger: DragTrigger,
    offers: Offers,
    around: Around,
}

impl Scene {
    const fn of(trigger: DragTrigger) -> Self {
        Self {
            trigger,
            offers: Offers::Text,
            around: Around::Nothing,
        }
    }

    const fn offering(mut self, offers: Offers) -> Self {
        self.offers = offers;
        self
    }

    const fn within(mut self, around: Around) -> Self {
        self.around = around;
        self
    }

    fn open(self) -> Lifted {
        let events = Events::default();
        let note = |what: &'static str| {
            let events = Rc::clone(&events);
            move || events.borrow_mut().push(what.to_owned())
        };
        let (offers, tapped, started, held) =
            (self.offers, note("tap"), note("drag"), note("held"));
        let (opened, closed) = (note("open"), note("close"));
        let ended = Rc::clone(&events);
        let outside = match offers {
            Offers::InTheApp => TransferActions::empty(),
            Offers::Text | Offers::AValue | Offers::APanic => TransferActions::COPY,
        };
        let commands = DragCommands::new(CommandAppearance::new(
            "Cut card",
            SizedBox::new(10.0, 10.0),
        ));
        let card = Draggable::try_new(
            commands,
            move || match offers {
                Offers::Text | Offers::InTheApp => vec![DragItem::new().with_text("card")],
                Offers::AValue => vec![DragItem::new().with_value(7_i32)],
                Offers::APanic => panic!("the items panic"),
            },
            GestureDetector::new().on_tap(move |_| tapped()).child(
                SizedBox::new(CARD.width(), CARD.height())
                    .child(ColoredBox::new(Color::RED).child(Text::new("card"))),
            ),
        )
        .expect("one labelled command")
        .allowed_actions(AllowedActions::new(TransferActions::MOVE, outside))
        .trigger(self.trigger)
        .feedback(|| Text::new("feedback").boxed())
        .on_drag_started(move |_| started())
        .on_drag_end(move |_, outcome| ended.borrow_mut().push(format!("end {outcome:?}")));
        // The card, and the cut control beside it.
        let card = SizedBox::new(CARD.width() + 44.0, CARD.height()).child(card);
        let card = Padding::new(EdgeInsets::new(CARD.min.y, 0.0, 0.0, CARD.min.x)).child(
            Align::new(Alignment::TOP_LEFT).child(match self.around {
                Around::Menu => ContextMenuArea::try_new(GestureCommand::new("Delete", Delete), [])
                    .expect("one labelled command")
                    .child(card)
                    .boxed(),
                Around::LongPress => GestureDetector::new()
                    .on_long_press(move |_| held())
                    .child(card)
                    .boxed(),
                Around::NotedMenu => GestureAlternatives::try_new(Alternative::ContextMenu(
                    MenuSpec::new(GestureCommand::new("Delete", Delete), move |_, _| opened())
                        .dismiss(move |_| closed()),
                ))
                .expect("one labelled command")
                .child(card)
                .boxed(),
                Around::Nothing | Around::List => card.boxed(),
            }),
        );
        let page = if self.around == Around::List {
            ListView::new(
                400.0,
                vec![
                    SizedBox::new(400.0, 400.0).child(card).boxed(),
                    SizedBox::new(400.0, 400.0).boxed(),
                ],
            )
            .boxed()
        } else {
            card.boxed()
        };
        let mut t = Tester::mount_in(
            WidgetsApp::new(page),
            TestWindow::new(WindowSpec::new(400, 300)),
        );
        t.pump_for(SOON);
        t.platform().os_drags().start_at_the_lift();
        let press = IdMint::<PressId>::new().next().expect("a fresh mint");
        Lifted { t, events, press }
    }
}

/// A mounted card and the one press of its test.
struct Lifted {
    t: Tester,
    events: Events,
    press: PressId,
}

impl Lifted {
    fn finger(&mut self, event: PointerEvent) {
        let event = match event {
            PointerEvent::Down(event) => PointerEvent::Down(event.with_press(self.press)),
            PointerEvent::Up(event) => PointerEvent::Up(event.with_press(self.press)),
            other => other,
        };
        self.t.platform().deliver(PlatformInput::Pointer(event));
        self.t.pump_for(SOON);
    }

    fn down(&mut self) {
        let event = make_down_event_for_id(contact(), point(ON_THE_CARD), PointerKind::Touch);
        self.finger(event.expect("finite"));
    }

    fn move_by(&mut self, dx: f64, dy: f64) {
        self.deliver_move_by(dx, dy);
        self.t.pump_for(SOON);
    }

    fn deliver_move_by(&mut self, dx: f64, dy: f64) {
        let at = (ON_THE_CARD.0 + dx, ON_THE_CARD.1 + dy);
        let event = make_move_event_for_id(contact(), point(at), PointerKind::Touch);
        let event = PlatformInput::Pointer(event.expect("finite"));
        self.t.platform().deliver(event);
    }

    fn up(&mut self) {
        let event = make_up_event_for_id(contact(), point(ON_THE_CARD), PointerKind::Touch);
        self.finger(event.expect("finite"));
    }

    /// The platform takes the finger from the window, for the drag it carries.
    fn taken(&mut self) {
        self.finger(make_cancel_event_for_id(contact(), PointerKind::Touch));
    }

    fn lift(&mut self) -> bool {
        let lifted = self.t.platform().lift_press(self.press);
        self.t.pump_for(SOON);
        lifted
    }

    fn carry(&mut self) {
        self.t.platform().os_drags().carry_lifted();
        self.t.pump_for(LATE);
    }

    fn finish(&mut self, end: OsDragEnd) {
        self.t.platform().os_drags().finish(end);
        self.t.pump_for(LATE);
    }

    fn sessions(&mut self) -> usize {
        self.t.platform().os_drags().started().len()
    }

    fn events(&self) -> Vec<String> {
        self.events.borrow().clone()
    }

    fn shows_menu(&mut self) -> bool {
        !self.t.find_all(&find::role(Role::Menu).all()).is_empty()
    }

    fn shows_feedback(&mut self) -> bool {
        !self.t.find_all(&find::text("feedback").all()).is_empty()
    }
}

fn contact() -> PointerId {
    PointerId::try_from(4).expect("nonzero")
}

fn point((x, y): (f64, f64)) -> Offset<f64> {
    Offset::new(x, y)
}

/// A lift starts the drag of the press at any moment of its hold, and only where the drag leaves
/// the window and no rest of the finger is somebody else's.
///
/// Red-check: let a lift take the press only once the hold has fired (the row that lifts soon).
/// ```diff
/// /crates/flui-interaction/src/gesture/arena/lift.rs
/// -            let candidate = slot.data.borrow_mut().lift_candidate()?;
/// +            let candidate = None::<LiftCandidate>?;
/// ```
#[test]
fn a_lift_starts_the_drag_of_its_press() {
    use Around::{LongPress, Menu, Nothing};
    use DragTrigger::{Immediate, LongPress as Held};
    let rows: [(&str, Scene, Duration, bool, &[&str]); 10] = [
        (
            "before the hold fires",
            Scene::of(Held),
            SOON,
            true,
            &["drag"],
        ),
        (
            "after the hold fired",
            Scene::of(Held),
            LATE,
            true,
            &["drag"],
        ),
        ("at once", Scene::of(Immediate), SOON, true, &["drag"]),
        ("at once, late", Scene::of(Immediate), LATE, true, &["drag"]),
        (
            "at once beside a long press",
            Scene::of(Immediate).within(LongPress),
            SOON,
            false,
            &[],
        ),
        (
            "at once after a long press",
            Scene::of(Immediate).within(LongPress),
            LATE,
            false,
            &["held"],
        ),
        (
            "at once under a menu",
            Scene::of(Immediate).within(Menu),
            SOON,
            false,
            &[],
        ),
        (
            "under a menu",
            Scene::of(Held).within(Menu),
            SOON,
            true,
            &["drag"],
        ),
        (
            "kept in the application",
            Scene::of(Held).offering(Offers::InTheApp),
            SOON,
            false,
            &[],
        ),
        (
            "nothing to serialize",
            Scene::of(Held).offering(Offers::AValue),
            SOON,
            false,
            &[],
        ),
    ];
    for (name, scene, rest, lifts, expected) in rows {
        assert!(matches!(scene.around, Nothing | LongPress | Menu), "{name}");
        let mut page = scene.open();
        page.down();
        page.t.pump_for(rest);
        assert_eq!(page.lift(), lifts, "{name}");
        assert_eq!(page.events(), expected, "{name}");
        assert_eq!(page.sessions(), usize::from(lifts), "{name}");
        if lifts {
            assert!(!page.shows_feedback(), "{name}: the platform draws it");
            page.carry();
            page.taken();
            page.finish(OsDragEnd::Dropped(TransferActions::COPY));
            let events = page.events();
            assert_eq!(events.len(), 2, "{name}: {events:?}");
            assert_eq!(
                events[1], "end Dropped { action: TransferActions(COPY) }",
                "{name}"
            );
        }
        page.t.finish();
    }
}

/// The platform is told where the item is, to lift a picture of it.
#[test]
fn a_lift_says_where_the_item_is() {
    let mut page = Scene::of(DragTrigger::LongPress).open();
    page.down();
    assert!(page.lift());
    let started = page.t.platform().os_drags().started();
    assert_eq!(started[0].bounds, Some(CARD));
    page.finish(OsDragEnd::Cancelled);
    page.t.finish();
}

/// A press the scroll won is not the drag's to lift, though the moves that win it still wait for
/// a frame as the platform asks.
///
/// Red-check: answer the lift before the waiting moves.
/// ```diff
/// /crates/flui-runtime/src/ui_runtime/input.rs
///              let mut lifted = None;
/// +            let gestures = presentation.gestures();
/// +            let early = ui_runtime.drag.lift(presentation_id, press, gestures);
/// +            if early.is_some() {
/// +                return early;
/// +            }
/// ```
#[test]
fn a_press_that_scrolls_is_not_lifted() {
    for shown in [true, false] {
        let mut page = Scene::of(DragTrigger::LongPress)
            .within(Around::List)
            .open();
        if !shown {
            // The headless host delivers a move at once under any other policy.
            page.t
                .platform()
                .set_pointer_resampling(PointerResampling::FrameAligned)
                .expect("no pointer is down");
        }
        page.down();
        for dy in [-10.0, -25.0, -40.0] {
            if shown {
                page.move_by(0.0, dy);
            } else {
                page.deliver_move_by(0.0, dy);
            }
        }
        assert!(!page.lift(), "shown {shown}");
        assert_eq!(page.sessions(), 0);
        assert_eq!(page.events(), Vec::<String>::new());
        page.up();
        page.t.finish();
    }
}

/// A lift nothing answers leaves the press as it was, a panic of the application included: the
/// tap is heard, and the next press lifts nothing of the last.
///
/// Red-check: accept the drag though it made nothing to start (the tap is lost).
/// ```diff
/// /crates/flui-interaction/src/gesture/arena/lift.rs
///          let Some(prepared) = prepared else {
/// +            let winner = lift.candidate.member.upgrade();
/// +            if let Some(slot) = self.current_slot(pointer) {
/// +                let claimed = Resolution::Claimed;
/// +                let pending = self.resolve_slot(pointer, &slot, winner.as_ref(), claimed);
/// +                self.dispatch_with_candidate(pending, lift.contest, winner);
/// +            }
///              return false;
/// ```
#[test]
fn a_lift_that_starts_nothing_leaves_the_tap() {
    for offers in [Offers::AValue, Offers::InTheApp, Offers::APanic] {
        let mut page = Scene::of(DragTrigger::LongPress).offering(offers).open();
        page.down();
        let lifted = catch_unwind(AssertUnwindSafe(|| page.lift()));
        match offers {
            Offers::APanic => assert!(lifted.is_err(), "the panic reaches the host"),
            _ => assert!(!lifted.expect("no panic")),
        }
        page.up();
        assert_eq!(page.events(), ["tap"]);
        assert_eq!(page.sessions(), 0);
        // A step that unwound refuses the end's checks.
        if !matches!(offers, Offers::APanic) {
            page.t.finish();
        }
    }
}

/// A drag that ran in its window goes on as the platform's: its feedback leaves the window with
/// the lift, and the finger's later moves are not its own.
#[test]
fn a_drag_in_its_window_is_lifted_out_of_it() {
    let mut page = Scene::of(DragTrigger::Immediate).open();
    page.down();
    for dx in [20.0, 40.0, 60.0] {
        page.move_by(dx, 0.0);
    }
    assert_eq!(page.events(), ["drag"]);
    assert!(page.shows_feedback());
    assert!(page.lift());
    assert_eq!(page.events(), ["drag"], "one drag, lifted");
    assert!(!page.shows_feedback());
    page.carry();
    page.taken();
    assert_eq!(page.events(), ["drag"], "the platform has it");
    page.finish(OsDragEnd::Cancelled);
    assert_eq!(page.events(), ["drag", "end Cancelled"]);
    page.t.finish();
}

/// The menu a hold opened stays for a finger that comes up in place, and closes as the lifted
/// item leaves; a menu the lift came before never opens.
///
/// Red-check: leave the menu open as the item leaves.
/// ```diff
/// src/interaction/draggable.rs
///          if let Some((menu, press)) = &self.menu {
/// -            menu.close_opened_by(*press);
/// +            let _ = (menu, press);
/// ```
#[test]
fn a_menu_closes_once_the_lifted_item_leaves() {
    for (rest, opens) in [(SOON, false), (LATE, true)] {
        for leaves in [true, false] {
            let name = format!("rest {rest:?}, leaves {leaves}");
            let mut page = Scene::of(DragTrigger::LongPress)
                .within(Around::Menu)
                .open();
            page.down();
            page.t.pump_for(rest);
            assert_eq!(page.shows_menu(), opens, "{name}: before the lift");
            assert!(page.lift(), "{name}");
            page.t.pump_for(LATE);
            assert_eq!(page.shows_menu(), opens, "{name}: at the lift");
            if leaves {
                page.carry();
                assert!(!page.shows_menu(), "{name}: carried away");
                page.taken();
            } else {
                page.up();
            }
            page.finish(OsDragEnd::Cancelled);
            assert_eq!(page.events(), ["drag", "end Cancelled"], "{name}");
            assert_eq!(page.shows_menu(), opens && !leaves, "{name}: at the end");
            page.t.finish();
        }
    }
}

/// A menu an earlier press opened is not the next drag's to close, and the menu of its own press
/// is closed once.
///
/// Red-check: close the hold's menu whatever press opened it.
/// ```diff
/// src/interaction/held_menu.rs
/// -        let by_press = matches!(&*self.opened.borrow(), Some((Some(by), _)) if *by == press);
/// +        let by_press = press == press;
/// ```
#[test]
fn a_lifted_item_closes_only_the_menu_its_press_opened() {
    let mint = IdMint::<PressId>::new();
    let mut page = Scene::of(DragTrigger::LongPress)
        .within(Around::NotedMenu)
        .open();
    page.press = mint.next().expect("a fresh mint");
    page.down();
    page.t.pump_for(LATE);
    page.up();
    assert_eq!(page.events(), ["open"]);
    page.press = mint.next().expect("a fresh mint");
    page.down();
    assert!(page.lift());
    page.carry();
    page.taken();
    page.finish(OsDragEnd::Cancelled);
    assert_eq!(page.events(), ["open", "drag", "end Cancelled"]);

    page.events.borrow_mut().clear();
    page.press = mint.next().expect("a fresh mint");
    page.down();
    page.t.pump_for(LATE);
    assert!(page.lift());
    assert_eq!(page.events(), ["open", "drag"]);
    page.carry();
    page.taken();
    page.finish(OsDragEnd::Cancelled);
    assert_eq!(page.events(), ["open", "drag", "close", "end Cancelled"]);
    page.t.finish();
}
