//! `CollapsingHeader` (ADR-0209, a participant of the nested scroll
//! channel): rows of the `nested_scroll_channel` table in `contracts.rs`,
//! each pointer row driven by touch and mouse scripts.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use flui_animation::Vsync;
use flui_foundation::{ValueListenable, ValueNotifier};
use flui_interaction::focus::FocusNode;
use flui_interaction::gesture::RemainderHandoff;
use flui_interaction::gesture::{
    GestureProfiles, GestureSettings, GestureSettingsSource, GestureValues,
};
use flui_objects::StackFit;
use flui_semantics::SemanticsRole;
use flui_testing::a11y::{Action, ActionRequest, Role, TreeId};
use flui_view::environment::VsyncScope;
use flui_view::{BoxedView, ViewExt};
use flui_widgets::{
    Alternative, CollapsingHeader, Column, ControlSpec, Focus, GestureAlternatives, HeaderExtents,
    HeaderExtentsError, HeaderOrder, IndexedStack, NestedScroll, PageSnap, RefreshController,
    RefreshIndicator, RefreshIntent, ScrollCause, ScrollController, ScrollEndReason, ScrollView,
    Scrollbar, Semantics, SingleChildScrollView, SizedBox, ValueListenableBuilder,
    ViewportFraction,
};

use crate::common::LaidOut;
use crate::nested_scroll::{
    DEVICES, Device, Probe, Seen, at, drag, mounted, remainder_preset, seq, settle, show, slow,
};
use flui_protocol::wire::ActionName;
use flui_testing::scenario::{Tester, find};

/// The header's extents in every row but the degenerate one.
const COLLAPSED: f64 = 56.0;
const EXPANDED: f64 = 200.0;
/// The rows of the body, each this tall.
const ROWS: usize = 8;
const ROW: f64 = 100.0;
/// The pull a refresh indicator above the header refreshes at: short enough that one contact
/// opens the header and pulls past it.
const THRESHOLD: f64 = 30.0;

/// What a screen's rows read beside the window: the list's controller, the focus nodes whose
/// geometry places the body and the rows, and the probe above the header.
struct Parts {
    list: ScrollController,
    /// The body's geometry: its top is the header's extent.
    body: Rc<FocusNode>,
    rows: Vec<Rc<FocusNode>>,
    compose: Rc<FocusNode>,
    probe: Rc<Probe>,
}

impl Parts {
    fn extent(&self) -> f64 {
        self.body.rect().top()
    }

    fn row_top(&self, index: usize) -> f64 {
        self.rows[index].rect().top()
    }
}

/// A 300×300 window's content: a header of `extents` with a "Compose" button near its bottom,
/// above a list of labelled, focusable rows, with a probe above both.
fn screen_tree(
    extents: HeaderExtents,
    configure: impl FnOnce(CollapsingHeader) -> CollapsingHeader,
    presets: Option<GestureProfiles>,
    scrollbar: bool,
) -> (BoxedView, Parts) {
    let (list, probe) = (ScrollController::new(), Probe::new());
    let body = FocusNode::with_debug_label("body");
    let compose = FocusNode::with_debug_label("compose");
    let rows: Vec<Rc<FocusNode>> = (0..ROWS)
        .map(|_| FocusNode::with_debug_label("row"))
        .collect();
    let header = Column::new(vec![
        SizedBox::new(300.0, 150.0).boxed(),
        Semantics::new()
            .container(true)
            .role(SemanticsRole::Button)
            .label("Compose")
            .child(Focus::new(SizedBox::new(300.0, 40.0)).focus_node(Rc::clone(&compose)))
            .boxed(),
        SizedBox::new(300.0, 10.0).boxed(),
    ]);
    let content = Column::new(
        rows.iter()
            .enumerate()
            .map(|(index, node)| {
                Semantics::new()
                    .container(true)
                    .label(format!("Row {index}"))
                    .child(Focus::new(SizedBox::new(300.0, ROW)).focus_node(Rc::clone(node)))
                    .boxed()
            })
            .collect::<Vec<_>>(),
    );
    let scrollable = Focus::new(
        SingleChildScrollView::new()
            .controller(list.clone())
            .child(content),
    )
    .focus_node(Rc::clone(&body))
    .can_request_focus(false)
    .skip_traversal(true);
    let scrollable: BoxedView = if scrollbar {
        Scrollbar::new(scrollable).thumb_visibility(true).boxed()
    } else {
        scrollable.boxed()
    };
    let header =
        configure(CollapsingHeader::new(extents, header, scrollable)).semantic_label("Inbox");
    let tree: BoxedView = NestedScroll::new(probe.connection(), header).boxed();
    let tree = match presets {
        Some(presets) => crate::scroll::FlingProfile {
            provider: GestureSettingsSource::new(presets).provider(),
            child: tree,
        }
        .boxed(),
        None => tree,
    };
    let parts = Parts {
        list,
        body,
        rows,
        compose,
        probe,
    };
    (tree, parts)
}

