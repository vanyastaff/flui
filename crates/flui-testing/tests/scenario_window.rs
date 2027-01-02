//! The window a scenario fixes and the box it lays a view out under (ADR-0400 §1, §4): a
//! `WindowSpec`'s size, scale, platform and safe area reach the application and the agent's
//! placement of its window, and `fixture::Constrain` gives its child exactly the constraints it
//! names.

use std::cell::RefCell;
use std::num::NonZeroU32;
use std::rc::Rc;

use flui_foundation::geometry::{DevicePixelRatio, EdgeInsets, Size};
use flui_objects::RenderConstrainedBox;
use flui_platform::{InvalidInsets, TargetPlatform};
use flui_protocol::client::Connection as _;
use flui_protocol::geometry::{LogicalInsets, LogicalSize};
use flui_protocol::method::{WindowEnvironment, WindowPlacement};
use flui_protocol::session::{Platform, WindowParams};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::layout::Mounted;
use flui_semantics::SemanticsRole;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{TestError, TestWindow, Tester, WindowSpec, find};
use flui_view::environment::{MediaQuery, MediaQueryData, PlatformConvention};
use flui_view::prelude::*;
use flui_widgets::{LayoutBuilder, Semantics, SizedBox};

/// What the first build of a [`Reader`] read.
type Read = (MediaQueryData, TargetPlatform);

/// Records the `MediaQuery` and the platform convention its first build reads: a window that
/// opened at another scale and moved to the spec's later is caught there.
#[derive(Clone, StatelessView)]
struct Reader {
    seen: Rc<RefCell<Option<Read>>>,
}

impl StatelessView for Reader {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let read = (MediaQuery::of(ctx), PlatformConvention::of(ctx));
        self.seen.borrow_mut().get_or_insert(read);
        SizedBox::new(10.0, 10.0)
    }
}

/// A notched phone's safe area: a status bar above, a home indicator below.
const SAFE_AREA: EdgeInsets = EdgeInsets::new(47.0, 0.0, 34.0, 0.0);

/// A window of 390 by 844 logical pixels at scale 3, following iOS's conventions, with
/// [`SAFE_AREA`] reserved.
fn notched_phone() -> WindowSpec {
    WindowSpec::new(390, 844)
        .scale(DevicePixelRatio::try_new(3.0).expect("3 is a screen's ratio"))
        .platform(TargetPlatform::iOS)
        .safe_area(SAFE_AREA)
}

/// A view mounted in a window built to a spec reads the spec back at its first build, at both
/// depths: the size, the scale, the safe area as its view padding (and, with no keyboard, its
/// padding), and the platform's conventions.
///
/// Fails if the window opens at scale 1 and moves to the spec's scale later, if the safe area
/// is dropped, or if the platform is not installed above the root.
#[test]
fn a_view_reads_the_window_its_spec_names() {
    let observed = Rc::new(RefCell::new(None));
    let t = Tester::mount_in(
        Reader {
            seen: Rc::clone(&observed),
        },
        TestWindow::new(notched_phone()),
    );
    t.finish();
    let unobserved = Rc::new(RefCell::new(None));
    let t = Tester::mount_unobserved(
        Reader {
            seen: Rc::clone(&unobserved),
        },
        TestWindow::new(notched_phone()),
    );
    t.finish();
    for (depth, seen) in [("observed", observed), ("unobserved", unobserved)] {
        let (media, platform) = seen.borrow().clone().expect("the reader built once");
        assert_eq!(media.size, Size::new(390.0, 844.0), "{depth}");
        assert_eq!(media.device_pixel_ratio, 3.0, "{depth}");
        assert_eq!(media.view_padding, SAFE_AREA, "{depth}");
        assert_eq!(media.padding(), SAFE_AREA, "{depth}");
        assert_eq!(platform, TargetPlatform::iOS, "{depth}");
    }
}

/// The agent answers for a window built to a spec as the spec names it: its size, scale, platform
/// and safe area.
///
/// Fails if any of the four is the host's default instead of the spec's.
#[test]
fn the_agent_places_the_window_its_spec_names() {
    let seen = Rc::new(RefCell::new(None));
    let mut t = Tester::mount_in(Reader { seen }, TestWindow::new(notched_phone()));
    let window = t.window();
    let placement = t
        .connection_mut()
        .call::<WindowPlacement>(WindowParams::new(window))
        .expect("the agent places its window");
    assert_eq!(placement.size, LogicalSize::new(390.0, 844.0));
    assert_eq!(placement.scale, 3.0);
    let environment = t
        .connection_mut()
        .call::<WindowEnvironment>(WindowParams::new(window))
        .expect("the agent answers for its window");
    assert_eq!(environment.platform, Some(Platform::Ios));
    assert_eq!(
        placement.safe_area,
        Some(LogicalInsets::new(47.0, 0.0, 34.0, 0.0))
    );
    t.finish();
}

/// A spec's presets are the devices they name: the default is `flutter_test`'s surface at scale
/// 1, a phone the iPhone 15's screen at 3, a desktop the MacBook Air's default at 2; none names
/// a platform or reserves a safe area.
#[test]
fn a_spec_preset_opens_the_screen_it_names() {
    for (name, spec, size, scale) in [
        (
            "default",
            WindowSpec::default(),
            Size::new(800.0, 600.0),
            1.0,
        ),
        ("phone", WindowSpec::phone(), Size::new(393.0, 852.0), 3.0),
        (
            "desktop",
            WindowSpec::desktop(),
            Size::new(1440.0, 900.0),
            2.0,
        ),
    ] {
        let seen = Rc::new(RefCell::new(None));
        let t = Tester::mount_unobserved(
            Reader {
                seen: Rc::clone(&seen),
            },
            TestWindow::new(spec),
        );
        t.finish();
        let (media, platform) = seen.borrow().clone().expect("the reader built once");
        assert_eq!(media.size, size, "{name}");
        assert_eq!(media.device_pixel_ratio, scale, "{name}");
        assert_eq!(media.view_padding, EdgeInsets::ZERO, "{name}");
        assert_eq!(platform, TargetPlatform::Unknown, "{name}");
    }
}

/// A child the test finds by `child`: a sized box of 40 by 30 inside a group.
fn child() -> impl IntoView {
    Semantics::new()
        .container(true)
        .role(SemanticsRole::Group)
        .identifier("child")
        .child(SizedBox::new(40.0, 30.0))
}

/// The size the sized box of [`child`] was laid out at under `constrain`.
fn laid_out(constrain: Constrain) -> Option<Size> {
    let mut t = Tester::mount(constrain.child(child()));
    let size = t
        .frame()
        .geometry::<Mounted<RenderConstrainedBox>>(&find::id("child"))
        .expect("one sized box under the group")
        .size;
    t.finish();
    size
}

