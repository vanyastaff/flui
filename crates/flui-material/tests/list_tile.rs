//! `ListTile` mounted in a window: the whole-tile tap target, its node under a
//! `MergeSemantics` with a radio, its selection and disabled states, and the
//! frame that turns it off or on.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_material::{AppBar, ListTile, Radio, Theme, ThemeData};
use flui_objects::RenderPhysicalModel;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::tree::{Node, outline};
use flui_protocol::wire::{ActionName, Role};
use flui_rendering::layout::Mounted;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{Column, MergeSemantics, RawButton, SizedBox, Text};
use flui_testing::scenario::gesture::tap_at;
use flui_testing::scenario::tree::nodes_below_window;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find, matcher::exists};

/// The window a tile fills: 400 by 56.
fn tile_window() -> TestWindow {
    TestWindow::new(WindowSpec::new(400, 56))
}

/// `child` under the light theme.
fn themed(child: impl IntoView) -> Theme {
    Theme::new(ThemeData::light(), child)
}

/// The click a node offers: the one of `Invoke`, `Toggle` and `Select` it lists, as the
/// accessibility click is lowered for its role.
fn click_of(node: &Node) -> Option<ActionName> {
    [ActionName::Invoke, ActionName::Toggle, ActionName::Select]
        .into_iter()
        .find(|action| node.actions.contains(action))
}

/// A tap anywhere on the tile — including inside the content padding gutter,
/// well away from `title`'s own text glyphs — fires `on_tap`: the whole tile
/// is the tap target, not just the title: the tile wraps its ENTIRE content
/// (padding included) in a single `InkWell`, so the test probes the mounted
/// surface rather than the title's own bounds.
#[test]
fn whole_tile_tap_fires_from_a_point_inside_the_content_padding() {
    let taps = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&taps);
    let mut t = Tester::mount_in(
        themed(
            ListTile::new()
                .title(Text::new("Inbox"))
                .on_tap(move |_ctx| {
                    counted.fetch_add(1, Ordering::SeqCst);
                }),
        ),
        tile_window(),
    );

    let surface = t
        .frame()
        .only::<Mounted<RenderPhysicalModel>>()
        .expect("ListTile must compose a Material surface")
        .rect()
        .expect("the surface is laid out");
    t.perform(&tap_at(LogicalPoint::new(
        surface.left() + 2.0,
        surface.top() + 2.0,
    )));

    assert_eq!(
        taps.load(Ordering::SeqCst),
        1,
        "a tap inside the content padding (not on the title's own glyphs) must still fire \
         on_tap — the whole mounted tile, not just the title, is the tap target"
    );
    t.finish();
}

