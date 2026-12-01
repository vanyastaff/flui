//! `ListTile` mounted in a window: the whole-tile tap target, its node under a
//! `MergeSemantics` with a radio, its selection and disabled states, and the
//! frame that turns it off or on.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_material::{ListTile, Radio, Theme, ThemeData};
use flui_objects::RenderPhysicalShape;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::tree::{Node, outline};
use flui_protocol::wire::{ActionName, Role};
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{MergeSemantics, Text};
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::tree::nodes_below_window;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

/// The window a tile fills: 400 by 56.
fn tile_window() -> TestWindow {
    TestWindow::new(WindowSpec::new(400, 56))
}

/// `child` under the light theme.
fn themed(child: impl IntoView) -> Theme {
    Theme::new(ThemeData::light(), child)
}

/// A tap at `at`, in window coordinates.
fn tap_at(t: &mut Tester, at: LogicalPoint) {
    t.perform(
        &Gesture::new()
            .pointer(Pointer::touch(at).down().up())
            .build(),
    );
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
pub fn whole_tile_tap_fires_from_a_point_inside_the_content_padding() {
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
        .only::<RenderPhysicalShape>()
        .expect("ListTile must compose a Material surface")
        .rect()
        .expect("the surface is laid out");
    tap_at(
        &mut t,
        LogicalPoint::new(surface.left() + 2.0, surface.top() + 2.0),
    );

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
pub fn merge_semantics_over_a_tile_and_radio_announces_as_one_radio_button() {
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
        outline(&tree.roots)
    );
    t.finish();
}

/// Click on a merged tile announcing its radio selects the radio and does
/// not also run the tile's tap: the node announces the radio's selection, so
/// the radio owns the click (ADR-0392). In `RadioListTile`'s form the tap and
/// the radio share one callback, so the click runs it once.
pub fn merge_semantics_over_a_tile_and_radio_clicks_the_radio() {
    use flui_protocol::act::ActParams;
    use flui_protocol::client::Connection as _;
    use flui_protocol::method::SemanticsAct;
    use std::sync::Mutex;

    for shared in [false, true] {
        let ran = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        let (radio_ran, tile_ran) = (Arc::clone(&ran), Arc::clone(&ran));
        let mut t = Tester::mount_in(
            themed(
                MergeSemantics::new().child(
                    ListTile::new()
                        .leading(
                            Radio::new("spring", Some("autumn")).on_changed(move |_ctx, _| {
                                radio_ran.lock().expect("not poisoned").push("radio");
                            }),
                        )
                        .title(Text::new("Spring"))
                        .on_tap(move |_ctx| {
                            let who = if shared { "radio" } else { "tile" };
                            tile_ran.lock().expect("not poisoned").push(who);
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
                outline(&t.snapshot().roots)
            )
        });
        t.connection_mut()
            .call::<SemanticsAct>(ActParams::new(radio.locator().clone(), click))
            .unwrap_or_else(|error| panic!("the merged node takes a click: {error:?}"));
        t.pump();
        assert_eq!(
            *ran.lock().expect("not poisoned"),
            ["radio"],
            "shared callback: {shared}"
        );
        t.finish();
    }
}

/// A selectable tile is an option, the role ARIA gives a selection, whether or
/// not it is selected, so its role does not change as selection toggles; a
/// tile that is not selectable declares no selection, even while highlighted.
/// Neither drops a state its role does not carry (the harness fails a frame
/// that does).
pub fn a_selectable_tile_is_an_option_whether_or_not_selected() {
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
/// Red-check: take the well's switch from its handler alone (the
/// `ListTile`'s `enabled` ignored), and the enabled tile without a handler
/// is disabled.
pub fn a_tile_is_disabled_only_when_it_says_so_and_operable_with_a_handler() {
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
        tap_at(&mut t, LogicalPoint::new(2.0, 2.0));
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
/// Red-check: drop the seed in `InkWell::did_update_view` (the switch
/// changed, the controller kept), and the frame runs one build more than the
/// elements it builds.
pub fn turning_a_tile_off_and_on_keeps_its_handler_and_builds_the_well_once() {
    let enabled = flui_testing::widgets::SharedSignal::new(true);
    let taps = Arc::new(AtomicUsize::new(0));
    let mut t = Tester::mount_in(
        themed(SwitchedTile {
            enabled: enabled.clone(),
            taps: Arc::clone(&taps),
        }),
        tile_window(),
    );
    let tap = |t: &mut Tester| {
        tap_at(t, LogicalPoint::new(2.0, 2.0));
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
    enabled: flui_testing::widgets::SharedSignal<bool>,
    taps: Arc<AtomicUsize>,
}

struct SwitchedTileState {
    enabled: flui_testing::widgets::SharedSignal<bool>,
}

impl StatefulView for SwitchedTile {
    type State = SwitchedTileState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        SwitchedTileState {
            enabled: self.enabled.clone(),
        }
    }
}

impl ViewState<SwitchedTile> for SwitchedTileState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.enabled.bind(ctx);
    }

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