/// Under a loose box the child takes its own size; under a tight one exactly the named size,
/// past the window's included; under a box with a minimum, at least that minimum.
///
/// Fails if `Constrain` passes the window's tight constraints on, loosens a tight box, or clamps
/// the named constraints to the window.
#[test]
fn a_child_under_constrain_is_laid_out_under_the_constraints_it_names() {
    assert_eq!(
        laid_out(Constrain::loose(Size::new(300.0, 200.0))),
        Some(Size::new(40.0, 30.0)),
        "a loose box lets the child take its own size"
    );
    assert_eq!(
        laid_out(Constrain::tight(Size::new(300.0, 200.0))),
        Some(Size::new(300.0, 200.0)),
        "a tight box gives the child exactly its size"
    );
    assert_eq!(
        laid_out(Constrain::tight(Size::new(1000.0, 900.0))),
        Some(Size::new(1000.0, 900.0)),
        "a tight box past the 800 by 600 window is not clamped to it"
    );
    assert_eq!(
        laid_out(Constrain::new(BoxConstraints::new(
            100.0, 300.0, 50.0, 200.0
        ))),
        Some(Size::new(100.0, 50.0)),
        "a box with a minimum lays the child out at least at it"
    );
}

/// A safe area with an edge that is not finite or is negative is refused; one a platform could
/// report is the one `safe_area` sets.
#[test]
fn a_safe_area_that_no_platform_reports_is_refused() {
    assert_eq!(
        WindowSpec::default().try_safe_area(EdgeInsets::new(f64::NAN, 0.0, 0.0, 0.0)),
        Err(InvalidInsets::NonFinite)
    );
    assert_eq!(
        WindowSpec::default().try_safe_area(EdgeInsets::new(0.0, 0.0, -1.0, 0.0)),
        Err(InvalidInsets::Negative)
    );
    assert_eq!(
        WindowSpec::default().try_safe_area(SAFE_AREA),
        Ok(WindowSpec::default().safe_area(SAFE_AREA))
    );
}

/// The largest size each layout of a [`LayoutBuilder`] was offered, in layout order.
type Offered = Rc<RefCell<Vec<Size>>>;

/// A view whose child depends on the width it is offered: it reads that width from its
/// constraints alone, never from a value the test writes.
fn width_reader(offered: &Offered) -> LayoutBuilder {
    let offered = Rc::clone(offered);
    LayoutBuilder::new(move |_ctx, constraints: BoxConstraints| {
        offered
            .borrow_mut()
            .push(Size::new(constraints.max_width, constraints.max_height));
        SizedBox::new(constraints.max_width / 2.0, 10.0)
    })
}

/// A resize over four frames lays the view out on each of them, at each size on the line from
/// the old size to the new one, the last at the new size; a size with no drawable area is
/// refused and lays nothing out.
///
/// Fails if the resize jumps to the new size, skips a frame, or never reaches the runtime's
/// layout (the window's size changed and its metrics not delivered).
#[test]
fn a_resize_offers_the_view_each_size_on_the_way() {
    let offered = Offered::default();
    let mut t = Tester::mount_in(
        width_reader(&offered),
        TestWindow::new(WindowSpec::new(640, 480)),
    );
    assert_eq!(offered.borrow().as_slice(), [Size::new(640.0, 480.0)]);
    offered.borrow_mut().clear();

    t.resize(1200, 800, NonZeroU32::new(4).expect("four frames"));
    assert_eq!(
        offered.borrow().as_slice(),
        [
            Size::new(780.0, 560.0),
            Size::new(920.0, 640.0),
            Size::new(1060.0, 720.0),
            Size::new(1200.0, 800.0),
        ],
        "one layout per frame, at each step of the resize"
    );
    offered.borrow_mut().clear();

    assert!(
        matches!(
            t.try_resize(0, 800, NonZeroU32::MIN),
            Err(TestError::Agent { .. })
        ),
        "a window with no width is refused"
    );
    t.pump();
    assert!(
        offered.borrow().is_empty(),
        "no size on the way to a refused one reached a layout"
    );
    t.finish();
}

/// Display scale, insets and a moving keyboard set through `TestPlatform` reach
/// the `MediaQuery` of the mounted view.
#[test]
fn platform_scale_insets_and_keyboard_reach_media_query() {
    use std::time::Duration;

    use flui_platform::{InsetCurve, KeyboardPlacement, WindowInsets};

    #[derive(Clone, StatelessView)]
    struct LatestMedia {
        seen: Rc<RefCell<Option<MediaQueryData>>>,
    }
    impl StatelessView for LatestMedia {
        fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
            *self.seen.borrow_mut() = Some(MediaQuery::of(ctx));
            SizedBox::new(40.0, 40.0)
        }
    }

    let seen = Rc::new(RefCell::new(None));
    let mut t = Tester::mount(LatestMedia {
        seen: Rc::clone(&seen),
    });

    // Scale factor reaches MediaQuery on the next frame.
    let scale2 = DevicePixelRatio::try_new(2.0).expect("2.0 is valid");
    t.platform().set_scale_factor(scale2);
    t.pump();
    assert_eq!(
        seen.borrow().as_ref().expect("built").device_pixel_ratio,
        2.0
    );

    // Insets and moving keyboard reach MediaQuery.
    let insets = WindowInsets::ZERO
        .try_with_safe_area(EdgeInsets::new(24.0, 0.0, 16.0, 0.0))
        .expect("valid safe area");
    t.platform().set_window_insets(insets);
    let _keyboard = t.platform().move_keyboard(
        KeyboardPlacement::Docked {
            inset: EdgeInsets::new(0.0, 0.0, 300.0, 0.0),
        },
        Duration::from_millis(200),
        InsetCurve::Linear,
    );
    t.pump_for(Duration::from_millis(250));
    let mq = seen.borrow().as_ref().expect("built").clone();
    assert_eq!(mq.view_padding.top, 24.0);
    assert!(
        mq.view_insets.bottom > 200.0,
        "keyboard inset reached MediaQuery: {}",
        mq.view_insets.bottom
    );

    t.finish();
}

