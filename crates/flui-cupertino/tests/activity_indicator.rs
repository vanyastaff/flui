//! `CupertinoActivityIndicator` on virtual time: each tick's alpha against
//! Flutter's formula `A[(i − ⌊8·t / 1 s⌋) mod 8]`,
//! `A = [47, 47, 47, 47, 72, 97, 122, 147]` (`activity_indicator.dart`),
//! evaluated here independently of the widget.

use std::time::Duration;

use flui_cupertino::CupertinoActivityIndicator;
use flui_objects::RenderCustomPaint;
use flui_painting::DrawCommandBuf;
use flui_protocol::client::Connection as _;
use flui_sdk::geometry::Size;
use flui_sdk::painting::DrawOp;
use flui_sdk::rendering::layout::Mounted;
use flui_sdk::view::{GlobalKey, ViewExt as _};
use flui_sdk::widgets::{Row, SizedBox, TickerMode};
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{TestWindow, Tester, find};

use crate::common::{KeyedSubtree, KeyedSubtreeState, two_empty_registries, two_registries};

const ALPHAS: [u8; 8] = [47, 47, 47, 47, 72, 97, 122, 147];

/// Flutter's alpha for tick `index` at `millis` into a cycle.
fn flutter_alpha(index: i64, millis: i64) -> u8 {
    let active = (8 * millis).div_euclid(1000);
    ALPHAS[usize::try_from((index - active).rem_euclid(8)).expect("0..8")]
}

/// The alpha of every tick among `commands`, in paint order.
fn alphas<'a>(commands: impl IntoIterator<Item = &'a DrawCommandBuf>) -> Vec<u8> {
    commands
        .into_iter()
        .filter_map(|command| match &command.op {
            DrawOp::RRect { paint, .. } => Some(paint.color.to_rgba8()[3]),
            _ => None,
        })
        .collect()
}

/// The alpha the window shows in each of the eight places, clockwise from 12 o'clock, whether the
/// painter gave the tick there its alpha or the raster side turned another one to it.
pub fn tick_alphas(t: &mut Tester) -> Vec<u8> {
    let ticks: Vec<(f64, f64, u8)> = t
        .frame()
        .shown_commands()
        .iter()
        .filter_map(|shown| {
            let DrawOp::RRect { rrect, paint } = &shown.command.op else {
                return None;
            };
            let bounds = shown.command.payload(*rrect).rect;
            let bounds = shown.command.transform.transform_rect(&bounds);
            let centre = bounds.center();
            Some((centre.x, centre.y, paint.color.to_rgba8()[3]))
        })
        .collect();
    assert_eq!(ticks.len(), 8, "eight ticks: {ticks:?}");
    let mean = |of: fn(&(f64, f64, u8)) -> f64| ticks.iter().map(of).sum::<f64>() / 8.0;
    let (x, y) = (mean(|tick| tick.0), mean(|tick| tick.1));
    let mut places = [None; 8];
    for tick in &ticks {
        let clockwise = (tick.0 - x).atan2(y - tick.1).to_degrees();
        let place = (clockwise / 45.0).round();
        assert!((clockwise - place * 45.0).abs() < 1e-3, "{ticks:?}");
        places[(place as i32).rem_euclid(8) as usize] = Some(tick.2);
    }
    let alpha = |place: Option<u8>| place.unwrap_or_else(|| panic!("a tick a place: {ticks:?}"));
    places.map(alpha).to_vec()
}

