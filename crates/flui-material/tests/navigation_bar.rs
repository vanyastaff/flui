//! `NavigationBar` mounted in a window.
//!
//! Complements `navigation_bar.rs`'s own unit tests (M3 default token-table
//! probes for icon/label color, the widget → theme → default geometry
//! cascade) with end-to-end mount proof: a tap on a destination reaches
//! [`flui_material::NavigationBar::on_destination_selected`] with its index,
//! and a `selected_index` rebuild animates the indicator from the previous
//! destination to the new one, read from the presented draw list at virtual
//! times.
//!
//! **Not covered here** (see `navigation_bar.rs`'s own unit tests instead,
//! since neither needs a render tree): the M3 default icon/label color
//! branch order and combined-state pins, and the widget → theme → default
//! geometry cascade (`resolve_bar_geometry`).
//!
//! **Semantics**: `destinations_announce_as_tabs_with_their_selection` reads
//! the window's tree: a tab list whose destinations are tabs, each with its
//! selection.
//!
//! **Constraint shape matters here**: every test lays the bar out under a
//! *tight width, loose height* (see [`bar`]), what any real consumer gives it
//! (`Scaffold`'s `bottom_navigation_bar` slot measures with
//! `full_width_loose_height` — see `scaffold.rs`). A fully tight root defeats
//! `NavigationBar`'s own `SizedBox::height(80)` clamp (a tight incoming height
//! constraint wins over the local override), which would silently make every
//! geometry assertion below test the wrong height band.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_material::{NavigationBar, NavigationDestination, Theme, ThemeData};
use flui_painting::DrawOp;
use flui_protocol::input::GestureOptions;
use flui_protocol::wire::Role;
use flui_sdk::animation::MotionOverride;
use flui_sdk::rendering::BoxConstraints;
use flui_sdk::widgets::{Icon, IconData};
use flui_testing::fixture::Constrain;
use flui_testing::scenario::matcher::exists;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

/// `bar` under the light theme, laid out at the window's 300 px width and any height up to its
/// 800 — see the module docs' note on why a fully tight root is the wrong shape to mount a
/// `NavigationBar` under.
fn bar(bar: NavigationBar) -> Constrain {
    Constrain::new(BoxConstraints::new(300.0, 300.0, 0.0, 800.0))
        .child(Theme::new(ThemeData::light(), bar))
}

fn mount(view: NavigationBar) -> Tester {
    Tester::mount_in(bar(view), TestWindow::new(WindowSpec::new(300, 800)))
}

fn icon() -> Icon {
    Icon::new(IconData::new(0xE88A))
}

fn three_destinations() -> Vec<NavigationDestination> {
    vec![
        NavigationDestination::new(icon(), "Home"),
        NavigationDestination::new(icon(), "Profile"),
        NavigationDestination::new(icon(), "Settings"),
    ]
}

#[test]
fn tap_fires_on_destination_selected_with_the_tapped_index() {
    let observed = Rc::new(RefCell::new(None));
    let recorder = Rc::clone(&observed);
    let mut t = mount(
        NavigationBar::new(three_destinations()).on_destination_selected(move |_ctx, index| {
            *recorder.borrow_mut() = Some(index);
        }),
    );

    t.tap(&find::text("Profile"));

    assert_eq!(
        *observed.borrow(),
        Some(1),
        "a tap on the second destination must fire on_destination_selected(1)",
    );
    t.finish();
}

/// The tap is sent with its actionability checks skipped, so it reaches the disabled
/// destination's cell, which must swallow it.
#[test]
fn tapping_a_disabled_destination_does_not_fire_the_callback() {
    let observed = Rc::new(RefCell::new(None));
    let recorder = Rc::clone(&observed);
    let mut destinations = three_destinations();
    destinations[1] = NavigationDestination::new(icon(), "Profile").enabled(false);

    let mut t = mount(NavigationBar::new(destinations).on_destination_selected(
        move |_ctx, index| {
            *recorder.borrow_mut() = Some(index);
        },
    ));

    let mut forced = GestureOptions::default();
    forced.force = true;
    t.with(forced).tap(&find::text("Profile"));

    assert_eq!(
        *observed.borrow(),
        None,
        "a disabled destination must swallow the tap and never fire the callback",
    );
    t.finish();
}

fn assert_invalid_configuration_rejected(make_bar: impl FnOnce() -> NavigationBar) {
    let result = flui_sdk::foundation::panic::catch(make_bar);
    assert!(
        result.is_err(),
        "invalid navigation configuration must fail in every profile"
    );
}

#[test]
fn an_empty_destination_list_is_rejected() {
    assert_invalid_configuration_rejected(|| NavigationBar::new(Vec::new()));
}