/// A window goes through occlusion, suspension and system notices and stays open
/// until it is asked to close.
#[test]
fn window_survives_occlusion_suspension_and_notices_until_closed() {
    use flui_platform::{
        Cursor, CursorIcon, MemoryPressureLevel, SystemNotice, WindowExecutionState,
    };
    use flui_view::CloseReason;

    let mut t = Tester::mount(SizedBox::new(40.0, 40.0));
    // Occlusion, execution state, and system notices deliver cleanly.
    t.platform()
        .set_window_occluded(true)
        .set_window_occluded(false)
        .set_window_execution(WindowExecutionState::Suspended)
        .set_window_execution(WindowExecutionState::Running)
        .notify(SystemNotice::MemoryPressure(MemoryPressureLevel::Moderate))
        .notify(SystemNotice::Sleep)
        .notify(SystemNotice::Wake);

    // Cursor, clipboard, and primary selection are directly accessible.
    assert_eq!(t.platform().cursor(), Cursor::Icon(CursorIcon::Default));
    let _clipboard = t.platform().clipboard();
    let _primary = t.platform().primary_selection();

    assert!(!t.platform().is_closed());
    assert!(t.platform().request_close(CloseReason::User));
    assert!(t.platform().is_closed());
    t.finish();
}

/// Cross-target IME composition verbs (`compose`, `commit_composition`,
/// `cancel_composition`) drive a focused text field through `scenario::Tester`.
#[test]
fn scenario_tester_composes_commits_and_cancels_ime_text() {
    use flui_widgets::{RawTextField, TextEditingController};

    let controller = TextEditingController::new();
    let mut t = Tester::mount(
        Semantics::new()
            .label("Input")
            .identifier("ime-input")
            .child(RawTextField::new(controller.clone())),
    );
    t.tap(&find::id("ime-input"));
    t.compose("nihon", Some(5));
    assert_eq!(controller.text(), "nihon");
    t.commit_composition("日本");
    assert_eq!(controller.text(), "日本");
    t.compose("temp", Some(4));
    assert_eq!(controller.text(), "日本temp");
    t.cancel_composition();
    assert_eq!(controller.text(), "日本");
    t.finish();
}

/// A window opened under a keyboard is laid out over it from the first frame, its safe area kept.
#[test]
fn a_window_opens_under_the_keyboard_it_is_given() {
    use flui_platform::{KeyboardPlacement, SoftKeyboard};

    let keyboard = SoftKeyboard::try_at_rest(KeyboardPlacement::Docked {
        inset: EdgeInsets::new(0.0, 0.0, 300.0, 0.0),
    })
    .expect("a docked keyboard");
    let seen = Rc::new(RefCell::new(None));
    let t = Tester::mount_in(
        Reader {
            seen: Rc::clone(&seen),
        },
        TestWindow::new(notched_phone()).keyboard(keyboard),
    );
    let (media, _) = seen.borrow_mut().take().expect("built");
    assert_eq!(media.view_insets.bottom, 300.0, "in the first build");
    assert_eq!(media.view_padding, SAFE_AREA);
    t.finish();
}

/// What the system sends and the user's own verbs cannot say reaches a field: assistive
/// technology's request, a raw key and an input method's commit. The window says that it takes
/// text once the field has the focus.
#[test]
fn a_field_hears_the_systems_own_requests_and_events() {
    use flui_platform::input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState};
    use flui_platform::{EventTime, ImeEvent, PlatformInput};
    use flui_testing::a11y::{Action, ActionRequest, NodeId, TreeId};
    use flui_widgets::{RawTextField, TextEditingController};

    let controller = TextEditingController::new();
    let mut t = Tester::mount(
        Semantics::new()
            .label("Input")
            .identifier("input")
            .child(RawTextField::new(controller.clone())),
    );
    assert!(!t.platform().takes_text(), "nothing has the focus");
    assert_eq!(t.platform().text_field_status(), None);
    assert_eq!(t.platform().text_caret_area(), None);
    let listener = t.platform().accessibility_listener();
    // Before a request for the field, one for a node that is not there.
    listener(ActionRequest {
        action: Action::Focus,
        target_tree: TreeId::ROOT,
        target_node: NodeId(u64::MAX),
        data: None,
    });
    t.pump();
    assert!(!t.platform().takes_text());

    let field = t.read(&find::id("input")).id;
    listener(ActionRequest {
        action: Action::Focus,
        target_tree: TreeId::ROOT,
        target_node: NodeId(field.as_u64()),
        data: None,
    });
    t.pump();
    assert!(t.platform().takes_text(), "the field has the focus");
    let field = t
        .platform()
        .text_field_status()
        .expect("the field said what it is");
    assert!(field.single_line && !field.protected, "{field:?}");
    let empty = t
        .platform()
        .text_caret_area()
        .expect("the caret stands in the field");
    t.platform()
        .deliver(PlatformInput::Keyboard(KeyEvent::new(
            KeyState::Down(KeyPress::First),
            Key::character("a"),
            Code::KeyA,
            EventTime::from_nanos(1),
        )))
        .deliver(PlatformInput::Ime(ImeEvent::Commit("日".into())));
    assert_eq!(controller.text(), "a日");
    t.pump();
    let typed = t
        .platform()
        .text_caret_area()
        .expect("the field has the focus");
    assert!(
        typed.origin.x > empty.origin.x,
        "the caret stands after the text: {typed:?}, {empty:?} before"
    );
    t.finish();
}

/// The tree a screen reader is told holds what an agent's node has no word for, and a request
/// made against it answers what came of it before any frame shows it.
#[test]
fn the_published_accessibility_tree_is_read_and_asked() {
    use flui_testing::a11y::{Action, ActionRequest, Role, TreeId};
    use flui_widgets::ActionOutcome;

    let opened = Rc::new(RefCell::new(0));
    let opens = Rc::clone(&opened);
    let mut t = Tester::mount(
        Semantics::new()
            .container(true)
            .role(SemanticsRole::Button)
            .label("Open")
            .on_click(move |_ctx| {
                let mut opened = opens.borrow_mut();
                *opened += 1;
                ActionOutcome::performed_if(*opened == 1)
            })
            .child(SizedBox::new(48.0, 48.0)),
    );
    let tree = t.platform().accessibility_tree();
    let buttons = tree.find_all_by_label("Open");
    assert_eq!(buttons.len(), 1, "{}", tree.describe());
    assert_eq!(buttons[0].role(), Role::Button);
    let request = |action| ActionRequest {
        action,
        target_tree: TreeId::ROOT,
        target_node: buttons[0].id(),
        data: None,
    };
    let frames = t.connection().now().frame;
    for expected in [ActionOutcome::Performed, ActionOutcome::NotPerformed] {
        let did = t.platform().accessibility_action(request(Action::Click));
        assert_eq!(did.expect("the button takes a click"), expected);
    }
    assert_eq!(
        t.connection().now().frame,
        frames,
        "a request runs no frame"
    );
    let refused = t.platform().accessibility_action(request(Action::Expand));
    assert!(refused.is_err(), "the button does not expand: {refused:?}");
    assert_eq!(*opened.borrow(), 2);
    t.expect_finding(
        flui_protocol::audit::AuditRule::NoKeyboard,
        "the button of the test is its semantics alone",
    );
    t.finish();
}