/// The screen on the scenario tester.
struct Screen {
    t: Tester,
    parts: Parts,
}

impl std::ops::Deref for Screen {
    type Target = Parts;
    fn deref(&self) -> &Parts {
        &self.parts
    }
}

impl Screen {
    fn new(
        extents: HeaderExtents,
        configure: impl FnOnce(CollapsingHeader) -> CollapsingHeader,
    ) -> Self {
        Self::build(extents, configure, None, false)
    }

    /// The screen with a scrollbar over its list.
    fn with_scrollbar(extents: HeaderExtents) -> Self {
        Self::build(extents, |header| header, None, true)
    }

    fn under(
        extents: HeaderExtents,
        configure: impl FnOnce(CollapsingHeader) -> CollapsingHeader,
        presets: Option<GestureProfiles>,
    ) -> Self {
        Self::build(extents, configure, presets, false)
    }

    fn build(
        extents: HeaderExtents,
        configure: impl FnOnce(CollapsingHeader) -> CollapsingHeader,
        presets: Option<GestureProfiles>,
        scrollbar: bool,
    ) -> Self {
        let (tree, parts) = screen_tree(extents, configure, presets, scrollbar);
        Self {
            t: show(300.0, 300.0, tree),
            parts,
        }
    }

    fn settle(&mut self) {
        self.t.settle();
    }

    /// A drag that ends at rest, then everything settles.
    fn drag_up(&mut self, device: Device, distance: f64) {
        self.t.perform(&seq::slow(
            device,
            at(150.0, 290.0),
            at(150.0, 290.0 - distance),
        ));
        self.settle();
    }

    fn drag_down(&mut self, device: Device, distance: f64) {
        self.t.perform(&seq::slow(
            device,
            at(150.0, 290.0 - distance),
            at(150.0, 290.0),
        ));
        self.settle();
    }
}

/// The screen on a host of the test's own, for the rows that read what the scenario tester has
/// no name for: the scroll actions `ScrollUp` and `ScrollDown` a node offers and takes, and the
/// window's device pixel ratio.
struct HostScreen {
    laid: LaidOut,
    parts: Parts,
}

impl std::ops::Deref for HostScreen {
    type Target = Parts;
    fn deref(&self) -> &Parts {
        &self.parts
    }
}

impl HostScreen {
    fn new(
        extents: HeaderExtents,
        configure: impl FnOnce(CollapsingHeader) -> CollapsingHeader,
    ) -> Self {
        let (tree, parts) = screen_tree(extents, configure, None, false);
        let vsync = Vsync::new();
        let mut laid = mounted(VsyncScope::new(vsync.clone(), tree).boxed(), vsync);
        laid.tick();
        Self { laid, parts }
    }

    fn settle(&mut self) {
        settle(&mut self.laid);
    }

    fn drag_up(&mut self, device: Device, distance: f64) {
        self.laid
            .replay(&slow(device, at(150.0, 290.0), at(150.0, 290.0 - distance)));
        self.settle();
    }

    fn drag_down(&mut self, device: Device, distance: f64) {
        self.laid
            .replay(&slow(device, at(150.0, 290.0 - distance), at(150.0, 290.0)));
        self.settle();
    }

    fn act(&self, action: Action, node: flui_testing::a11y::NodeId) {
        self.laid
            .invoke_semantics_action(ActionRequest {
                action,
                target_tree: TreeId::ROOT,
                target_node: node,
                data: None,
            })
            .expect("the request resolves");
    }
}

fn extents() -> HeaderExtents {
    HeaderExtents::try_new(COLLAPSED, EXPANDED).expect("ordered, finite extents")
}

fn near(value: f64, expected: f64) -> bool {
    (value - expected).abs() <= 0.5
}

/// A scroll toward the content's end collapses the header before the
/// content moves by default, and only once the content has reached its end
/// with `AfterContent`, in a later sequence under the default latch.
pub(crate) fn collapsing_header_collapses_before_or_after_the_content() {
    for device in DEVICES {
        let mut screen = Screen::new(extents(), |header| header);
        let list = screen.list.clone();
        let body = Rc::clone(&screen.body);
        let moved_early = Cell::new(false);
        seq::slow_stepped(
            &mut screen.t,
            device,
            at(150.0, 290.0),
            at(150.0, 40.0),
            || {
                if list.pixels() > 0.0 && body.rect().top() > COLLAPSED + 0.5 {
                    moved_early.set(true);
                }
            },
        );
        screen.settle();
        assert!(
            near(screen.extent(), COLLAPSED),
            "{device:?}: the drag collapsed the header, at {}",
            screen.extent()
        );
        assert!(
            screen.list.pixels() > 50.0,
            "{device:?}: and moved the list with the rest, at {}",
            screen.list.pixels()
        );
        assert!(
            !moved_early.get(),
            "{device:?}: the list waited until the header had collapsed"
        );

        let mut screen = Screen::new(extents(), |header| {
            header.collapses(HeaderOrder::AfterContent)
        });
        screen.drag_up(device, 200.0);
        assert!(
            screen.list.pixels() > 150.0,
            "{device:?}: after the content, the list moves first, at {}",
            screen.list.pixels()
        );
        assert_eq!(screen.extent(), EXPANDED, "{device:?}: the header waits");
        let end = ROWS as f64 * ROW - (300.0 - EXPANDED);
        screen.list.jump_to(end).expect("no build is running");
        screen.t.pump();
        screen.drag_up(device, 100.0);
        assert!(
            screen.extent() < EXPANDED - 50.0,
            "{device:?}: at the content's end the next scroll collapses the header, at {}",
            screen.extent()
        );
    }
}

