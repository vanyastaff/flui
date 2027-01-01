//! `SymbolEffect` and `PathEffect`: each motion at its peak, read from the composited scale,
//! turn and opacity; one-shot plays per change and per repeat; a repeating effect finishing
//! its cycle; the replace cross-fade and its semantics; transitions on first application;
//! reduced motion; speed; and paths drawn on and off.

use std::num::NonZeroU32;
use std::time::Duration;

use flui_animation::{ConstantAnimation, MotionOverride};
use flui_foundation::geometry::{Matrix4, Size};
use flui_objects::RenderConstrainedBox;
use flui_painting::DrawOp;
use flui_rendering::layout::Mounted;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_view::View;
use flui_widgets::{
    AnimatedIcon, AnimatedIconData, Icon, IconCommand, IconData, IconPath, PathEffect, SizedBox,
    Speed, SymbolEffect, TickerMode,
};

use crate::common::{TICK_DUE, loosely};

/// One straight stroke 20 units long, still across its two frames.
const LINE: AnimatedIconData = AnimatedIconData::from_static(
    24.0,
    &[0.0, 1.0],
    &[],
    &[IconPath::new(
        &[1.0, 1.0],
        &[
            IconCommand::move_to(&[[2.0, 12.0], [2.0, 12.0]]),
            IconCommand::line_to(&[[22.0, 12.0], [22.0, 12.0]]),
        ],
    )],
    false,
);

/// `view` at the size it asks for, its first frame at time zero.
fn mount(view: impl View) -> Tester {
    let mut t = loosely(view, SIDE);
    t.pump_for(TICK_DUE);
    t
}

/// As [`mount`], in an application whose motion policy is to reduce it.
fn mount_reduced(view: impl View) -> Tester {
    let mut t = loosely(SizedBox::shrink(), SIDE);
    t.platform().set_motion(MotionOverride::Reduce);
    show(&mut t, view);
    t
}

/// Shows `view` in place of the last one, its first frame at the same time.
fn show(t: &mut Tester, view: impl View) {
    t.replace_root(Constrain::loose(Size::new(SIDE, SIDE)).child(view));
    t.pump_for(Duration::ZERO);
}

/// Every glyph the window shows: its transform and its opacity, in paint order.
fn glyphs(t: &mut Tester) -> Vec<(Matrix4, f64)> {
    let shown = t.frame().shown_commands();
    shown
        .into_iter()
        .filter(|shown| matches!(shown.command.op, DrawOp::Paragraph { .. }))
        .map(|shown| (shown.command.transform, shown.opacity))
        .collect()
}

/// The opacity of every glyph shown, in paint order.
fn opacities(t: &mut Tester) -> Vec<f64> {
    glyphs(t).into_iter().map(|(_, opacity)| opacity).collect()
}

/// The opacity of the one glyph: 0 where none is drawn.
fn opacity(t: &mut Tester) -> f64 {
    match opacities(t).as_slice() {
        [] => 0.0,
        [one] => *one,
        several => panic!("one glyph: {several:?}"),
    }
}

/// Where the one glyph's unit vector along x ends up.
fn x_axis(t: &mut Tester) -> (f64, f64) {
    let glyphs = glyphs(t);
    let [(matrix, _)] = glyphs.as_slice() else {
        panic!("one glyph: {glyphs:?}");
    };
    let (x0, y0) = matrix.transform_point(0.0, 0.0);
    let (x1, y1) = matrix.transform_point(1.0, 0.0);
    (x1 - x0, y1 - y0)
}

/// How much the glyph is scaled.
fn scale(t: &mut Tester) -> f64 {
    let (x, y) = x_axis(t);
    x.hypot(y)
}

/// How far the glyph is turned, in turns.
fn turns(t: &mut Tester) -> f64 {
    let (x, y) = x_axis(t);
    y.atan2(x) / std::f64::consts::TAU
}

/// The width of the icon, effect and all.
fn width(t: &mut Tester) -> f64 {
    let boxes = t.frame().render_all::<Mounted<RenderConstrainedBox>>();
    boxes[0].size.expect("the icon is laid out").width
}

/// The drawn length of the vector icon's one path, or 0 when nothing is drawn.
fn drawn_length(t: &mut Tester) -> f64 {
    let drawn = t.frame().draw_list();
    drawn
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::Path { path, .. } => Some(command.payload(*path).length()),
            _ => None,
        })
        .sum()
}

/// The space an icon is given.
const SIDE: f64 = 200.0;