/// An action looked up while its node offered it answers, when it is run after the node left, that
/// nothing was done.
#[test]
fn an_action_resolved_before_its_node_left_does_nothing_after() {
    use flui_testing::a11y::{Action, ActionRequest, TreeId};
    use flui_widgets::ActionOutcome;

    let calls = Rc::new(RefCell::new(0));
    let button = || {
        let calls = Rc::clone(&calls);
        Semantics::new()
            .container(true)
            .label("Save")
            .on_click(move |_ctx| *calls.borrow_mut() += 1)
            .child(SizedBox::new(48.0, 48.0))
    };
    let mut t = Tester::mount(button());
    let tree = t.platform().accessibility_tree();
    let request = ActionRequest {
        action: Action::Click,
        target_tree: TreeId::ROOT,
        target_node: tree.find_by_label("Save").expect("it is published").id(),
        data: None,
    };
    let resolve = |t: &mut Tester| {
        let action = t.platform().resolve_accessibility_action(&request);
        action.expect("the button offers a click")
    };
    let (now, late) = (resolve(&mut t), resolve(&mut t));
    assert_eq!(*calls.borrow(), 0, "resolving runs nothing");
    let did = t.platform().run_accessibility_action(now);
    assert_eq!((did, *calls.borrow()), (Ok(ActionOutcome::Performed), 1));

    t.replace_root(SizedBox::new(10.0, 10.0));
    let did = t.platform().run_accessibility_action(late);
    assert_eq!((did, *calls.borrow()), (Ok(ActionOutcome::NotPerformed), 1));
    let gone = t.platform().resolve_accessibility_action(&request);
    assert!(gone.is_err(), "the node has left: {gone:?}");
    t.finish();
}

/// The screen reader's cursor tells the subtree it enters and leaves, at the next frame.
#[test]
fn the_assistive_cursor_is_told_to_the_subtree_it_enters_and_leaves() {
    let heard = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&heard);
    let mut t = Tester::mount(
        Semantics::new()
            .container(true)
            .label("Inbox")
            .on_assistive_focus_within(move |_ctx, within| record.borrow_mut().push(within))
            .child(SizedBox::new(48.0, 48.0)),
    );
    let tree = t.platform().accessibility_tree();
    let inbox = tree.find_by_label("Inbox").expect("it is published").id();
    for (to, told) in [(Some(inbox), true), (None, false)] {
        t.platform().move_assistive_focus(to);
        assert!(heard.borrow().is_empty(), "nothing before the frame");
        t.pump();
        assert_eq!(heard.take(), [told]);
    }
    t.finish();
}

/// The window's focus manager answers for the tree the window shows, and tells its listener of a
/// move the keyboard makes.
#[test]
fn the_focus_manager_follows_the_keyboard() {
    use flui_interaction::focus::FocusNode;
    use flui_widgets::Focus;

    let node = FocusNode::with_debug_label("field");
    let mut t = Tester::mount(Focus::new(SizedBox::new(48.0, 48.0)).focus_node(Rc::clone(&node)));
    let manager = t.platform().focus_manager();
    let moves = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&moves);
    let _listener = manager.listen(move |old, new| {
        seen.borrow_mut().push((old.is_some(), new.is_some()));
    });
    assert!(manager.primary_focus().is_none());
    t.press_keys(&["Tab"]);
    assert!(node.has_primary_focus());
    assert_eq!(*moves.borrow(), [(false, true)]);
    t.finish();
}

/// The pages of an application that opens `myapp:` links.
#[derive(flui_widgets::Routable, Debug, Clone, PartialEq)]
enum Place {
    #[route("/")]
    Home,
    #[route("/note/:id")]
    Note { id: u32 },
}

/// A `Router` over [`Place`], and the pages it built, in order.
fn places() -> (impl IntoView, Rc<RefCell<Vec<Place>>>) {
    let built = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&built);
    let router = flui_widgets::Router::new(Place::Home, move |place: &Place, _| {
        seen.borrow_mut().push(place.clone());
        SizedBox::new(10.0, 10.0).boxed()
    });
    (router, built)
}

/// A URL the application was launched with is its first page, one opened later is the next
/// frame's, and one it does not declare is refused.
#[test]
fn a_url_opens_its_page_at_launch_and_in_a_running_application() {
    use flui_view::navigation::{OpenDeclarations, OpenUrlRefused};

    let window = || TestWindow::default().opens(OpenDeclarations::new().url_schemes(&["myapp"]));
    let (router, built) = places();
    let mut t = Tester::mount_in(router, window().launched_with("myapp:///note/3"));
    assert!(built.borrow().contains(&Place::Note { id: 3 }), "{built:?}");
    built.take();
    assert_eq!(t.platform().open_url("myapp:///note/4"), Ok(()));
    t.pump();
    assert!(built.borrow().contains(&Place::Note { id: 4 }), "{built:?}");
    let refused = t.platform().open_url("other:///note/5");
    assert!(
        matches!(refused, Err(ref refused) if !matches!(refused, OpenUrlRefused::Navigation(_))),
        "{refused:?}"
    );
    t.finish();

    let (router, built) = places();
    Tester::mount_in(router, window()).finish();
    assert!(!built.borrow().contains(&Place::Note { id: 3 }));
}

/// A predictive Back is the window's while it has a page to go back to: a cancelled one leaves the
/// page, and a committed one pops it.
#[test]
fn a_back_gesture_pops_the_page_it_is_committed_on() {
    use flui_platform::{BackGestureEdge, BackGestureEvent};
    use flui_view::navigation::OpenDeclarations;

    let (router, _) = places();
    let window = TestWindow::default().opens(OpenDeclarations::new().url_schemes(&["myapp"]));
    let mut t = Tester::mount_in(router, window);
    let started = || BackGestureEvent::Started {
        edge: BackGestureEdge::Left,
        touch_x: 0.0,
        touch_y: 300.0,
    };
    assert!(
        !t.platform().back_gesture(started()),
        "nothing to go back to"
    );

    assert_eq!(t.platform().open_url("myapp:///note/4"), Ok(()));
    t.settle();
    for (end, still_there) in [
        (BackGestureEvent::Cancelled, true),
        (BackGestureEvent::Committed, false),
    ] {
        assert!(t.platform().back_gesture(started()));
        t.pump();
        let taken = t.platform().back_gesture(end);
        assert!(taken, "{end:?}");
        t.settle();
        assert_eq!(t.platform().handles_back(), still_there, "after {end:?}");
    }
    t.finish();
}