/// The ticks on the screen follow Flutter's formula from the cycle's first tick, one step every
/// eighth of a second, with no frame of the tree between two moves of the indicator, and a move of
/// the retained indicator to another frame registry leaves the cycle as it is: under `key`, it moves
/// from the first ticker mode to the second and back, the one it left muted each time. A cycle that
/// stood while the indicator moved, or that began anew, breaks the formula after the move.
pub fn ticks_step_once_per_eighth_of_a_second() {
    let key: GlobalKey<KeyedSubtreeState> = GlobalKey::new();
    let tree = |at_first: bool| {
        two_registries(
            at_first,
            KeyedSubtree::new(key.clone(), CupertinoActivityIndicator::new()),
        )
    };
    let mut t = Tester::mount_in(tree(true), TestWindow::default());
    assert!(
        t.freeze_at(Duration::ZERO).ticking(),
        "the mounted indicator runs"
    );
    // The cycle began in the mount's last frame.
    let zero = t.connection().now().time;
    let mut at_first = true;
    for (millis, moved) in [
        // A window shows the time it will be seen at, up to two refreshes from the clock's: each
        // check keeps that far from a step, whose own time is the track's to hold.
        (0, false),
        (60, false),
        (185, true),
        (960, false),
        (1040, true),
        (1145, false),
    ] {
        let elapsed = t
            .connection()
            .now()
            .time
            .checked_sub(zero)
            .expect("the clock never runs back");
        t.pump_for(
            Duration::from_millis(millis)
                .checked_sub(elapsed)
                .expect("each check is later than the last"),
        );
        if millis > 0 {
            let made = t.frame().report().pipeline.frames_produced;
            assert_eq!(made, 0, "at {millis} ms, the tree made a frame");
        }
        if moved {
            let before = tick_alphas(&mut t);
            at_first = !at_first;
            t.replace_root(tree(at_first));
            t.pump();
            assert_eq!(
                tick_alphas(&mut t),
                before,
                "at {millis} ms, the move changes nothing on the screen"
            );
        }
        let expected: Vec<u8> = (0..8)
            .map(|index| flutter_alpha(index, i64::try_from(millis % 1000).expect("small")))
            .collect();
        assert_eq!(tick_alphas(&mut t), expected, "at {millis} ms");
    }
    t.finish_unchecked("the indicator spins for as long as it is mounted");
}

pub fn announced_as_a_loading_spinner() {
    let mut t = Tester::mount_in(
        Constrain::loose(Size::new(100.0, 100.0)).child(CupertinoActivityIndicator::new()),
        TestWindow::default(),
    );
    let node = t.read(&find::text("Loading"));
    assert_eq!(
        node.role,
        flui_protocol::wire::Role::ProgressIndicator,
        "{node:?}"
    );
    t.finish_unchecked("the indicator spins for as long as it is mounted");
}

/// An unmounted indicator leaves no running controller in any frame registry, the one it moved
/// to included: both ticker modes stay mounted and enabled, so a controller either kept would
/// keep the window busy.
pub fn unmount_releases_the_controller() {
    let key: GlobalKey<KeyedSubtreeState> = GlobalKey::new();
    let indicator = || KeyedSubtree::new(key.clone(), CupertinoActivityIndicator::new());
    let mut t = Tester::mount_in(two_registries(true, indicator()), TestWindow::default());
    t.replace_root(two_registries(false, indicator()));
    assert!(
        t.freeze_at(Duration::ZERO).ticking(),
        "the moved indicator runs"
    );
    t.replace_root(two_empty_registries());
    assert!(
        !t.freeze_at(Duration::ZERO).ticking(),
        "no controller is left running"
    );
    t.pump_for(Duration::from_millis(375));
    assert!(!t.freeze_at(Duration::ZERO).ticking());
    t.finish();
}

/// The indicator's node: a progress indicator labelled "Loading", with no value.
fn assert_announces_loading(t: &mut Tester, case: &str) {
    let node = t.read(&find::text("Loading"));
    assert_eq!(
        (node.role, node.value.as_deref()),
        (flui_protocol::wire::Role::ProgressIndicator, None),
        "{case}: {node:?}"
    );
}