/// A body narrower than the window is dragged from beside it: the body's scroll view fills what
/// the header leaves, across the scroll as well.
pub(crate) fn collapsing_header_takes_a_drag_beside_a_narrow_body() {
    for device in DEVICES {
        let list = ScrollController::new();
        let mut t = show(
            300.0,
            300.0,
            CollapsingHeader::new(
                extents(),
                SizedBox::new(300.0, EXPANDED),
                SingleChildScrollView::new()
                    .controller(list.clone())
                    .child(SizedBox::new(100.0, 2000.0)),
            ),
        );
        t.perform(&seq::slow(device, at(250.0, 290.0), at(250.0, 40.0)));
        t.settle();
        assert!(
            list.pixels() > 50.0,
            "{device:?}: the drag collapsed the header and moved the body with the rest, at {}",
            list.pixels()
        );
        t.finish();
    }
}

/// A scroll toward the start expands the header only once the content is
/// back at its start by default, and before the content moves with
/// `BeforeContent`; under the mid-drag hand-off preset the header expands
/// within the same contact once the content reaches its start.
pub(crate) fn collapsing_header_expands_first_or_last() {
    for device in DEVICES {
        for order in [HeaderOrder::AfterContent, HeaderOrder::BeforeContent] {
            let mut screen = Screen::new(extents(), |header| header.expands(order));
            screen.drag_up(device, 250.0);
            assert!(
                near(screen.extent(), COLLAPSED),
                "{device:?}/{order:?}: collapsed"
            );
            let scrolled = screen.list.pixels();
            assert!(
                scrolled > 50.0,
                "{device:?}/{order:?}: the list moved, at {scrolled}"
            );
            screen.drag_down(device, 40.0);
            match order {
                HeaderOrder::AfterContent => {
                    assert!(
                        screen.list.pixels() < scrolled - 10.0,
                        "{device:?}: the list moves back first, at {}",
                        screen.list.pixels()
                    );
                    assert!(
                        near(screen.extent(), COLLAPSED),
                        "{device:?}: while the header stays collapsed, at {}",
                        screen.extent()
                    );
                    screen.list.jump_to(0.0).expect("no build is running");
                    screen.t.pump();
                    screen.drag_down(device, 100.0);
                    assert!(
                        screen.extent() > COLLAPSED + 50.0,
                        "{device:?}: at the content's start the header expands, at {}",
                        screen.extent()
                    );
                }
                HeaderOrder::BeforeContent => {
                    assert_eq!(
                        screen.list.pixels(),
                        scrolled,
                        "{device:?}: the list waits while the header expands"
                    );
                    assert!(
                        screen.extent() > COLLAPSED + 10.0,
                        "{device:?}: the header expands first, at {}",
                        screen.extent()
                    );
                }
            }
        }

        let preset = GestureProfiles::uniform(
            GestureSettings::try_from_values(GestureValues {
                remainder_handoff: RemainderHandoff::AtEdgeWithinSequence,
                ..GestureSettings::default().values()
            })
            .expect("the default values with another remainder rule"),
        );
        let mut screen = Screen::under(extents(), |header| header, Some(preset));
        screen.drag_up(device, 200.0);
        let scrolled = screen.list.pixels();
        assert!(near(screen.extent(), COLLAPSED) && scrolled > 20.0);
        screen.drag_down(device, scrolled + 100.0);
        assert_eq!(
            screen.list.pixels(),
            0.0,
            "{device:?}: the list reached its start"
        );
        assert!(
            screen.extent() > COLLAPSED + 50.0,
            "{device:?}: and the same contact went on to expand the header, at {}",
            screen.extent()
        );
    }

    // A wheel over a list at its start: the list cannot move, and still
    // carries the notch to the header above it, which has no claim of its
    // own; in a later burst, and within the burst that collapsed it.
    let idle = GestureSettings::default().contactless_latch_idle();
    for pause in [idle + Duration::from_millis(50), Duration::from_millis(50)] {
        let mut screen = Screen::new(extents(), |header| header);
        let list = screen.list.clone();
        let collapsed = Cell::new(EXPANDED);
        // A notch at a time, the header read after each, 30 ms apart.
        let notch = |screen: &mut Screen, lines: f64| {
            screen.t.perform(&seq::notch(at(150.0, 280.0), lines));
            collapsed.set(collapsed.get().min(screen.extent()));
            screen.t.pump_for(Duration::from_millis(30));
        };
        for _ in 0..2 {
            notch(&mut screen, 1.0);
        }
        screen.t.pump_for(pause);
        for _ in 0..6 {
            notch(&mut screen, -1.0);
        }
        screen.settle();
        assert!(
            collapsed.get() < EXPANDED - 20.0,
            "{pause:?}: the notches down collapsed the header first, to {}",
            collapsed.get()
        );
        assert_eq!(
            list.pixels(),
            0.0,
            "{pause:?}: the list stayed at its start"
        );
        assert!(
            near(screen.extent(), EXPANDED),
            "{pause:?}: the notches up expanded the header again, at {}",
            screen.extent()
        );
    }
}