#[test]
#[should_panic(expected = "launched with a URL it refuses")]
fn a_launch_url_the_application_does_not_declare_fails_the_mount() {
    let (router, _) = places();
    let _t = Tester::mount_in(
        router,
        TestWindow::default().launched_with("myapp:///note/3"),
    );
}

/// `mount_in` and `mount_unobserved` accept a `WindowSpec` directly via `Into<TestWindow>` and
/// apply its size and scale.
#[test]
fn mount_in_and_mount_unobserved_accept_window_spec_directly() {
    let seen = Rc::new(RefCell::new(None));
    let mut t = Tester::mount_in(
        Reader {
            seen: Rc::clone(&seen),
        },
        WindowSpec::new(320, 240),
    );
    t.pump();
    let (media, _) = seen.borrow().clone().expect("first build ran");
    assert_eq!(media.size, Size::new(320.0, 240.0));
    assert_eq!(media.device_pixel_ratio, 1.0);
    t.finish();

    let seen_unobserved = Rc::new(RefCell::new(None));
    let mut unobserved = Tester::mount_unobserved(
        Reader {
            seen: Rc::clone(&seen_unobserved),
        },
        WindowSpec::phone(),
    );
    unobserved.pump();
    let (media_phone, _) = seen_unobserved.borrow().clone().expect("first build ran");
    assert_eq!(media_phone.size, Size::new(393.0, 852.0));
    assert_eq!(media_phone.device_pixel_ratio, 3.0);
    unobserved.finish();
}

/// A killed run delivers no close guard or session-end notice, cancels writes that had not landed,
/// and returns its `MemoryStorage` so a fresh `Tester` restores committed writes while a fresh
/// storage does not; `without_storage()` yields `None`.
#[test]
fn kill_skips_close_listeners_cancels_uncommitted_writes_and_returns_storage() {
    use std::cell::Cell;
    use std::task::{Context, Poll, Waker};

    use flui_platform::{HostNotice, StorageName};
    use flui_view::persist::{DecodeError, Document, Persisted};
    use flui_view::{HostNoticeSubscription, LifecycleContext, StatefulView, ViewState};

    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    struct Memo(String);

    impl Document for Memo {
        const NAME: StorageName = StorageName::from_static("scenario_kill_memo");
        const VERSION: u32 = 1;
        const MAX_BYTES: u64 = 64;

        fn initial() -> Self {
            Self(String::new())
        }

        fn encode(&self) -> Vec<u8> {
            self.0.as_bytes().to_vec()
        }

        fn decode(_version: u32, bytes: &[u8]) -> Result<Self, DecodeError> {
            String::from_utf8(bytes.to_vec())
                .map(Self)
                .map_err(|err| DecodeError::new(err.to_string()))
        }
    }

    #[derive(Default)]
    struct SessionProbe {
        memo: Option<Persisted<Memo>>,
        session_ended: usize,
        notices: Option<HostNoticeSubscription>,
    }

    #[derive(Clone, StatefulView)]
    struct MemoApp {
        session_probe: Rc<RefCell<SessionProbe>>,
    }

    struct MemoState(MemoApp);

    impl StatefulView for MemoApp {
        type State = MemoState;
        fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
            MemoState(self.clone())
        }
    }

    impl ViewState<MemoApp> for MemoState {
        fn init_state(&mut self, ctx: &dyn LifecycleContext) {
            let session_probe = Rc::clone(&self.0.session_probe);
            let notices = ctx
                .lifecycle_handle()
                .expect("hosted window has a lifecycle")
                .subscribe_notices(move |notice| {
                    if matches!(notice, HostNotice::SessionEnded) {
                        session_probe.borrow_mut().session_ended += 1;
                    }
                })
                .expect("window is open");
            let mut slot = self.0.session_probe.borrow_mut();
            slot.memo = Some(Persisted::open(ctx));
            slot.notices = Some(notices);
        }

        fn build(&self, _view: &MemoApp, _ctx: &dyn BuildContext) -> impl IntoView {
            SizedBox::new(40.0, 40.0)
        }
    }

    fn poll_until_ready<F: std::future::Future>(t: &mut Tester, future: F) -> F::Output {
        let mut future = std::pin::pin!(future);
        let mut cx = Context::from_waker(Waker::noop());
        for _ in 0..20 {
            if let Poll::Ready(out) = future.as_mut().poll(&mut cx) {
                return out;
            }
            t.pump();
        }
        panic!("future did not settle within 20 frames");
    }

    let close_consulted = Rc::new(Cell::new(0usize));
    let consulted = Rc::clone(&close_consulted);
    let window = TestWindow::default().close_request_handler(
        flui_runtime::owner_turn::CloseRequestHandler::new(move |_| {
            consulted.set(consulted.get() + 1);
            flui_runtime::owner_turn::CloseResponse::Close
        }),
    );

    let session_probe = Rc::new(RefCell::new(SessionProbe::default()));
    let mut t = Tester::mount_in(
        MemoApp {
            session_probe: Rc::clone(&session_probe),
        },
        window,
    );
    let memo = session_probe.borrow().memo.clone().expect("opened");
    assert_eq!(
        *poll_until_ready(&mut t, memo.load()).expect("fresh load"),
        Memo(String::new())
    );
    memo.set(Memo("committed".to_owned()))
        .expect("set committed");
    t.settle();

    let held = t.storage().expect("mounted with storage").hold_writes();
    memo.set(Memo("uncommitted".to_owned()))
        .expect("set uncommitted");
    t.pump();

    let storage = t.kill().expect("kill returns backing storage");
    assert_eq!(close_consulted.get(), 0, "kill must not run close handler");
    assert_eq!(
        session_probe.borrow().session_ended,
        0,
        "kill must not deliver SessionEnded"
    );
    drop(held);

    // Relaunch over the returned storage: committed write survives, uncommitted does not.
    let seen2 = Rc::new(RefCell::new(SessionProbe::default()));
    let mut t2 = Tester::mount_in(
        MemoApp {
            session_probe: Rc::clone(&seen2),
        },
        TestWindow::default().storage(storage),
    );
    let memo2 = seen2.borrow().memo.clone().expect("opened");
    assert_eq!(
        *poll_until_ready(&mut t2, memo2.load()).expect("reloaded"),
        Memo("committed".to_owned())
    );
    t2.finish();

    // Fresh storage does not restore the previous session.
    let seen3 = Rc::new(RefCell::new(SessionProbe::default()));
    let mut t3 = Tester::mount_in(
        MemoApp {
            session_probe: Rc::clone(&seen3),
        },
        TestWindow::default(),
    );
    let memo3 = seen3.borrow().memo.clone().expect("opened");
    assert_eq!(
        *poll_until_ready(&mut t3, memo3.load()).expect("fresh load"),
        Memo(String::new())
    );
    t3.finish();

    // `without_storage()` exposes no storage and returns `None` from `kill`.
    let t4 = Tester::mount_in(SizedBox::shrink(), TestWindow::default().without_storage());
    assert!(t4.storage().is_none());
    assert!(t4.kill().is_none());
}