/// Reduced motion, chosen before the indicator mounts or while it spins, stops its ticks at
/// rest with all eight shown and its loading announced, and leaves no ticker asking for frames;
/// full motion resumes the cycle, and the unmounted indicator leaves none running.
pub fn reduced_motion_keeps_visible_loading_without_continuation() {
    use flui_sdk::animation::MotionOverride;
    fn live() {
        policy_case(false);
    }
    fn initial() {
        policy_case(true);
    }
    fn policy_case(initially_reduced: bool) {
        let case = if initially_reduced { "initial" } else { "live" };
        let mut t = Tester::mount_in(SizedBox::shrink(), TestWindow::default());
        t.platform().set_motion(if initially_reduced {
            MotionOverride::Reduce
        } else {
            MotionOverride::Full
        });
        t.replace_root(CupertinoActivityIndicator::new());
        t.pump();
        if !initially_reduced {
            t.pump_for(Duration::from_millis(250));
            t.platform().set_motion(MotionOverride::Reduce);
            t.pump();
        }
        let stopped = tick_alphas(&mut t);
        assert_eq!(
            stopped.len(),
            8,
            "{case}: static loading retains all eight ticks"
        );
        assert!(stopped.iter().any(|alpha| *alpha > 0), "{case}");
        t.pump_for(Duration::from_millis(375));
        assert_eq!(
            tick_alphas(&mut t),
            stopped,
            "{case}: Reduce stops visible motion"
        );
        assert!(
            !t.freeze_at(Duration::ZERO).ticking(),
            "{case}: a parked indicator needs no continuation"
        );
        assert_announces_loading(&mut t, case);
        t.platform().set_motion(MotionOverride::Full);
        t.pump();
        let resumed = tick_alphas(&mut t);
        t.pump_for(Duration::from_millis(150));
        assert_ne!(
            tick_alphas(&mut t),
            resumed,
            "{case}: Full resumes visible motion"
        );
        t.replace_root(SizedBox::shrink());
        assert!(
            !t.freeze_at(Duration::ZERO).ticking(),
            "{case}: unmounted, nothing runs"
        );
        t.finish();
    }
    crate::common::run_cases(&[("live preference", live), ("initial preference", initial)]);
}

/// An indicator whose ticker mode is disabled, or that has no frame registry at all, still
/// paints its eight ticks at rest and announces its loading; enabled, or moved under the
/// window's registry, it resumes, and the unmounted indicator leaves nothing running.
///
/// The registry-less place is a subtree an application gives none with `VsyncScope::detached`,
/// and the indicator moves out of it under a `GlobalKey`, keeping its state.
pub fn inactive_loading_stays_visible_and_resumes() {
    use flui_sdk::view::environment::VsyncScope;
    fn disabled() {
        let mut t = Tester::mount_in(
            TickerMode::new(CupertinoActivityIndicator::new()).enabled(false),
            TestWindow::default(),
        );
        t.pump_for(Duration::from_millis(500));
        assert_eq!(tick_alphas(&mut t), ALPHAS, "disabled: at rest");
        assert_announces_loading(&mut t, "disabled");
        t.replace_root(TickerMode::new(CupertinoActivityIndicator::new()));
        resumes(t, "disabled");
    }
    fn detached() {
        let key: GlobalKey<KeyedSubtreeState> = GlobalKey::new();
        let indicator = || {
            KeyedSubtree::new(
                key.clone(),
                TickerMode::new(CupertinoActivityIndicator::new()),
            )
        };
        let mut t = Tester::mount_in(
            Row::new((
                VsyncScope::detached(indicator()).boxed(),
                SizedBox::shrink().boxed(),
            )),
            TestWindow::default(),
        );
        t.pump_for(Duration::from_millis(500));
        assert_eq!(tick_alphas(&mut t), ALPHAS, "detached: at rest");
        assert!(
            !t.freeze_at(Duration::ZERO).ticking(),
            "detached: no registry, no frames"
        );
        assert_announces_loading(&mut t, "detached");
        t.replace_root(Row::new((
            VsyncScope::detached(SizedBox::shrink()).boxed(),
            indicator().boxed(),
        )));
        resumes(t, "detached");
    }
    /// The indicator the last step moved or enabled runs, and unmounted leaves nothing running.
    fn resumes(mut t: Tester, case: &str) {
        t.pump();
        let resumed = tick_alphas(&mut t);
        t.pump_for(Duration::from_millis(150));
        assert_ne!(tick_alphas(&mut t), resumed, "{case}: resumes");
        t.replace_root(SizedBox::shrink());
        assert!(
            !t.freeze_at(Duration::ZERO).ticking(),
            "{case}: unmounted, nothing runs"
        );
        t.finish();
    }
    crate::common::run_cases(&[("disabled", disabled), ("detached", detached)]);
}