fn ms(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

fn glyph(code: u32) -> Icon {
    Icon::new(IconData::new(code)).size(24.0)
}

fn close(actual: f64, expected: f64, what: &str) {
    assert!(
        (actual - expected).abs() < 0.02,
        "{what}: expected {expected}, got {actual}"
    );
}

/// Each motion at its peak: a bounce's scale a third of the way, a wiggle's first turn, a
/// steady rotation a quarter turn in, a pulse's lowest opacity and a breath's largest scale
/// half way, and an appearing icon half grown; each at rest at the end of its cycle.
#[test]
pub(crate) fn each_effect_peaks_where_its_timing_says() {
    let mut bounce = mount(glyph(1).symbol_effect(SymbolEffect::bounce().on_change(0)));
    show(
        &mut bounce,
        glyph(1).symbol_effect(SymbolEffect::bounce().on_change(1)),
    );
    bounce.pump_for(ms(150));
    close(scale(&mut bounce), 1.2, "a bounce at its peak");
    bounce.pump_for(ms(400));
    close(scale(&mut bounce), 1.0, "a bounce at rest");

    let mut wiggle = mount(glyph(1).symbol_effect(SymbolEffect::wiggle().on_change(0)));
    show(
        &mut wiggle,
        glyph(1).symbol_effect(SymbolEffect::wiggle().on_change(1)),
    );
    wiggle.pump_for(ms(125));
    close(turns(&mut wiggle), 0.03, "a wiggle's first turn");
    wiggle.pump_for(ms(400));
    close(turns(&mut wiggle), 0.0, "a wiggle at rest");

    let rotate = |active| glyph(1).symbol_effect(SymbolEffect::rotate().active(active));
    let mut spin = mount(rotate(true));
    spin.pump_for(ms(250));
    close(
        turns(&mut spin),
        0.25,
        "a steady rotation a quarter of a second in",
    );

    let mut pulse = mount(glyph(1).symbol_effect(SymbolEffect::pulse().active(true)));
    pulse.pump_for(ms(500));
    close(opacity(&mut pulse), 0.35, "a pulse at its lowest");
    pulse.pump_for(ms(500));
    close(opacity(&mut pulse), 1.0, "a pulse back up");

    let mut breathe = mount(glyph(1).symbol_effect(SymbolEffect::breathe().active(true)));
    breathe.pump_for(ms(1000));
    close(scale(&mut breathe), 1.1, "a breath at its largest");

    let mut appear = mount(glyph(1).symbol_effect(SymbolEffect::appear()));
    close(opacity(&mut appear), 0.0, "an appearing icon starts unseen");
    appear.pump_for(ms(300));
    close(opacity(&mut appear), 1.0, "and ends seen");
    close(scale(&mut appear), 1.0, "at its own size");
    bounce.finish();
    wiggle.finish();
    // These three never come to rest: taken down before the end waits for that.
    for mut endless in [spin, pulse, breathe] {
        endless.replace_root(SizedBox::shrink());
        endless.finish();
    }
    appear.finish();
}

/// A one-shot effect does not play on the first build or on a rebuild with the same value;
/// a new value plays it once, and `repeat(3)` three times.
#[test]
pub(crate) fn a_one_shot_effect_plays_per_change_and_repeat() {
    let bounce = |value| glyph(1).symbol_effect(SymbolEffect::bounce().on_change(value));
    let mut stage = mount(bounce(7));
    stage.pump_for(ms(150));
    close(scale(&mut stage), 1.0, "the first build is still");
    show(&mut stage, bounce(7));
    stage.pump_for(ms(150));
    close(scale(&mut stage), 1.0, "the same value is still");

    let thrice = |value| {
        glyph(1).symbol_effect(
            SymbolEffect::bounce()
                .on_change(value)
                .repeat(NonZeroU32::new(3).expect("three")),
        )
    };
    stage.finish();
    let mut stage = mount(thrice(0));
    show(&mut stage, thrice(1));
    stage.pump_for(ms(150));
    close(scale(&mut stage), 1.2, "the first bounce");
    stage.pump_for(ms(500));
    close(scale(&mut stage), 1.2, "the second bounce at its peak");
    stage.pump_for(ms(500));
    close(scale(&mut stage), 1.2, "the third bounce at its peak");
    stage.pump_for(ms(500));
    close(scale(&mut stage), 1.0, "at rest after three");
    stage.pump_for(ms(150));
    close(scale(&mut stage), 1.0, "and no fourth");
    stage.finish();
}

/// A repeating effect turned off finishes the cycle in progress and then stays at rest.
#[test]
pub(crate) fn a_repeating_effect_finishes_its_cycle_when_turned_off() {
    let pulse = |active| glyph(1).symbol_effect(SymbolEffect::pulse().active(active));
    let mut stage = mount(pulse(true));
    stage.pump_for(ms(1250));
    let dimmed = opacity(&mut stage);
    assert!(dimmed < 0.9, "a quarter into the second cycle: {dimmed}");
    show(&mut stage, pulse(false));
    stage.pump_for(ms(250));
    close(
        opacity(&mut stage),
        0.35,
        "the cycle runs on to its lowest point",
    );
    stage.pump_for(ms(600));
    close(opacity(&mut stage), 1.0, "and ends at rest");
    stage.pump_for(ms(500));
    close(opacity(&mut stage), 1.0, "where it stays");
    stage.finish();
}

/// A replace fades the old glyph out under the new one; only the new label is in the
/// semantics tree, from the first frame of the fade on, and the old glyph is gone at its end.
#[test]
pub(crate) fn a_replace_cross_fades_and_only_the_new_label_is_heard() {
    let icon = |code, label: &str| {
        glyph(code)
            .semantic_label(label)
            .symbol_effect(SymbolEffect::replace())
    };
    let mut stage = mount(icon(1, "Play"));
    // Half a tick of the display later, so that 125 ms from here is a tick.
    stage.pump_for(Duration::from_micros(8_334));
    assert_eq!(opacities(&mut stage), [1.0], "one glyph at rest");
    show(&mut stage, icon(2, "Pause"));
    let first = stage.platform().accessibility_tree();
    assert!(
        first.find_by_label("Pause").is_ok(),
        "the new label is heard on the first frame, while the glyph is unseen"
    );
    assert!(
        first.find_by_label("Play").is_err(),
        "and the old one is not"
    );
    stage.pump_for(ms(125));
    let fading = opacities(&mut stage);
    assert_eq!(fading.len(), 2, "both glyphs mid-fade: {fading:?}");
    close(fading[0], 0.5, "the new glyph half in");
    close(fading[1], 0.5, "the old glyph half out");
    let tree = stage.platform().accessibility_tree();
    assert!(tree.find_by_label("Pause").is_ok(), "the new label");
    assert!(
        tree.find_by_label("Play").is_err(),
        "the old label is not heard"
    );

    stage.pump_for(ms(200));
    assert_eq!(opacities(&mut stage), [1.0], "the old glyph is gone");

    show(&mut stage, icon(2, "Pause"));
    stage.pump_for(ms(100));
    assert_eq!(opacities(&mut stage), [1.0], "the same glyph does not fade");
    stage.finish();
}

/// A replace by a smaller icon takes the new icon's size at once: the old one fades over it
/// without holding the layout.
#[test]
pub(crate) fn a_replace_sizes_to_the_new_icon_only() {
    let icon = |code, size| {
        Icon::new(IconData::new(code))
            .size(size)
            .symbol_effect(SymbolEffect::replace())
    };
    let mut stage = mount(icon(1, 48.0));
    assert_eq!(width(&mut stage), 48.0);
    show(&mut stage, icon(2, 24.0));
    stage.pump_for(ms(125));
    assert_eq!(opacities(&mut stage).len(), 2, "both glyphs mid-fade");
    assert_eq!(width(&mut stage), 24.0, "the new size during the fade");
    stage.finish();
}
/// A transition plays when first applied: on mount, unless `animate_on_appear` is off, and
/// when it takes another effect's place.
#[test]
pub(crate) fn transitions_play_when_first_applied() {
    let mut stage = mount(glyph(1).symbol_effect(SymbolEffect::appear().animate_on_appear(false)));
    close(opacity(&mut stage), 1.0, "mounted at its end state");

    show(
        &mut stage,
        glyph(1).symbol_effect(SymbolEffect::disappear()),
    );
    stage.pump_for(ms(125));
    let leaving = opacity(&mut stage);
    assert!(
        leaving > 0.05 && leaving < 0.95,
        "a disappear mid-way: {leaving}"
    );
    stage.pump_for(ms(200));
    close(opacity(&mut stage), 0.0, "and hidden");
    stage.pump_for(ms(500));
    close(opacity(&mut stage), 0.0, "and it stays hidden");

    show(&mut stage, glyph(1).symbol_effect(SymbolEffect::appear()));
    stage.pump_for(ms(125));
    let coming = opacity(&mut stage);
    assert!(
        coming > 0.05 && coming < 0.95,
        "an appear mid-way: {coming}"
    );
    stage.pump_for(ms(200));
    close(opacity(&mut stage), 1.0, "and shown");
    stage.finish();
}

/// Under reduced motion one-shot and repeating effects leave the icon still, and
/// transitions land on their end state on the next frame.
#[test]
pub(crate) fn reduced_motion_keeps_the_icon_still_or_at_its_end() {
    let bounce = |value| glyph(1).symbol_effect(SymbolEffect::bounce().on_change(value));
    let mut stage = mount_reduced(bounce(0));
    show(&mut stage, bounce(1));
    stage.pump_for(ms(150));
    close(scale(&mut stage), 1.0, "a bounce is still");

    stage.finish();
    let mut stage = mount_reduced(glyph(1).symbol_effect(SymbolEffect::pulse().active(true)));
    stage.pump_for(ms(500));
    close(opacity(&mut stage), 1.0, "a pulse is still");

    stage.finish();
    let mut stage = mount_reduced(glyph(1).symbol_effect(SymbolEffect::disappear()));
    stage.pump_for(ms(16));
    close(opacity(&mut stage), 0.0, "a disappear lands hidden");

    let icon = |code| glyph(code).symbol_effect(SymbolEffect::replace());
    stage.finish();
    let mut stage = mount_reduced(icon(1));
    show(&mut stage, icon(2));
    stage.pump_for(ms(16));
    assert_eq!(
        opacities(&mut stage),
        [1.0],
        "a replace lands on the new glyph"
    );

    let mut stage = mount_reduced(
        AnimatedIcon::new(LINE, ConstantAnimation::new(0.0)).path_effect(PathEffect::draw_on()),
    );
    stage.pump_for(ms(16));
    close(drawn_length(&mut stage), 20.0, "a draw on lands whole");
    stage.finish();
}

/// A speed is a finite positive multiplier, and `speed(2)` plays an effect in half the time.
#[test]
pub(crate) fn a_speed_is_positive_and_finite_and_scales_the_timing() {
    for refused in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(Speed::try_new(refused), None, "{refused} is refused");
    }
    let double = Speed::try_new(2.0).expect("a positive speed");
    assert_eq!(double.get(), 2.0);
    assert_eq!(Speed::default(), Speed::NORMAL);

    let bounce =
        |value| glyph(1).symbol_effect(SymbolEffect::bounce().on_change(value).speed(double));
    let mut stage = mount(bounce(0));
    show(&mut stage, bounce(1));
    stage.pump_for(ms(75));
    close(scale(&mut stage), 1.2, "the peak in half the time");
    stage.pump_for(ms(200));
    close(scale(&mut stage), 1.0, "at rest in half the time");
    stage.finish();
}