/// A wheel over the list's scrollbar collapses the header as one over the
/// list does: the bar hands the tick to the list's own wheel handling, a
/// user scroll the header takes first.
pub(crate) fn collapsing_header_takes_a_wheel_over_the_list_scrollbar() {
    let mut screen = Screen::with_scrollbar(extents());
    screen.t.perform(&seq::notches(
        at(297.0, 280.0),
        &[
            (1.0, Duration::from_millis(30)),
            (1.0, Duration::from_millis(30)),
        ],
    ));
    screen.settle();
    assert!(
        screen.extent() < EXPANDED - 20.0,
        "the header collapsed first, to {}",
        screen.extent()
    );
    assert_eq!(
        screen.list.pixels(),
        0.0,
        "and the list stayed at its start"
    );
}

/// A fling collapses the header with its own steps before it moves the
/// list, all under the sequence of the contact that released it; a fling
/// toward the start that the list cannot carry past its edge carries on
/// into a header that expands after the content, under the same sequence.
pub(crate) fn collapsing_header_inherits_the_fling_across_its_collapse() {
    for device in DEVICES {
        let mut screen = Screen::new(extents(), |header| header);
        screen
            .t
            .perform(&seq::fling(device, at(150.0, 290.0), at(150.0, 230.0)));
        let after_contact = screen.extent();
        screen.settle();
        assert!(
            after_contact > COLLAPSED + 0.5,
            "{device:?}: the contact alone left the header partly expanded, at {after_contact}"
        );
        assert!(
            near(screen.extent(), COLLAPSED),
            "{device:?}: the fling went on to collapse the header, at {}",
            screen.extent()
        );
        assert!(
            screen.list.pixels() > 0.0,
            "{device:?}: and then moved the list, at {}",
            screen.list.pixels()
        );
        // The fling coasts on for a while.
        screen.settle();
        let started = screen.probe.started();
        assert_eq!(
            started.len(),
            1,
            "{device:?}: one sequence: {:?}",
            screen.probe.seen()
        );
        let steps = screen.probe.steps();
        assert!(
            steps
                .iter()
                .any(|step| step.cause == ScrollCause::SideEffect)
                && steps.iter().all(|step| step.sequence == started[0]),
            "{device:?}: the fling's steps carry the releasing sequence: {steps:?}"
        );
        assert_eq!(
            screen.probe.ended(),
            vec![(started[0], ScrollEndReason::Released)],
            "{device:?}: which ends once, after the fling"
        );

        // A residual toward the start.
        let mut screen = Screen::new(extents(), |header| header);
        screen.drag_up(device, 250.0);
        assert!(near(screen.extent(), COLLAPSED) && screen.list.pixels() > 50.0);
        screen.probe.take();
        screen
            .t
            .perform(&seq::fling(device, at(150.0, 150.0), at(150.0, 250.0)));
        screen.settle();
        assert_eq!(
            screen.list.pixels(),
            0.0,
            "{device:?}: the fling reached the start"
        );
        assert!(
            screen.extent() > COLLAPSED + 50.0,
            "{device:?}: and its residual expanded the header, at {}",
            screen.extent()
        );
        let started = screen.probe.started();
        assert!(
            !screen
                .probe
                .seen()
                .iter()
                .any(|seen| matches!(seen, Seen::Fling(_))),
            "{device:?}: the header took the residual before anything above it"
        );
        assert_eq!(
            screen.probe.ended(),
            vec![(started[0], ScrollEndReason::Released)],
            "{device:?}: under the one sequence"
        );
    }
}