/// `MergeSemantics` over the same tile is the reference's own composition —
/// `RadioListTile` wraps its `ListTile` in `MergeSemantics`
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/radio_list_tile.dart:730`) so the whole tile is one
/// interactive entity — and here the tile and the radio share **one** node,
/// as `test/material/radio_list_tile_test.dart`'s `testWidgets('RadioListTile
/// semantics')` asserts of the reference. The forced merge meets the tile's
/// `Button` role and the radio's `RadioButton` role, so `more_specific_role`
/// is load-bearing for it: the checkable role must outrank `Button`.
///
/// The roles beyond the root are asserted exactly rather than with `contains`,
/// because the claim is the node *count*: a second node would mean the merge
/// did not happen, and a `Button` in its place would mean the precedence
/// regressed. The root's own role is the fallback for a role-free node and is
/// not this test's claim, so it is split off rather than pinned. What the merged
/// node still lacks against Flutter — its `'Title'` label, its `tap` action
/// — is recorded in `crates/flui-semantics/ARCHITECTURE.md`, not asserted here.
#[test]
fn merge_semantics_over_a_tile_and_radio_announces_as_one_radio_button() {
    let mut t = Tester::mount_in(
        themed(
            MergeSemantics::new().child(
                ListTile::new()
                    .leading(Radio::new("spring", Some("spring")).on_changed(|_ctx, _| {}))
                    .title(Text::new("Spring"))
                    .on_tap(|_ctx| {}),
            ),
        ),
        tile_window(),
    );

    let tree = t.snapshot();
    let roles: Vec<Role> = nodes_below_window(&tree)
        .into_iter()
        .map(|node| node.role)
        .collect();
    assert_eq!(
        roles,
        [Role::RadioButton],
        "below the window, exactly one merged node for the tile and its radio, resolving \
         RadioButton: a Button here means the checkable roles fell below Button again, \
         and a second node means the tile and the radio stopped merging. Tree:\n{}",
        outline(&tree.nodes)
    );
    t.finish();
}

/// Click on a merged tile announcing its radio selects the radio and does
/// not also run the tile's tap: the node announces the radio's selection, so
/// the radio owns the click (ADR-0392). In `RadioListTile`'s form the tap and
/// the radio share one callback, so the click runs it once.
#[test]
fn merge_semantics_over_a_tile_and_radio_clicks_the_radio() {
    for shared in [false, true] {
        let ran = Rc::new(RefCell::new(Vec::<&'static str>::new()));
        let (radio_ran, tile_ran) = (Rc::clone(&ran), Rc::clone(&ran));
        let mut t = Tester::mount_in(
            themed(
                MergeSemantics::new().child(
                    ListTile::new()
                        .leading(
                            Radio::new("spring", Some("autumn")).on_changed(move |_ctx, _| {
                                radio_ran.borrow_mut().push("radio");
                            }),
                        )
                        .title(Text::new("Spring"))
                        .on_tap(move |_ctx| {
                            let who = if shared { "radio" } else { "tile" };
                            tile_ran.borrow_mut().push(who);
                        }),
                ),
            ),
            tile_window(),
        );
        let radio = find::role(Role::RadioButton);
        let node = t.read(&radio);
        let click = click_of(&node).unwrap_or_else(|| {
            panic!(
                "the merged radio button takes a click:\n{}",
                outline(&t.snapshot().nodes)
            )
        });
        t.semantics_action(&radio, click);
        t.pump();
        assert_eq!(*ran.borrow(), ["radio"], "shared callback: {shared}");
        t.finish();
    }
}

/// A selectable tile is an option, the role ARIA gives a selection, whether or
/// not it is selected, so its role does not change as selection toggles; a
/// tile that is not selectable declares no selection, even while highlighted.
/// Neither drops a state its role does not carry (the harness fails a frame
/// that does).
#[test]
fn a_selectable_tile_is_an_option_whether_or_not_selected() {
    use flui_sdk::semantics::SemanticsRole;
    use flui_sdk::widgets::Semantics;

    for (selectable, selected, role, announced) in [
        (true, true, Role::ListItem, Some(true)),
        (true, false, Role::ListItem, Some(false)),
        (false, true, Role::Button, None),
    ] {
        let mut t = Tester::mount_in(
            themed(
                Semantics::new()
                    .container(true)
                    .role(SemanticsRole::ListBox)
                    .child(
                        ListTile::new()
                            .title(Text::new("Inbox"))
                            .selectable(selectable)
                            .selected(selected)
                            .on_tap(|_ctx| {}),
                    ),
            ),
            tile_window(),
        );
        let tile = t
            .try_read(&find::role(role))
            .unwrap_or_else(|error| panic!("a {role:?} for the tile: {error}"));
        assert_eq!(
            tile.selected, announced,
            "selectable: {selectable}, selected: {selected}"
        );
        t.finish();
    }
}

/// A tile is disabled only when it says so, and operable only with a
/// handler as well: an enabled tile without one is not disabled, offers no
/// click and takes no focus. A tile that declares anything (a role, or that
/// it is disabled) is a node of its own, so its state stays on it and never
/// reaches the list it sits in; a plain enabled tile folds its text into the
/// list, as Flutter's non-container `Semantics` does.
///
/// Red-check: take the well's switch from the tile's handler (its `enabled`
/// ignored), and the disabled tile with a handler is not disabled.
/// ```diff
/// src/list_tile.rs
/// -            .enabled(self.enabled);
/// +            .enabled(self.on_tap.is_some());
/// ```
#[test]
fn a_tile_is_disabled_only_when_it_says_so_and_operable_with_a_handler() {
    use flui_sdk::semantics::SemanticsRole;
    use flui_sdk::widgets::Semantics;

    for (enabled, handler) in [(true, true), (true, false), (false, true), (false, false)] {
        let taps = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&taps);
        let mut tile = ListTile::new().title(Text::new("Inbox")).enabled(enabled);
        if handler {
            tile = tile.on_tap(move |_ctx| {
                counted.fetch_add(1, Ordering::SeqCst);
            });
        }
        let mut t = Tester::mount_in(
            themed(
                Semantics::new()
                    .container(true)
                    .role(SemanticsRole::ListBox)
                    .child(tile),
            ),
            tile_window(),
        );
        let case = format!("enabled: {enabled}, handler: {handler}");
        let node = t
            .try_read(&find::text("Inbox"))
            .unwrap_or_else(|error| panic!("{case}: {error}"));
        assert_eq!(
            node.role == Role::List,
            enabled && !handler,
            "{case}: the tile folds into the list only when it declares nothing"
        );
        assert_eq!(node.disabled, !enabled, "{case}: disabled");
        let operable = enabled && handler;
        assert_eq!(click_of(&node).is_some(), operable, "{case}: click");
        assert_eq!(
            node.actions.contains(&ActionName::Focus),
            operable,
            "{case}: focus"
        );
        let list = t.read(&find::role(Role::List));
        assert!(!list.disabled, "{case}: the list is never disabled");
        t.perform(&tap_at(LogicalPoint::new(2.0, 2.0)));
        assert_eq!(
            taps.load(Ordering::SeqCst),
            usize::from(enabled && handler),
            "{case}: taps"
        );
        t.finish();
    }
}

/// A tile turned off and on with its handler in place: off, it is disabled
/// and does not run the handler; on again, it does. No element builds twice
/// in the frame that turns it: the well seeds `Disabled` before its build, so
/// the node's write of the same value during the build notifies nobody, and
/// the well is not built again for it.
///
/// Red-check: the tile's switch does not reach its well.
/// ```diff
/// src/list_tile.rs
/// -            .enabled(self.enabled);
/// +            .enabled(true);
/// ```
#[test]
fn turning_a_tile_off_and_on_keeps_its_handler_and_builds_the_well_once() {
    let enabled = flui_testing::fixture::SharedSignal::new(true);
    let taps = Arc::new(AtomicUsize::new(0));
    let mut t = Tester::mount_in(
        themed(SwitchedTile {
            enabled: enabled.clone(),
            taps: Arc::clone(&taps),
        }),
        tile_window(),
    );
    let tap = |t: &mut Tester| {
        t.perform(&tap_at(LogicalPoint::new(2.0, 2.0)));
        t.pump();
    };
    tap(&mut t);
    assert_eq!(
        taps.load(Ordering::SeqCst),
        1,
        "an enabled tile runs its handler"
    );

    for (on, taps_after) in [(false, 1), (true, 2)] {
        enabled.set(on);
        t.pump();
        let report = t.frame().report().build.clone();
        assert_eq!(
            report.builds_run, report.elements_built,
            "on: {on}: no element builds twice in the frame that turns the tile: {report:?}"
        );
        let disabled = t.read(&find::text("Inbox")).disabled;
        assert_eq!(disabled, !on, "on: {on}: disabled");
        tap(&mut t);
        assert_eq!(taps.load(Ordering::SeqCst), taps_after, "on: {on}: taps");
    }
    t.finish();
}

/// A `ListTile` whose switch a test turns, its handler kept.
#[derive(Clone, StatefulView)]
struct SwitchedTile {
    enabled: flui_testing::fixture::SharedSignal<bool>,
    taps: Arc<AtomicUsize>,
}

struct SwitchedTileState {
    enabled: Signal<bool>,
}

impl StatefulView for SwitchedTile {
    type State = SwitchedTileState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        SwitchedTileState {
            enabled: self.enabled.bind(ctx),
        }
    }
}

impl ViewState<SwitchedTile> for SwitchedTileState {
    fn build(&self, view: &SwitchedTile, ctx: &dyn BuildContext) -> impl IntoView {
        let taps = Arc::clone(&view.taps);
        ListTile::new()
            .title(Text::new("Inbox"))
            .enabled(self.enabled.get(ctx))
            .on_tap(move |_ctx| {
                taps.fetch_add(1, Ordering::SeqCst);
            })
    }
}

/// The default insets are stated by the reading edge, 16 before the leading widget and 24 after
/// the trailing one: under RTL the tile is the mirror image of itself. Insets the caller states
/// are physical and stay on their sides.
#[test]
fn the_default_insets_follow_the_reading_direction() {
    use flui_sdk::foundation::TextDirection;
    use flui_sdk::foundation::geometry::EdgeInsets;
    use flui_sdk::widgets::{Directionality, SizedBox};

    let physical = EdgeInsets::new(0.0, 8.0, 0.0, 40.0);
    for (direction, padding, leading_x, trailing_x) in [
        (TextDirection::Ltr, None, 16.0, 400.0 - 24.0 - 30.0),
        (TextDirection::Rtl, None, 400.0 - 16.0 - 24.0, 24.0),
        (TextDirection::Ltr, Some(physical), 40.0, 400.0 - 8.0 - 30.0),
        (TextDirection::Rtl, Some(physical), 400.0 - 8.0 - 24.0, 40.0),
    ] {
        let mut tile = ListTile::new()
            .leading(SizedBox::new(24.0, 24.0).child(Text::new("L")))
            .title(Text::new("Inbox"))
            .trailing(SizedBox::new(30.0, 24.0).child(Text::new("T")));
        if let Some(padding) = padding {
            tile = tile.content_padding(padding);
        }
        let mut t = Tester::mount_in(Directionality::new(direction, themed(tile)), tile_window());
        let case = format!("{direction:?} with {padding:?}");
        let leading = t.rect(&find::text("L"));
        assert_eq!((leading.x, leading.width), (leading_x, 24.0), "{case}");
        let trailing = t.rect(&find::text("T"));
        assert_eq!((trailing.x, trailing.width), (trailing_x, 30.0), "{case}");
        t.finish();
    }
}

/// A title that counts its presses.
#[component]
fn CountingTitle(
    ctx: &dyn BuildContext,
    #[state(ctx.signal(0))] presses: Signal<u32>,
) -> impl IntoView {
    RawButton::new(Text::new(format!("title {}", presses.get(ctx))))
        .on_pressed(move |ctx| presses.update(ctx, |n| *n += 1))
}

/// A tile and an app bar whose title stands after a leading view, and after the press of "turn"
/// before a trailing one.
#[component]
fn TurnedTitles(
    ctx: &dyn BuildContext,
    bar: bool,
    #[state(ctx.signal(false))] turned: Signal<bool>,
) -> impl IntoView {
    let is_turned = turned.get(ctx);
    let side = || Text::new("side");
    let titled = if bar {
        let mut bar = AppBar::new().title(CountingTitle);
        if is_turned {
            bar = bar.actions(vec![side().boxed()]);
        } else {
            bar = bar.leading(side());
        }
        SizedBox::height(56.0).child(bar)
    } else {
        let mut tile = ListTile::new().title(CountingTitle);
        if is_turned {
            tile = tile.trailing(side());
        } else {
            tile = tile.leading(side());
        }
        SizedBox::height(56.0).child(tile)
    };
    Column::new((
        titled,
        RawButton::new(Text::new("turn")).on_pressed(move |ctx| turned.set(ctx, true)),
    ))
}

#[test]
fn a_title_keeps_its_state_when_both_its_sides_change() {
    for bar in [false, true] {
        let mut t = Tester::mount(themed(TurnedTitles { bar }));
        t.tap(&find::button("title 0"));
        t.tap(&find::button("turn"));
        t.expect(&find::text("title 1"), exists());
        t.finish();
    }
}