/// A draw on traces the paths from nothing to whole and a draw off back to nothing; under
/// a muted ticker each lands at its end at once.
#[test]
pub(crate) fn a_path_effect_draws_the_paths_on_and_off() {
    let line = |effect| {
        AnimatedIcon::new(LINE, ConstantAnimation::new(0.0))
            .size(24.0)
            .path_effect(effect)
    };
    let mut stage = mount(SizedBox::shrink());
    show(&mut stage, line(PathEffect::draw_on()));
    close(drawn_length(&mut stage), 0.0, "nothing drawn at the start");
    stage.pump_for(ms(250));
    let half = drawn_length(&mut stage);
    assert!(half > 2.0 && half < 18.0, "part of the line: {half}");
    stage.pump_for(ms(300));
    close(drawn_length(&mut stage), 20.0, "the whole line");

    show(&mut stage, line(PathEffect::draw_off()));
    stage.pump_for(ms(250));
    let part = drawn_length(&mut stage);
    assert!(part > 2.0 && part < 18.0, "part undrawn: {part}");
    stage.pump_for(ms(300));
    close(drawn_length(&mut stage), 0.0, "nothing left");

    stage.finish();
    let mut muted = mount(TickerMode::new(line(PathEffect::draw_on())).enabled(false));
    close(
        drawn_length(&mut muted),
        20.0,
        "drawn whole under a muted ticker",
    );
    muted.finish();
}

/// A new speed on a running repeating effect takes hold from the current phase.
#[test]
pub(crate) fn a_new_speed_retimes_a_running_repeat() {
    let pulse = |speed| glyph(1).symbol_effect(SymbolEffect::pulse().active(true).speed(speed));
    let mut stage = mount(pulse(Speed::NORMAL));
    stage.pump_for(ms(250));
    show(
        &mut stage,
        pulse(Speed::try_new(2.0).expect("a positive speed")),
    );
    stage.pump_for(ms(125));
    close(
        opacity(&mut stage),
        0.35,
        "a quarter cycle, then a quarter of the faster cycle, reaches the lowest point",
    );
    stage.replace_root(SizedBox::shrink());
    stage.finish();
}