/// With a snap policy the header rests fully expanded or fully collapsed
/// once the scroll that moved it ends: the nearest at rest.
pub(crate) fn collapsing_header_snaps_to_an_extent() {
    for device in DEVICES {
        let snap =
            || Rc::new(PageSnap::new(ViewportFraction::FULL)) as flui_widgets::SharedSnapPolicy;
        let mut screen = Screen::new(extents(), |header| header.snap_policy(snap()));
        screen.drag_up(device, 50.0);
        assert_eq!(
            screen.extent(),
            EXPANDED,
            "{device:?}: a short pull springs back open"
        );
        screen.drag_up(device, 120.0);
        assert!(
            near(screen.extent(), COLLAPSED),
            "{device:?}: a long one settles collapsed, at {}",
            screen.extent()
        );
        assert_eq!(
            screen.list.pixels(),
            0.0,
            "{device:?}: the settle moves the header alone"
        );

        let mut screen = Screen::new(extents(), |header| header);
        screen.drag_up(device, 50.0);
        let extent = screen.extent();
        assert!(
            extent > COLLAPSED + 1.0 && extent < EXPANDED - 1.0,
            "{device:?}: without a policy the header rests where it was left, at {extent}"
        );
    }
}

/// Tab onto a row scrolled under the header's edge brings it into the body,
/// Tab onto content the collapsed header clips expands it, and assistive
/// technology's reveal and focus requests do the same (WCAG 2.4.11).
pub(crate) fn collapsing_header_reveals_focused_row_from_tab_and_assistive_request() {
    let mut screen = Screen::new(extents(), |header| header);
    screen.list.jump_to(300.0).expect("no build is running");
    screen.t.pump();
    let _ = screen.rows[3].request_focus();
    assert!(screen.row_top(2) < EXPANDED, "row 2 starts above the body");
    screen.t.press_keys(&["Shift+Tab"]);
    assert!(screen.rows[2].has_primary_focus());
    screen.settle();
    assert!(
        screen.row_top(2) >= screen.extent() - 0.5,
        "the focused row is brought out from under the header: row at {}, header to {}",
        screen.row_top(2),
        screen.extent()
    );
    assert_eq!(
        screen.extent(),
        EXPANDED,
        "a reveal moves the content, not the header"
    );

    screen.drag_up(Device::Touch, 250.0);
    assert!(near(screen.extent(), COLLAPSED), "collapsed");
    let first_visible = (0..ROWS)
        .find(|&index| screen.row_top(index) >= screen.extent())
        .expect("a row shows");
    let _ = screen.rows[first_visible].request_focus();
    while !screen.compose.has_primary_focus() {
        screen.t.press_keys(&["Shift+Tab"]);
    }
    screen.settle();
    assert_eq!(
        screen.extent(),
        EXPANDED,
        "focus on the content the collapsed header clipped expands it"
    );

    // Assistive technology.
    screen.t.pump();
    // Content the header clips entirely is not published; content it clips
    // in part is, and a reveal request for it expands the header.
    screen.list.jump_to(0.0).expect("no build is running");
    screen.t.pump();
    screen.drag_up(Device::Touch, 40.0);
    assert!(
        screen.extent() > 150.0 && screen.extent() < 190.0,
        "the header clips part of the button, at {}",
        screen.extent()
    );
    screen
        .t
        .semantics_action(&find::button("Compose"), ActionName::ScrollIntoView);
    screen.settle();
    assert_eq!(
        screen.extent(),
        EXPANDED,
        "a reveal request expands the header"
    );

    // Assistive focus on a row scrolled under the header's edge.
    screen.drag_up(Device::Touch, 250.0);
    assert!(near(screen.extent(), COLLAPSED), "collapsed again");
    assert!(
        screen.row_top(0) < screen.extent(),
        "row 0 is under the header's edge"
    );
    let row = find::text("Row 0");
    screen.t.semantics_action(&row, ActionName::Focus);
    screen.settle();
    assert!(screen.rows[0].has_primary_focus(), "assistive focus landed");
    assert!(
        screen.row_top(0) >= screen.extent() - 0.5,
        "and brought the row out, at {}",
        screen.row_top(0)
    );

    screen.list.jump_to(300.0).expect("no build is running");
    screen.t.pump();
    let hidden = screen.list.pixels();
    let row = find::text("Row 0");
    screen.t.semantics_action(&row, ActionName::ScrollIntoView);
    screen.settle();
    assert!(
        screen.list.pixels() < hidden && screen.row_top(0) >= screen.extent() - 0.5,
        "a reveal request brings a row out from under the header, row at {}",
        screen.row_top(0)
    );
}