/// `request_quit` respects close holds until released, `end_session` closes past holds on desktop
/// and leaves browser windows open, and `is_closed` reports the window state.
#[test]
fn request_quit_and_end_session_follow_close_and_browser_rules() {
    use flui_platform::HostNotice;
    use flui_view::{CloseHold, LifecycleContext, StatefulView, ViewState};

    #[derive(Default)]
    struct GuardState {
        hold: Option<CloseHold>,
        session_ended: usize,
        notices: Option<flui_view::HostNoticeSubscription>,
    }

    #[derive(Clone, StatefulView)]
    struct Guarded {
        hold_close: bool,
        state: Rc<RefCell<GuardState>>,
    }

    struct GuardedState(Guarded);

    impl StatefulView for Guarded {
        type State = GuardedState;
        fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
            GuardedState(self.clone())
        }
    }

    impl ViewState<Guarded> for GuardedState {
        fn init_state(&mut self, ctx: &dyn LifecycleContext) {
            let guard = ctx.close_guard().expect("hosted window has a close guard");
            let state = Rc::clone(&self.0.state);
            let notices = ctx
                .lifecycle_handle()
                .expect("hosted window has a lifecycle")
                .subscribe_notices(move |notice| {
                    if matches!(notice, HostNotice::SessionEnded) {
                        state.borrow_mut().session_ended += 1;
                    }
                })
                .expect("window is open");
            let mut slot = self.0.state.borrow_mut();
            slot.hold = self.0.hold_close.then(|| guard.hold());
            slot.notices = Some(notices);
        }

        fn build(&self, _view: &Guarded, _ctx: &dyn BuildContext) -> impl IntoView {
            SizedBox::new(40.0, 40.0)
        }
    }

    // 1. `request_quit` waits for a close hold, then closes once the hold drops.
    let state = Rc::new(RefCell::new(GuardState::default()));
    let mut t = Tester::mount(Guarded {
        hold_close: true,
        state: Rc::clone(&state),
    });
    assert!(!t.is_closed());
    t.platform().request_quit();
    t.pump();
    assert!(!t.is_closed(), "close hold defers request_quit");
    state.borrow_mut().hold.take();
    t.pump();
    assert!(t.is_closed(), "releasing the hold lets request_quit close");
    t.finish();

    // 2. `end_session` closes past a hold on desktop and delivers SessionEnded.
    let state = Rc::new(RefCell::new(GuardState::default()));
    let mut t = Tester::mount(Guarded {
        hold_close: true,
        state: Rc::clone(&state),
    });
    let _answer = t.platform().end_session();
    assert_eq!(state.borrow().session_ended, 1);
    assert!(t.is_closed(), "desktop end_session closes past a hold");
    t.finish();

    // 3. `in_browser()` delivers SessionEnded alone and keeps the window open.
    let state = Rc::new(RefCell::new(GuardState::default()));
    let mut t = Tester::mount_in(
        Guarded {
            hold_close: false,
            state: Rc::clone(&state),
        },
        TestWindow::default().in_browser(),
    );
    let _answer = t.platform().end_session();
    assert_eq!(state.borrow().session_ended, 1);
    assert!(!t.is_closed(), "browser end_session leaves the window open");
    t.finish();
}

/// `background` and `foreground` require a non-browser phone window, reject duplicate transitions,
/// and drive the phone lifecycle in order.
#[test]
fn background_and_foreground_require_phone_and_drive_lifecycle() {
    use flui_platform::TargetPlatform;
    use flui_view::AppLifecycleState::{Hidden, Inactive, Paused, Resumed};
    use flui_view::{LifecycleContext, StatefulView, ViewState};

    for (label, window) in [
        ("default", TestWindow::default()),
        (
            "desktop",
            TestWindow::new(WindowSpec::desktop().platform(TargetPlatform::Linux)),
        ),
        (
            "browser_on_ios",
            TestWindow::new(WindowSpec::phone().platform(TargetPlatform::iOS)).in_browser(),
        ),
    ] {
        let mut t = Tester::mount_in(SizedBox::shrink(), window);
        let bg = t.platform().try_background();
        assert!(
            matches!(bg, Err(TestError::NotAPhone { .. })),
            "{label}: expected NotAPhone, got {bg:?}"
        );
        drop(bg);
        let fg = t.platform().try_foreground();
        assert!(
            matches!(fg, Err(TestError::NotAPhone { .. })),
            "{label}: expected NotAPhone, got {fg:?}"
        );
        drop(fg);
        t.finish();
    }

    #[derive(Clone, StatefulView)]
    struct LifeLog {
        events: Rc<RefCell<Vec<flui_view::AppLifecycleState>>>,
    }

    struct LifeLogState {
        _sub: Option<flui_view::LifecycleSubscription>,
    }

    impl StatefulView for LifeLog {
        type State = LifeLogState;
        fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
            let events = Rc::clone(&self.events);
            let (_, sub) = ctx
                .lifecycle_handle()
                .expect("hosted window has a lifecycle")
                .subscribe(move |state| events.borrow_mut().push(state))
                .expect("window is open");
            LifeLogState { _sub: Some(sub) }
        }
    }

    impl ViewState<LifeLog> for LifeLogState {
        fn build(&self, _view: &LifeLog, _ctx: &dyn BuildContext) -> impl IntoView {
            SizedBox::new(20.0, 20.0)
        }
    }

    let events = Rc::new(RefCell::new(Vec::new()));
    let mut t = Tester::mount_in(
        LifeLog {
            events: Rc::clone(&events),
        },
        WindowSpec::phone().platform(TargetPlatform::Android),
    );
    events.borrow_mut().clear();

    let fg_first = t.platform().try_foreground();
    assert!(
        matches!(fg_first, Err(TestError::InForeground { .. })),
        "{fg_first:?}"
    );
    drop(fg_first);

    let _answer = t.platform().background();
    assert!(!t.is_closed(), "phone background leaves the window open");
    assert_eq!(events.borrow().as_slice(), [Inactive, Hidden, Paused]);
    events.borrow_mut().clear();

    let bg_again = t.platform().try_background();
    assert!(
        matches!(bg_again, Err(TestError::InBackground { .. })),
        "{bg_again:?}"
    );
    drop(bg_again);

    t.platform().foreground();
    assert_eq!(events.borrow().as_slice(), [Hidden, Inactive, Resumed]);
    t.finish();
}