/// Mounts `indicator` under loose constraints of 100 points, with its agent.
fn mount_one(indicator: CupertinoActivityIndicator) -> Tester {
    Tester::mount_in(
        Constrain::loose(Size::new(100.0, 100.0)).child(indicator),
        TestWindow::default(),
    )
}

/// The size the indicator laid itself out at: its painter's, which the semantics around it
/// takes.
fn laid_out_size(t: &mut Tester) -> (f64, f64) {
    let size = t
        .frame()
        .only::<Mounted<RenderCustomPaint>>()
        .expect("the indicator paints through one painter")
        .size
        .expect("the painter is laid out");
    (size.width, size.height)
}

/// `radius` sizes the indicator as a square of twice it, and an invalid
/// radius keeps the default 10; `color` tints every tick with the colour it
/// resolves to, keeping each tick's own alpha.
pub fn radius_and_color_size_and_tint_the_ticks() {
    use flui_cupertino::CupertinoColors;
    let mut t = mount_one(
        CupertinoActivityIndicator::new()
            .radius(14.0)
            .color(CupertinoColors::SYSTEM_RED),
    );
    assert_eq!(laid_out_size(&mut t), (28.0, 28.0));
    let [red, green, blue, _] = CupertinoColors::SYSTEM_RED.color.to_rgba8();
    let colors: Vec<[u8; 4]> = t
        .frame()
        .draw_list()
        .into_iter()
        .filter_map(|command| match command.op {
            DrawOp::RRect { paint, .. } => Some(paint.color.to_rgba8()),
            _ => None,
        })
        .collect();
    let expected: Vec<[u8; 4]> = ALPHAS
        .iter()
        .map(|alpha| [red, green, blue, *alpha])
        .collect();
    assert_eq!(colors, expected, "light red, each tick at its own alpha");
    t.finish_unchecked("the indicator spins for as long as it is mounted");

    for radius in [0.0, -3.0, f64::NAN, f64::INFINITY, f64::MAX] {
        let mut t = mount_one(CupertinoActivityIndicator::new().radius(radius));
        assert_eq!(
            laid_out_size(&mut t),
            (20.0, 20.0),
            "radius {radius} keeps the default"
        );
        assert_eq!(
            alphas(&t.frame().draw_list()).len(),
            8,
            "radius {radius} still paints"
        );
        t.finish_unchecked("the indicator spins for as long as it is mounted");
    }
}