/// The header is a labelled banner landmark whose scroll actions move it:
/// up expands it, down collapses it, each offered only where it moves the
/// header, and neither moves the content.
pub(crate) fn collapsing_header_is_a_banner_assistive_scrolls_expand_and_collapse() {
    let mut screen = HostScreen::new(extents(), |header| header);
    screen.laid.enable_semantics();
    screen.laid.tick();
    let banner = |screen: &HostScreen| {
        let tree = screen.laid.a11y_tree().expect("published semantics");
        let node = tree.find(Role::Banner).expect("the header is a banner");
        (
            node.id(),
            node.label().map(str::to_owned),
            node.supports_action(Action::ScrollUp),
            node.supports_action(Action::ScrollDown),
        )
    };
    let (id, label, can_expand, can_collapse) = banner(&screen);
    assert_eq!(label.as_deref(), Some("Inbox"));
    assert!(
        can_collapse && !can_expand,
        "an expanded header scrolls down only"
    );
    screen.act(Action::ScrollDown, id);
    screen.settle();
    assert!(
        near(screen.extent(), COLLAPSED),
        "collapsed, at {}",
        screen.extent()
    );
    let (id, _, can_expand, can_collapse) = banner(&screen);
    assert!(
        can_expand && !can_collapse,
        "a collapsed header scrolls up only"
    );
    screen.act(Action::ScrollUp, id);
    screen.settle();
    assert_eq!(screen.extent(), EXPANDED);
    assert_eq!(
        screen.list.pixels(),
        0.0,
        "neither action moves the content"
    );
}

/// Equal extents make a header that takes no scroll and offers no scroll
/// actions; extents that are not finite, negative, too large or inverted are
/// refused.
pub(crate) fn collapsing_header_with_equal_extents_takes_no_scroll() {
    for device in DEVICES {
        let fixed = HeaderExtents::try_new(EXPANDED, EXPANDED).expect("equal extents");
        let mut screen = HostScreen::new(fixed, |header| {
            header
                .expands(HeaderOrder::BeforeContent)
                .snap_policy(Rc::new(PageSnap::new(ViewportFraction::FULL)))
        });
        screen.drag_up(device, 120.0);
        assert_eq!(
            screen.extent(),
            EXPANDED,
            "{device:?}: the header never moves"
        );
        assert!(
            screen.list.pixels() > 80.0,
            "{device:?}: the list takes it all"
        );
        screen.drag_down(device, 60.0);
        assert_eq!(screen.extent(), EXPANDED, "{device:?}: either way");
        screen.laid.enable_semantics();
        screen.laid.tick();
        let tree = screen.laid.a11y_tree().expect("published semantics");
        let banner = tree.find(Role::Banner).expect("still a banner");
        assert!(
            !banner.supports_action(Action::ScrollUp)
                && !banner.supports_action(Action::ScrollDown),
            "{device:?}: and no action moves it"
        );
    }
    for (collapsed, expanded, error) in [
        (f64::NAN, 10.0, HeaderExtentsError::NonFinite),
        (0.0, f64::INFINITY, HeaderExtentsError::NonFinite),
        (-1.0, 10.0, HeaderExtentsError::Negative),
        (0.0, HeaderExtents::MAX * 2.0, HeaderExtentsError::TooLarge),
        (20.0, 10.0, HeaderExtentsError::Inverted),
    ] {
        assert_eq!(
            HeaderExtents::try_new(collapsed, expanded),
            Err(error),
            "{collapsed}..{expanded}"
        );
    }
    assert!(
        HeaderExtents::try_new(0.0, 0.0).is_ok(),
        "a header of no extent is admitted"
    );
}

/// A header within half a device pixel of an extent rests on it, at any
/// device pixel ratio: three quarters of a logical pixel short of expanded
/// is expanded at a ratio of one half, where a device pixel is two logical
/// ones, and is not at a ratio of one.
pub(crate) fn collapsing_header_rests_within_half_a_device_pixel() {
    for device in DEVICES {
        for (ratio, expanded) in [(0.5, true), (1.0, false)] {
            let mut screen = HostScreen::new(extents(), |header| header);
            screen.laid.pipeline_owner().with_mut(|owner| {
                owner.set_device_pixel_ratio(
                    flui_foundation::geometry::DevicePixelRatio::try_new(ratio)
                        .expect("a ratio in range"),
                );
            });
            screen.laid.enable_semantics();
            screen.laid.replay(&drag(
                device,
                &[at(150.0, 290.0), at(150.0, 270.0), at(150.0, 289.25)],
                Duration::from_millis(16),
                Duration::from_millis(300),
            ));
            screen.settle();
            assert_eq!(
                EXPANDED - screen.extent(),
                0.75,
                "{device:?}: the drag leaves the header three quarters short"
            );
            let tree = screen.laid.a11y_tree().expect("published semantics");
            let banner = tree.find(Role::Banner).expect("the header is a banner");
            assert_eq!(
                !banner.supports_action(Action::ScrollUp),
                expanded,
                "{device:?} at {ratio}: expanded is {expanded}"
            );
        }
    }
}