#[test]
fn a_single_destination_is_rejected() {
    assert_invalid_configuration_rejected(|| {
        NavigationBar::new(vec![NavigationDestination::new(icon(), "Home")])
    });
}

#[test]
fn an_index_at_the_destination_count_is_rejected() {
    assert_invalid_configuration_rejected(|| {
        NavigationBar::new(three_destinations()).selected_index(3)
    });
}

#[test]
fn an_unrepresentable_destination_index_is_rejected() {
    assert_invalid_configuration_rejected(|| {
        NavigationBar::new(three_destinations()).selected_index(usize::MAX)
    });
}

/// The bar is a tab list and each destination one tab, whose selection a
/// screen reader announces: selected for the current one, explicitly
/// unselected for the others.
#[test]
fn destinations_announce_as_tabs_with_their_selection() {
    let mut t = mount(NavigationBar::new(three_destinations()).selected_index(1));

    t.expect(&find::role(Role::TabList), exists());
    let tabs: Vec<Option<bool>> = t
        .find_all(&find::role(Role::Tab).all())
        .iter()
        .map(|tab| tab.node.selected)
        .collect();
    assert_eq!(tabs, [Some(false), Some(true), Some(false)]);
    t.finish();
}

/// Each destination says its place among the tabs as its hint, in the
/// scope's language: "Tab 2 of 3" in English, the bound pack's words in German.
#[test]
fn a_tab_says_its_place_among_the_tabs() {
    let hints = |t: &mut Tester| -> Vec<(Option<String>, Option<String>)> {
        t.find_all(&find::role(Role::Tab).all())
            .into_iter()
            .map(|tab| (tab.node.name, tab.node.description))
            .collect()
    };
    let named = |name: &str, hint: &str| (Some(name.to_owned()), Some(hint.to_owned()));
    let mut t = mount(NavigationBar::new(three_destinations()).selected_index(1));
    let english = hints(&mut t);
    t.finish();
    assert_eq!(
        english,
        [
            named("Home", "Tab 1 of 3"),
            named("Profile", "Tab 2 of 3"),
            named("Settings", "Tab 3 of 3"),
        ]
    );
    let mut t = Tester::mount_in(
        crate::common::in_german(bar(NavigationBar::new(three_destinations()))),
        TestWindow::new(WindowSpec::new(300, 800)),
    );
    let german = hints(&mut t);
    t.finish();
    assert_eq!(german[1], named("Profile", "Tab 2 von 3"));
}

/// The full indicator width, M3's 64.
const INDICATOR_WIDTH: f64 = 64.0;

/// Each painted indicator as `(centre x, width)`, left to right: the
/// stadiums filled with the theme's indicator colour.
fn painted_indicators(t: &mut Tester) -> Vec<(f64, f64)> {
    let indicator = ThemeData::light().color_scheme.secondary_container;
    let mut indicators: Vec<(f64, f64)> = t
        .frame()
        .draw_list()
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::RRect { rrect, paint } if paint.color == indicator => {
                let rrect = command.payload(*rrect);
                let centre = rrect.center();
                Some((
                    command.transform.transform_point(centre.x, centre.y).0,
                    rrect.width(),
                ))
            }
            _ => None,
        })
        .collect();
    indicators.sort_by(|a, b| a.0.total_cmp(&b.0));
    indicators
}

/// Mounts the bar on its first destination under `policy`, selects the second and pumps the
/// frame that starts the change: the run, started by the root's replacement, is anchored on
/// the frame after it.
fn second_selected(policy: MotionOverride) -> Tester {
    let mut t = mount(NavigationBar::new(three_destinations()).selected_index(0));
    t.platform().set_motion(policy);
    t.pump();
    let before = painted_indicators(&mut t);
    assert!(
        before.len() == 1 && (before[0].1 - INDICATOR_WIDTH).abs() < 1e-6,
        "only the first destination shows a full indicator, got {before:?}"
    );
    t.replace_root(bar(
        NavigationBar::new(three_destinations()).selected_index(1)
    ));
    t.pump();
    t
}

/// On an intermediate frame of a selection change the newly selected
/// destination's indicator is partly expanded and the previous one partly
/// collapsed, each moving toward its end; both settle.
#[test]
fn a_selection_change_expands_the_new_indicator_and_collapses_the_old() {
    let mut t = second_selected(MotionOverride::Full);
    t.pump_for(Duration::from_millis(150));
    let early = painted_indicators(&mut t);
    t.pump_for(Duration::from_millis(50));
    let later = painted_indicators(&mut t);
    for frame in [&early, &later] {
        assert_eq!(
            frame.len(),
            2,
            "both indicators paint mid-change: {frame:?}"
        );
        for (_, width) in frame {
            assert!(
                *width > 1e-6 && *width < INDICATOR_WIDTH - 1e-6,
                "each indicator is part way: {frame:?}"
            );
        }
    }
    assert!(
        later[0].1 < early[0].1 && later[1].1 > early[1].1,
        "the previous (left) indicator collapses and the new (right) one expands: \
         {early:?} then {later:?}"
    );

    t.settle();
    let settled = painted_indicators(&mut t);
    assert!(
        settled.len() == 1
            && (settled[0].1 - INDICATOR_WIDTH).abs() < 1e-6
            && (settled[0].0 - 150.0).abs() < 1e-6,
        "only the second destination's full indicator remains, got {settled:?}"
    );
    t.finish();
}