/// `animating(false)` paints the ticks at rest and requests no frames; a
/// rebuild that turns it on starts the cycle, and one that turns it off again
/// stops it with no continuation frame.
pub fn animating_starts_and_stops_a_mounted_indicator() {
    let indicator = |animating: bool| {
        Constrain::loose(Size::new(100.0, 100.0))
            .child(CupertinoActivityIndicator::new().animating(animating))
    };
    let mut t = Tester::mount_in(indicator(false), TestWindow::default());
    assert_eq!(
        alphas(&t.frame().draw_list()),
        ALPHAS,
        "still ticks at rest"
    );
    assert!(
        !t.freeze_at(Duration::ZERO).ticking(),
        "a still indicator requests no frames"
    );
    t.pump_for(Duration::from_millis(250));
    assert_eq!(alphas(&t.frame().draw_list()), ALPHAS);

    t.replace_root(indicator(true));
    assert!(
        t.freeze_at(Duration::ZERO).ticking(),
        "turning it on starts the cycle"
    );
    // The first tick after the start anchors the cycle.
    t.pump();
    let started = tick_alphas(&mut t);
    t.pump_for(Duration::from_millis(150));
    assert_ne!(tick_alphas(&mut t), started, "the ticks move");

    t.replace_root(indicator(false));
    assert!(
        !t.freeze_at(Duration::ZERO).ticking(),
        "turning it off leaves no continuation"
    );
    assert_eq!(alphas(&t.frame().draw_list()), ALPHAS, "back at rest");
    t.pump_for(Duration::from_millis(375));
    assert_eq!(alphas(&t.frame().draw_list()), ALPHAS);
    t.finish();
}

/// `partially_revealed(p)` shows `ceil(8 · p)` ticks from 12 o'clock at
/// alpha 147, Flutter's `i < 8 · progress` (`activity_indicator.dart:179`);
/// at `1.0` the eight ticks rest. It never animates, ignores `animating`,
/// and publishes its progress as a percentage. A progress outside `0..=1` is
/// clamped and NaN reveals nothing.
pub fn partially_revealed_shows_still_ticks_for_its_progress() {
    let rows: [(f64, Vec<u8>, &str); 7] = [
        (0.5, vec![147; 4], "50%"),
        (0.1, vec![147; 1], "10%"),
        (0.0, vec![], "0%"),
        (1.0, ALPHAS.to_vec(), "100%"),
        (1.5, ALPHAS.to_vec(), "100%"),
        (-0.5, vec![], "0%"),
        (f64::NAN, vec![], "0%"),
    ];
    for (progress, expected, announced) in rows {
        let mut t = mount_one(
            CupertinoActivityIndicator::partially_revealed(progress)
                .animating(true)
                .radius(12.0),
        );
        assert_eq!(
            alphas(&t.frame().draw_list()),
            expected,
            "progress {progress}"
        );
        assert_eq!(laid_out_size(&mut t), (24.0, 24.0));
        {
            let still = t.freeze_at(Duration::ZERO);
            assert!(
                still.running().is_empty(),
                "progress {progress} requests no frames: {:?}",
                still.running()
            );
        }
        t.pump_for(Duration::from_millis(250));
        assert_eq!(
            alphas(&t.frame().draw_list()),
            expected,
            "progress {progress} stays"
        );
        let node = t.read(&find::text("Loading"));
        assert_eq!(
            node.role,
            flui_protocol::wire::Role::ProgressIndicator,
            "{node:?}"
        );
        assert_eq!(
            node.value.as_deref(),
            Some(announced),
            "progress {progress}"
        );
        t.finish();
    }
}

/// The indicator's label is the scope's: "Wird geladen" under a German `Localizations` that
/// binds a pack of `WidgetsMessages`.
pub fn an_indicator_is_labelled_in_the_scopes_language() {
    use flui_sdk::platform::Locale;
    use flui_sdk::widgets::{Localizations, Pack, WidgetsMessages, pack};

    const GERMAN: Pack<WidgetsMessages> = pack!(WidgetsMessages, "de", "l10n/de.toml");
    let mut t = Tester::mount_in(
        Localizations::new(
            Locale::try_new("de", None::<&str>).expect("valid German locale"),
            Constrain::loose(Size::new(100.0, 100.0)).child(CupertinoActivityIndicator::new()),
        )
        .message_packs([GERMAN.bound()]),
        TestWindow::default(),
    );
    let node = t.read(&find::text("Wird geladen"));
    assert_eq!(
        node.role,
        flui_protocol::wire::Role::ProgressIndicator,
        "{node:?}"
    );
    t.finish_unchecked("the indicator spins for as long as it is mounted");
}