/// Finding or expecting an identifier placed on a lifted generic node returns
/// `TestError::UnpublishedIdentifier` with the right remediation hint, while `gone()` still
/// passes.
#[test]
fn unpublished_identifier_explains_lifted_nodes_and_controls() {
    use flui_testing::scenario::matcher;
    use flui_widgets::{Column, RawButton, Row, Text};

    let view = Column::new(vec![
        Semantics::new()
            .container(true)
            .identifier("bare-lifted")
            .child(SizedBox::new(20.0, 20.0))
            .boxed(),
        RawButton::new(Row::new(vec![
            Semantics::new()
                .container(true)
                .identifier("inside-button")
                .child(SizedBox::new(16.0, 16.0))
                .boxed(),
            Text::new("Submit").boxed(),
        ]))
        .on_pressed(|_| {})
        .boxed(),
    ]);

    let mut t = Tester::mount(view);

    // 1. Bare lifted node: `try_read` and `try_expect` both explain why.
    let err = t.try_read(&find::id("bare-lifted")).expect_err("lifted");
    assert!(
        matches!(
            &err,
            TestError::UnpublishedIdentifier {
                identifier,
                control: None,
                ..
            } if identifier == "bare-lifted"
        ),
        "{err:?}"
    );
    assert!(
        err.to_string()
            .contains("Give that node a role other than generic or presentation"),
        "{err}"
    );
    drop(err);

    let exp_err = t
        .try_expect(&find::id("bare-lifted"), matcher::exists())
        .expect_err("lifted");
    assert!(
        matches!(
            &exp_err,
            TestError::UnpublishedIdentifier {
                identifier,
                control: None,
                ..
            } if identifier == "bare-lifted"
        ),
        "{exp_err:?}"
    );
    drop(exp_err);

    // 2. Lifted node inside a control names the control in its remediation.
    let btn_err = t
        .try_read(&find::id("inside-button"))
        .expect_err("lifted inside button");
    assert!(
        matches!(
            &btn_err,
            TestError::UnpublishedIdentifier {
                identifier,
                control: Some(_),
                ..
            } if identifier == "inside-button"
        ),
        "{btn_err:?}"
    );
    assert!(
        btn_err
            .to_string()
            .contains("Give the identifier to the control it is inside"),
        "{btn_err}"
    );
    drop(btn_err);

    // 3. Lifted scope (`within`) is also reported.
    let scope_err = t
        .try_read(&find::text("Absent").within(find::id("bare-lifted")))
        .expect_err("lifted scope");
    assert!(
        matches!(
            &scope_err,
            TestError::UnpublishedIdentifier { identifier, .. } if identifier == "bare-lifted"
        ),
        "{scope_err:?}"
    );
    drop(scope_err);

    // 4. `gone()` still passes for a lifted identifier (ADR-0240 §3).
    t.expect(&find::id("bare-lifted"), matcher::gone());
    t.finish();
}

/// `is_visible` returns true when at least one match is visible even if another match is
/// clipped off-screen, returns false when all matches are hidden or absent, and advances no
/// frames or virtual clock.
#[test]
fn is_visible_checks_any_match_without_advancing_clock() {
    use flui_widgets::{Column, SingleChildScrollView, Text};

    let view = SingleChildScrollView::new().child(Column::new(vec![
        Text::new("Dup").boxed(),
        SizedBox::new(100.0, 900.0).boxed(),
        Text::new("Dup").boxed(),
        Text::new("Offscreen").boxed(),
    ]));
    let mut t = Tester::mount_in(view, WindowSpec::new(300, 200));
    let before = t.connection().now();

    assert!(
        t.is_visible(&find::text("Dup").all()),
        "one visible match suffices even when a second match is off-screen"
    );
    assert!(
        !t.is_visible(&find::text("Offscreen").all()),
        "off-screen match is not visible"
    );
    assert!(
        !t.is_visible(&find::text("Absent").all()),
        "absent element is not visible"
    );
    assert_eq!(
        t.connection().now(),
        before,
        "is_visible is an immediate read and advances neither frames nor clock"
    );
    t.finish();
}

/// A lifecycle subscriber that panics during `try_background` still lets the remaining
/// background transitions complete and commits `in_background` so a retry is refused and
/// `foreground` brings the window back.
#[test]
fn background_subscriber_panic_completes_transition_and_commits_state() {
    use std::cell::Cell;

    use flui_foundation::panic::catch;
    use flui_view::AppLifecycleState::{Hidden, Inactive, Paused, Resumed};
    use flui_view::{LifecycleContext, StatefulView, ViewState};

    #[derive(Clone, StatefulView)]
    struct PanickingLife {
        events: Rc<RefCell<Vec<flui_view::AppLifecycleState>>>,
        panic_once: Rc<Cell<bool>>,
    }

    struct PanickingLifeState {
        _sub: Option<flui_view::LifecycleSubscription>,
    }

    impl StatefulView for PanickingLife {
        type State = PanickingLifeState;
        fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
            let events = Rc::clone(&self.events);
            let panic_once = Rc::clone(&self.panic_once);
            let (_, sub) = ctx
                .lifecycle_handle()
                .expect("hosted window has a lifecycle")
                .subscribe(move |state| {
                    events.borrow_mut().push(state);
                    assert!(
                        !(state == Inactive && panic_once.replace(false)),
                        "subscriber panics on Inactive"
                    );
                })
                .expect("window is open");
            PanickingLifeState { _sub: Some(sub) }
        }
    }

    impl ViewState<PanickingLife> for PanickingLifeState {
        fn build(&self, _view: &PanickingLife, _ctx: &dyn BuildContext) -> impl IntoView {
            SizedBox::new(20.0, 20.0)
        }
    }

    let events = Rc::new(RefCell::new(Vec::new()));
    let mut t = Tester::mount_in(
        PanickingLife {
            events: Rc::clone(&events),
            panic_once: Rc::new(Cell::new(true)),
        },
        WindowSpec::phone().platform(TargetPlatform::Android),
    );
    events.borrow_mut().clear();

    let caught = catch(std::panic::AssertUnwindSafe(|| {
        let _ = t.platform().try_background();
    }));
    assert!(caught.is_err(), "first panic must be re-raised");
    assert_eq!(
        events.borrow().as_slice(),
        [Inactive, Hidden, Paused],
        "remaining lifecycle transitions complete despite the first subscriber panic"
    );

    let retry = t.platform().try_background();
    assert!(
        matches!(retry, Err(TestError::InBackground { .. })),
        "in_background must be committed after the completed transition: {retry:?}"
    );
    drop(retry);

    events.borrow_mut().clear();
    t.platform().foreground();
    assert_eq!(events.borrow().as_slice(), [Hidden, Inactive, Resumed]);
    // Do not call `finish()`: the caught panic poisoned the tester's report.
}