/// Under reduced motion the first frame after a selection change shows the
/// new selection, where full motion has not moved yet.
#[test]
fn reduced_motion_shows_a_selection_change_on_its_first_frame() {
    let mut t = second_selected(MotionOverride::Full);
    let full = painted_indicators(&mut t);
    assert!(
        full.len() == 1 && (full[0].0 - 50.0).abs() < 1e-6,
        "full motion still shows the first destination on the first frame, got {full:?}"
    );
    t.settle();
    t.finish();

    let mut t = second_selected(MotionOverride::Reduce);
    let reduced = painted_indicators(&mut t);
    assert!(
        reduced.len() == 1
            && (reduced[0].1 - INDICATOR_WIDTH).abs() < 1e-6
            && (reduced[0].0 - 150.0).abs() < 1e-6,
        "reduced motion shows the second destination's full indicator at once, got {reduced:?}"
    );
    t.finish();
}

/// The scale and the window x of every draw command painted under a transform that scales, the
/// scale rounded to hundredths: a scaled layer's scale reaches every command below it, as the
/// draw list composes each command's transform with the layers above it.
fn scaled_commands(t: &mut Tester) -> Vec<(f64, f64)> {
    t.frame()
        .draw_list()
        .iter()
        .map(|command| {
            let (x0, y0) = command.transform.transform_point(0.0, 0.0);
            let (x1, y1) = command.transform.transform_point(1.0, 0.0);
            (((x1 - x0).hypot(y1 - y0) * 100.0).round() / 100.0, x0)
        })
        .filter(|(scale, _)| (scale - 1.0).abs() > 1e-9)
        .collect()
}

/// The scales of the commands painted under a scaling transform, each destination cell's
/// commands counted once by the cell (100 px wide) they paint in: one entry per scaled icon.
fn scaled_icons(t: &mut Tester) -> Vec<(usize, f64)> {
    let mut icons: Vec<(usize, f64)> = scaled_commands(t)
        .into_iter()
        .map(|(scale, x)| ((x / 100.0).floor() as usize, scale))
        .collect();
    icons.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    icons.dedup();
    icons
}

/// A newly selected destination's icon bounces once, and the destination it leaves does
/// not; under reduced motion nothing bounces. The bounce is read from the scale its layer
/// composes into the icon's draw commands, by the destination cell they paint in.
#[test]
fn a_newly_selected_icon_bounces() {
    let mut t = second_selected(MotionOverride::Full);
    assert_eq!(scaled_icons(&mut t), [], "the bounce starts at rest");
    t.pump_for(Duration::from_millis(150));
    assert_eq!(
        scaled_icons(&mut t),
        [(1, 1.2)],
        "one icon, the newly selected one, at the bounce's peak"
    );
    t.settle();
    assert_eq!(scaled_icons(&mut t), [], "the bounce settles");
    t.finish();

    let mut reduced = second_selected(MotionOverride::Reduce);
    reduced.pump_for(Duration::from_millis(150));
    assert_eq!(
        scaled_icons(&mut reduced),
        [],
        "no bounce under reduced motion"
    );
    reduced.finish();
}

/// A destination whose selected icon is built differently from its plain one still bounces
/// on selection.
#[test]
fn a_distinct_selected_icon_bounces_too() {
    let destinations = || {
        vec![
            NavigationDestination::new(icon(), "Home"),
            NavigationDestination::new(icon(), "Profile").selected_icon(
                flui_sdk::widgets::Padding::all(0.0).child(Icon::new(IconData::new(0xE7FD))),
            ),
        ]
    };
    let mut t = mount(NavigationBar::new(destinations()).selected_index(0));
    t.pump();
    t.replace_root(bar(NavigationBar::new(destinations()).selected_index(1)));
    t.pump();
    t.pump_for(Duration::from_millis(150));
    let scaled: Vec<f64> = scaled_icons(&mut t)
        .into_iter()
        .map(|(_, scale)| scale)
        .collect();
    assert_eq!(scaled, [1.2], "the selected icon at the bounce's peak");
    t.finish();
}