/// Two bodies under one header, a list each, kept mounted in an `IndexedStack` as the pages of
/// tabs are: each list reaches the header through its own ancestors (ADR-0209 §7), so a scroll
/// of the shown list moves neither the other list nor what the header decides by. With the
/// first list away from its start, a pull on the second at its start expands the header, and a
/// scroll of the second collapses it again without moving the first.
pub(crate) fn two_kept_alive_bodies_under_one_header_scroll_apart() {
    for device in DEVICES {
        let (first, second, probe) = (
            ScrollController::new(),
            ScrollController::new(),
            Probe::new(),
        );
        let shown = Rc::new(Cell::new(0_usize));
        let rebuild = Rc::new(ValueNotifier::new(0_u32));
        let body = FocusNode::with_debug_label("body");
        let tabs = {
            let (first, second, shown) = (first.clone(), second.clone(), Rc::clone(&shown));
            ValueListenableBuilder::new(
                Rc::clone(&rebuild) as Rc<dyn ValueListenable<u32>>,
                move |_ctx, _, _child| {
                    let list = |controller: &ScrollController| {
                        SingleChildScrollView::new()
                            .controller(controller.clone())
                            .child(SizedBox::new(300.0, ROWS as f64 * ROW))
                            .boxed()
                    };
                    IndexedStack::new(vec![list(&first), list(&second)])
                        .index(Some(shown.get()))
                        .fit(StackFit::Expand)
                        .boxed()
                },
            )
        };
        let tabs = Focus::new(tabs)
            .focus_node(Rc::clone(&body))
            .can_request_focus(false)
            .skip_traversal(true);
        let header = CollapsingHeader::new(extents(), SizedBox::new(300.0, EXPANDED), tabs);
        let mut t = show(300.0, 300.0, NestedScroll::new(probe.connection(), header));
        let drag = |t: &mut Tester, from: f64, to: f64| {
            t.perform(&seq::slow(device, at(150.0, from), at(150.0, to)));
            t.settle();
        };
        let show_tab = |t: &mut Tester, index: usize| {
            shown.set(index);
            rebuild.notify();
            t.pump();
        };

        drag(&mut t, 290.0, 40.0);
        assert!(
            near(body.rect().top(), COLLAPSED),
            "{device:?}: the drag collapsed the header, at {}",
            body.rect().top()
        );
        let scrolled = first.pixels();
        assert!(
            scrolled > 50.0,
            "{device:?}: and moved the first list, at {scrolled}"
        );
        assert_eq!(second.pixels(), 0.0, "{device:?}: the second list stays");

        show_tab(&mut t, 1);
        assert_eq!(
            (first.pixels(), second.pixels()),
            (scrolled, 0.0),
            "{device:?}: changing tabs moves neither list"
        );
        drag(&mut t, 190.0, 290.0);
        assert!(
            body.rect().top() > COLLAPSED + 50.0,
            "{device:?}: the second list at its start hands the pull to the header, though the \
             first is away from its start: the header at {}",
            body.rect().top()
        );
        assert_eq!(
            (first.pixels(), second.pixels()),
            (scrolled, 0.0),
            "{device:?}: and neither list moves"
        );
        drag(&mut t, 290.0, 40.0);
        assert!(
            near(body.rect().top(), COLLAPSED) && second.pixels() > 50.0,
            "{device:?}: a scroll of the second list collapses the header and moves that list, \
             the header at {} and the list at {}",
            body.rect().top(),
            second.pixels()
        );
        assert_eq!(first.pixels(), scrolled, "{device:?}: the first list stays");

        let second_at = second.pixels();
        show_tab(&mut t, 0);
        drag(&mut t, 190.0, 230.0);
        assert!(
            first.pixels() < scrolled - 10.0,
            "{device:?}: back on the first tab, the first list moves back from where it was \
             left, at {}",
            first.pixels()
        );
        assert!(
            near(body.rect().top(), COLLAPSED),
            "{device:?}: while the header waits for it to reach its start, at {}",
            body.rect().top()
        );
        assert_eq!(
            second.pixels(),
            second_at,
            "{device:?}: the second list stays"
        );

        let started = probe.started();
        assert_eq!(
            started.len(),
            4,
            "{device:?}: one sequence for each drag: {:?}",
            probe.seen()
        );
        assert_eq!(
            probe.ended(),
            started
                .iter()
                .map(|&id| (id, ScrollEndReason::Released))
                .collect::<Vec<_>>(),
            "{device:?}: each ends once"
        );
    }
}