/// A composition is marked in the field, its caret stands where the input method put it, and one
/// with no caret hides the field's.
#[test]
fn a_composition_is_marked_and_its_caret_follows_the_input_method() {
    use flui_testing::scenario::{InspectLevel, InspectValue};
    use flui_widgets::{RawTextField, TextEditingController};

    fn editable(t: &mut Tester, name: &str) -> Option<InspectValue> {
        let reading = t.inspect_render_tree(InspectLevel::Debug);
        let node = reading
            .nodes
            .iter()
            .find(|node| node.kind == "RenderEditable")
            .expect("the field has an editable render object");
        node.fields
            .iter()
            .find(|field| field.name == name)
            .map(|field| field.value.clone())
    }

    let controller = TextEditingController::with_text("Trip ");
    let mut t = Tester::mount(
        Semantics::new()
            .label("Input")
            .identifier("ime-input")
            .child(RawTextField::new(controller.clone())),
    );
    t.tap(&find::id("ime-input"));
    t.press_keys(&["End"]);
    t.compose("とう", Some(1));
    assert_eq!(controller.composing_range(), Some(5..11));
    assert_eq!(
        editable(&mut t, "caret_byte_offset"),
        Some(InspectValue::Uint(8)),
        "the caret is one character into the composition"
    );
    assert_eq!(
        editable(&mut t, "show_caret"),
        Some(InspectValue::Bool(true))
    );

    t.compose("東京", None);
    assert_eq!(
        editable(&mut t, "show_caret"),
        Some(InspectValue::Bool(false)),
        "a composition without a caret hides it"
    );

    t.commit_composition("東京");
    assert_eq!(controller.text(), "Trip 東京");
    assert_eq!(controller.composing_range(), None);
    t.finish();
}

/// A control inside a disabled group is not enabled, though its own node says nothing of it.
#[test]
fn a_control_disabled_through_an_ancestor_is_not_enabled() {
    use flui_testing::scenario::matcher;
    use flui_widgets::{RawButton, Text};

    let mut t = Tester::mount(
        Semantics::new()
            .container(true)
            .enabled(false)
            .label("Group")
            .child(RawButton::new(Text::new("Inside")).on_pressed(|_| {})),
    );
    t.expect(&find::button("Inside"), matcher::disabled());
    drop(
        t.try_expect(&find::button("Inside"), matcher::enabled())
            .expect_err("the group disables it"),
    );
    t.finish();
}

/// An identifier that a published node carries too is explained only where the published node is
/// not the one asked for.
#[test]
fn an_identifier_on_a_lifted_and_a_published_node_blames_the_lifted_one_alone() {
    use flui_testing::scenario::matcher;
    use flui_widgets::{Column, RawButton};

    let lifted = |identifier: &str| Semantics::new().container(true).identifier(identifier);
    let mut t = Tester::mount(Column::new((
        RawButton::new(
            lifted("save").child(
                Semantics::new()
                    .container(true)
                    .label("Save")
                    .child(SizedBox::new(40.0, 20.0)),
            ),
        )
        .on_pressed(|_| {}),
        Semantics::new()
            .container(true)
            .role(SemanticsRole::Group)
            .identifier("legend")
            .child(SizedBox::new(24.0, 16.0)),
        lifted("legend").child(SizedBox::new(24.0, 16.0)),
        // "save" outside the button too, which the read meets first.
        lifted("save").child(SizedBox::new(24.0, 16.0)),
    )));

    let save = t.try_read(&find::id("save")).expect_err("a lifted node");
    assert!(
        save.to_string()
            .contains("Give the identifier to the control"),
        "the fix names the button the identifier is in: {save}"
    );
    drop(save);

    // The target's own identifier is the likely reason even where a published node carries it.
    let own = t
        .try_read(&find::id("legend").within(find::button("Save")))
        .expect_err("no legend in the button");
    assert!(
        matches!(&own, TestError::UnpublishedIdentifier { identifier, .. } if identifier == "legend"),
        "{own:?}"
    );
    drop(own);

    // The published node answers a read, and a failed expectation of it is its own.
    let _ = t.read(&find::id("legend"));
    let present = t
        .try_expect(&find::id("legend"), matcher::gone())
        .expect_err("it is shown");
    assert!(
        !matches!(present, TestError::UnpublishedIdentifier { .. }),
        "{present:?}"
    );
    drop(present);

    // A scope that a published node satisfies is not the reason a lookup misses.
    let missed = t
        .try_read(&find::button("Nope").within(find::id("legend")))
        .expect_err("no such button");
    assert!(matches!(missed, TestError::NotFound { .. }), "{missed:?}");
    drop(missed);
    t.finish();
}

/// A window with text services says that a field takes input and what the field is, as one whose
/// input method is only told of it does, and the services reach the field's own text.
#[test]
fn text_services_edit_the_focused_field_through_its_store() {
    use flui_interaction::focus::FocusNode;
    use flui_platform::text::store::{LockGrant, LockOutcome, LockTiming, SelectionUi};
    use flui_testing::text_store_host::StoreHostCall;
    use flui_widgets::{EditableText, Semantics, TextEditingController};

    let controller = TextEditingController::with_text("a");
    let node = FocusNode::with_debug_label("field");
    let mut t = Tester::mount_in(
        Semantics::new()
            .label("Name")
            .child(EditableText::new(controller.clone(), Rc::clone(&node))),
        TestWindow::new(WindowSpec::default()).text_services(SelectionUi::Field),
    );
    assert!(!t.platform().takes_text(), "no field has the focus");
    assert_eq!(t.platform().text_field_status(), None);

    let _ = node.request_focus();
    t.pump();
    assert!(t.platform().takes_text());
    let services = t.platform().text_services();
    assert_eq!(services.calls().last(), Some(&StoreHostCall::Focus));
    let store = services.focused_store().expect("the field is served");
    assert_eq!(t.platform().text_field_status(), Some(store.status()));
    let outcome = store.request_lock(
        LockGrant::read_write(|session| {
            session.insert_at_selection("日").expect("in range");
        }),
        LockTiming::Sync,
    );
    assert_eq!(outcome, Ok(LockOutcome::Granted));
    assert_eq!(controller.text(), "a日");
    t.finish();
}