/// A snapping header under a pull to refresh. A pull at the list's start reaches the header
/// first, the nearer participant (ADR-0209 §1: `post_scroll` runs leaf to root), and both
/// decide at the release (§1, `released`): the header settles on an extent by its snap policy
/// (§9), and the indicator refreshes past its threshold. The header takes the first delta, so
/// the contact stays latched to it (§5) and the next contact pulls the indicator; under the
/// mid-drag hand-off preset (§6) the contact that opens the header goes on to pull it. A pull
/// that opens the header less than half way settles it back and refreshes nothing.
pub(crate) fn a_snapping_header_under_a_pull_to_refresh_settles_and_refreshes() {
    for device in DEVICES {
        for handoff in [
            RemainderHandoff::NextSequence,
            RemainderHandoff::AtEdgeWithinSequence,
        ] {
            let mut screen = RefreshScreen::new(remainder_preset(handoff));
            screen.collapse(device);
            let pull = screen.pull(device, 40.0);
            assert_eq!(
                pull.most, 0.0,
                "{device:?}/{handoff:?}: a short pull opens the header and pulls nothing"
            );
            assert!(
                near(screen.screen.extent(), COLLAPSED),
                "{device:?}/{handoff:?}: the header, opened less than half way, settles \
                 collapsed, at {}",
                screen.screen.extent()
            );
            assert_eq!(
                screen.refreshes.get(),
                0,
                "{device:?}/{handoff:?}: and nothing refreshes"
            );

            screen.collapse(device);
            let pull = screen.pull(device, 230.0);
            assert!(
                !pull.while_closed,
                "{device:?}/{handoff:?}: the indicator is pulled only once the header is open"
            );
            assert_eq!(
                screen.screen.extent(),
                EXPANDED,
                "{device:?}/{handoff:?}: the header rests open"
            );
            match handoff {
                RemainderHandoff::NextSequence => {
                    assert_eq!(
                        (pull.most, screen.refreshes.get()),
                        (0.0, 0),
                        "{device:?}: the contact that opened the header pulls nothing"
                    );
                    let pull = screen.pull(device, 80.0);
                    assert!(
                        pull.most >= THRESHOLD,
                        "{device:?}: the next contact pulls the indicator past its threshold, \
                         {}",
                        pull.most
                    );
                }
                _ => assert!(
                    pull.most >= THRESHOLD,
                    "{device:?}/{handoff:?}: what the opened header leaves pulls the \
                     indicator past its threshold, {}",
                    pull.most
                ),
            }
            assert_eq!(
                screen.refreshes.get(),
                1,
                "{device:?}/{handoff:?}: the release refreshes once"
            );
            assert_eq!(
                screen.screen.extent(),
                EXPANDED,
                "{device:?}/{handoff:?}: and the header stays open"
            );
            assert_eq!(
                screen.screen.list.pixels(),
                0.0,
                "{device:?}/{handoff:?}: the list stays at its start"
            );
        }
    }
}

/// The screen of a snapping header under a refresh indicator that counts its refreshes, each
/// done when the driver first polls it.
struct RefreshScreen {
    screen: Screen,
    refresh: RefreshController,
    refreshes: Rc<Cell<u32>>,
}

/// What a pull did to the indicator: the furthest it was pulled, and whether it was pulled while
/// the header was not open.
struct Pull {
    most: f64,
    while_closed: bool,
}

impl RefreshScreen {
    fn new(presets: GestureProfiles) -> Self {
        let refresh = RefreshController::new();
        let refreshes = Rc::new(Cell::new(0_u32));
        let (tree, parts) = screen_tree(
            extents(),
            |header| header.snap_policy(Rc::new(PageSnap::new(ViewportFraction::FULL))),
            Some(presets),
            false,
        );
        let started = Rc::clone(&refreshes);
        let indicator = RefreshIndicator::new(
            GestureAlternatives::try_new(Alternative::VisibleControl(ControlSpec::new(
                RefreshIntent::command("Refresh inbox"),
                SizedBox::new(24.0, 24.0),
            )))
            .expect("one labelled command"),
            tree,
        )
        .threshold_px(THRESHOLD)
        .controller(refresh.clone())
        .on_refresh(move |_ctx| {
            started.set(started.get() + 1);
            std::future::ready(())
        });
        Self {
            screen: Screen {
                t: show(300.0, 300.0, indicator),
                parts,
            },
            refresh,
            refreshes,
        }
    }

    /// Collapse the header over a list at its start.
    fn collapse(&mut self, device: Device) {
        self.screen.drag_up(device, 250.0);
        self.screen.list.jump_to(0.0).expect("no build is running");
        self.screen.t.pump();
        assert!(
            near(self.screen.extent(), COLLAPSED),
            "{device:?}: premise: collapsed over a list at its start, at {}",
            self.screen.extent()
        );
    }

    /// A drag down by `distance` that ends at the bottom of the window, then everything
    /// settles.
    fn pull(&mut self, device: Device, distance: f64) -> Pull {
        let (most, while_closed) = (Cell::new(0.0_f64), Cell::new(false));
        let (refresh, parts) = (&self.refresh, &self.screen.parts);
        seq::slow_stepped(
            &mut self.screen.t,
            device,
            at(150.0, 290.0 - distance),
            at(150.0, 290.0),
            || {
                let pull = refresh.pull_distance_px();
                most.set(most.get().max(pull));
                if pull > 0.0 && !near(parts.extent(), EXPANDED) {
                    while_closed.set(true);
                }
            },
        );
        self.screen.settle();
        Pull {
            most: most.get(),
            while_closed: while_closed.get(),
        }
    }
}
