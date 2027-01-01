//! Integration tests for [`CupertinoButton`]: pointer tap delivery, focus and
//! keyboard activation, accessibility availability, the press fade under a
//! held contact and across a move to another frame registry and unmount,
//! the opacity layer it composites, and the fill's resolved alpha.

use crate::common;

use flui_cupertino::{CupertinoButton, CupertinoColors};
use flui_objects::RenderAnimatedOpacity;
use flui_protocol::tree::outline;
use flui_protocol::wire::{ActionName, Role};
use flui_rendering::layout::Mounted;
use flui_sdk::geometry::Size;
use flui_sdk::painting::DrawOp;
use flui_sdk::view::SignalWriteExt;
use flui_sdk::widgets::SizedBox;
use flui_sdk::widgets::Text;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::tree::children_of;
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec, find, matcher};

/// A window a button fits in: 100 points across, 60 tall.
fn button_window() -> TestWindow {
    TestWindow::new(WindowSpec::new(100, 60))
}

/// A press of the button labelled "Tap" held for `hold`, at its centre.
fn press_held(t: &mut Tester, hold: std::time::Duration) {
    let at = t.rect(&find::button("Tap")).center();
    t.perform(
        &Gesture::new()
            .pointer(Pointer::touch(at).down().hold(hold).up())
            .build(),
    );
}

#[test]
fn tap_callback_writes_a_signal_and_rebuilds_its_reader() {
    let probe = common::SignalProbe::new(|signals| {
        CupertinoButton::new(Text::new("Tap"))
            .on_pressed(move |ctx| signals.count.update(ctx, |count| *count += 1))
    });
    let mut t = Tester::mount_in(probe.view(), button_window());
    t.tap(&find::button("Tap"));
    assert_eq!(probe.value(), Ok(1));
    t.pump();
    assert_eq!(probe.reads(), [0, 1]);
    t.finish();
}

#[test]
fn an_active_button_press_fade_migrates_and_retires() {
    exercise_button_fade_migration(false);
}

#[test]
fn an_active_button_release_fade_migrates_and_retires() {
    exercise_button_fade_migration(true);
}

/// A tap's fade, pressing or releasing, keeps its opacity when the retained button moves to
/// another frame registry, and that registry runs it on: under a `GlobalKey`, the button moves
/// from the first ticker mode to the second, and the first is muted, so a fade left in it would
/// stop. The fade ends at full opacity, compositing nothing, with no ticker left running; a
/// second tap starts another, and the unmounted button leaves none running in either registry.
fn exercise_button_fade_migration(releasing: bool) {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    use flui_sdk::painting::DrawOp;
    use flui_sdk::painting::styling::Color;
    use flui_sdk::view::GlobalKey;
    use flui_sdk::widgets::ColoredBox;

    use common::{KeyedSubtree, KeyedSubtreeState, two_empty_registries, two_registries};

    let phase = if releasing { "release" } else { "press" };
    let taps = Rc::new(Cell::new(0));
    let key: GlobalKey<KeyedSubtreeState> = GlobalKey::new();
    let tree = |at_first: bool| {
        let taps = Rc::clone(&taps);
        two_registries(
            at_first,
            KeyedSubtree::new(
                key.clone(),
                CupertinoButton::new(ColoredBox::new(Color::RED).child(SizedBox::new(40.0, 20.0)))
                    .on_pressed(move |_| {
                        taps.set(taps.get() + 1);
                    }),
            ),
        )
    };
    let button = find::role(Role::Button);
    let mut t = Tester::mount_in(tree(true), TestWindow::default());
    // The tap's own frames take the press into its fade-out; the release's fade-in follows
    // once that leg has run its 120 ms, and is under way 40 ms later.
    t.tap(&button);
    if releasing {
        t.pump_for(Duration::from_millis(160));
    }
    let before = fade_opacity(&mut t);
    assert!(
        before > 0.4 && before < 1.0,
        "active {phase} fade: {before}"
    );
    assert_eq!(opacity_layers(&mut t), 1, "the active fade composites");
    assert!(t.freeze_at(Duration::ZERO).ticking());
    assert_eq!(taps.get(), 1);

    t.replace_root(tree(false));
    // The fade resumes at the time it last sampled, on the new registry's first tick.
    t.pump();
    let migrated = fade_opacity(&mut t);
    assert!((migrated - before).abs() < 1e-9, "{before} -> {migrated}");
    assert_eq!(opacity_layers(&mut t), 1);
    t.pump_for(Duration::from_millis(20));
    let advanced = fade_opacity(&mut t);
    assert!(
        if releasing {
            advanced > migrated
        } else {
            advanced < migrated
        },
        "the new registry runs the selected fade phase: {migrated} -> {advanced}"
    );
    assert_eq!(opacity_layers(&mut t), 1, "the advancing fade composites");
    for _ in 0..3 {
        t.pump_for(Duration::from_millis(180));
    }
    assert!((fade_opacity(&mut t) - 1.0).abs() < 1e-9);
    assert_eq!(opacity_layers(&mut t), 0, "full opacity composites nothing");
    assert!(
        t.frame().draw_list().iter().any(|command| {
            matches!(&command.op, DrawOp::Rect { paint, .. } if paint.color == Color::RED)
        }),
        "the child remains painted after the release"
    );
    assert!(
        !t.freeze_at(Duration::ZERO).ticking(),
        "the release does not retrigger itself"
    );
    assert_eq!(taps.get(), 1);

    t.tap(&button);
    t.pump_for(Duration::from_millis(20));
    assert!(
        t.freeze_at(Duration::ZERO).ticking(),
        "a second tap starts another fade"
    );
    assert_eq!(taps.get(), 2);
    t.replace_root(two_empty_registries());
    assert!(
        !t.freeze_at(Duration::ZERO).ticking(),
        "unmount retires the active fade"
    );
    t.pump_for(Duration::from_secs(1));
    assert!(!t.freeze_at(Duration::ZERO).ticking());
    assert_eq!(taps.get(), 2);
    t.finish();
}

/// The opacity the button's fade holds in the frame presented last.
fn fade_opacity(t: &mut Tester) -> f64 {
    t.frame()
        .read::<Mounted<RenderAnimatedOpacity>, f64>(&find::role(Role::Button), |fade| {
            fade.configuration().opacity()
        })
        .expect("the button fades through one render object")
}

/// How many opacity layers the scene presented last composites: the button's fade composites
/// one while it is neither fully opaque nor fully transparent, and none otherwise.
fn opacity_layers(t: &mut Tester) -> usize {
    t.frame()
        .layers()
        .kinds()
        .filter(|kind| *kind == "Opacity")
        .count()
}

/// The child label merges into one button node, with the same enabled state
/// that governs pointer interaction and the click a screen reader activates.
#[test]
fn cupertino_button_with_text_child_announces_one_labelled_button_node() {
    assert_button_announcement(
        CupertinoButton::new(Text::new("Tap")).on_pressed(|_ctx| {}),
        Announced {
            disabled: false,
            click: true,
            context_menu: false,
        },
    );
}

/// A button that only long presses is enabled and offers its long press as
/// the context menu, as a detector with `on_long_press` does.
#[test]
fn long_press_only_button_announces_enabled() {
    assert_button_announcement(
        CupertinoButton::new(Text::new("Tap")).on_long_press(|_ctx| {}),
        Announced {
            disabled: false,
            click: false,
            context_menu: true,
        },
    );
}

#[test]
fn disabled_button_announces_disabled() {
    assert_button_announcement(
        CupertinoButton::new(Text::new("Tap")),
        Announced {
            disabled: true,
            click: false,
            context_menu: false,
        },
    );
}

/// What a button's node says and offers.
struct Announced {
    disabled: bool,
    click: bool,
    context_menu: bool,
}

fn assert_button_announcement(button: CupertinoButton, expected: Announced) {
    let mut t = Tester::mount_in(
        Constrain::loose(Size::new(200.0, 200.0)).child(button),
        TestWindow::default(),
    );
    let node = t.read(&find::text("Tap"));
    let tree = t.snapshot();
    let shown = outline(&tree.nodes);

    assert_eq!(node.role, Role::Button, "{shown}");
    assert_eq!(
        node.disabled, expected.disabled,
        "the accessibility node must report interaction availability. Tree was:\n{shown}"
    );
    assert_eq!(
        (
            node.actions.contains(&ActionName::Invoke),
            node.actions.contains(&ActionName::ShowContextMenu),
        ),
        (expected.click, expected.context_menu),
        "the node offers the click and the context menu its callbacks give. Tree was:\n{shown}"
    );
    assert!(
        children_of(&tree, node.id).is_some_and(|below| below.is_empty()),
        "the child paragraph's label must merge into the button's own node, not form a \
         separate child node. Tree was:\n{shown}"
    );
    t.finish();
}

/// The identifier a `CupertinoButton`'s author gives it (ADR-0240) is the
/// `author_id` of the button's node, and is never announced.
#[test]
fn button_publishes_its_identifier() {
    let mut t = Tester::mount_in(
        Constrain::loose(Size::new(200.0, 200.0)).child(
            CupertinoButton::new(Text::new("Tap"))
                .on_pressed(|_ctx| {})
                .identifier("tap-button"),
        ),
        TestWindow::default(),
    );
    let node = t.read(&find::button("Tap"));
    assert_eq!(node.identifier.as_deref(), Some("tap-button"), "{node:?}");
    assert!(
        node.description.is_none() && node.value.is_none(),
        "{node:?}"
    );
    t.finish();
}

/// `CupertinoButton` is `Semantics(button: true)` in Flutter 3.50.1, no container
/// (`packages/flutter/lib/src/cupertino/button.dart:572`): a label around it names the button's
/// own node, which keeps the button's identifier and its tap (ADR-0407).
#[test]
fn a_label_around_a_button_names_the_buttons_own_node() {
    let taps = std::rc::Rc::new(std::cell::Cell::new(0_u32));
    let counter = std::rc::Rc::clone(&taps);
    let mut t = Tester::mount_in(
        Constrain::loose(Size::new(200.0, 200.0)).child(
            flui_sdk::widgets::Semantics::new().label("Send").child(
                CupertinoButton::new(Text::new("Go"))
                    .on_pressed(move |_ctx| counter.set(counter.get() + 1))
                    .identifier("send"),
            ),
        ),
        TestWindow::default(),
    );
    let named = t.read(&find::text_containing("Send"));
    assert_eq!(named.role, Role::Button, "{named:?}");
    assert_eq!(named.identifier.as_deref(), Some("send"), "{named:?}");
    assert_eq!(t.read(&find::role(Role::Button)).id, named.id, "one node");
    t.tap(&find::text_containing("Send"));
    assert_eq!(taps.get(), 1);
    t.finish();
}

/// A button with both callbacks answers a held contact with its long press
/// alone, and a quick one with its tap alone: the two compete in one press
/// group, as Flutter's `GestureDetector` with both slots does.
#[test]
fn a_held_press_long_presses_and_a_quick_one_taps() {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    let (taps, long_presses) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    let (tapped, held) = (Rc::clone(&taps), Rc::clone(&long_presses));
    let mut t = Tester::mount_in(
        CupertinoButton::new(Text::new("Tap"))
            .on_pressed(move |_ctx| tapped.set(tapped.get() + 1))
            .on_long_press(move |_ctx| held.set(held.get() + 1)),
        button_window(),
    );

    press_held(&mut t, Duration::from_millis(700));
    assert_eq!((taps.get(), long_presses.get()), (0, 1), "a held press");

    press_held(&mut t, Duration::ZERO);
    assert_eq!((taps.get(), long_presses.get()), (1, 1), "a quick press");
    t.finish();
}

/// A rebuild that adds or removes the long press reshapes the button's press
/// group: once the rebuilt button has a long press, a held press calls it;
/// once it has none again, a held press taps, as a tap with no long press
/// beside it does in Flutter, and so does a quick one.
#[test]
fn a_rebuild_that_adds_or_removes_the_long_press_reshapes_the_press() {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    use flui_sdk::view::SignalWriteExt;

    let (taps, long_presses) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    let with_long_press = Rc::new(Cell::new(false));
    let signals = Rc::new(Cell::new(None));
    let probe = {
        let (taps, long_presses) = (Rc::clone(&taps), Rc::clone(&long_presses));
        let (with_long_press, signals) = (Rc::clone(&with_long_press), Rc::clone(&signals));
        common::SignalProbe::new(move |probe_signals| {
            signals.set(Some(probe_signals));
            let tapped = Rc::clone(&taps);
            let button = CupertinoButton::new(Text::new("Tap"))
                .on_pressed(move |_ctx| tapped.set(tapped.get() + 1));
            if with_long_press.get() {
                let held = Rc::clone(&long_presses);
                button.on_long_press(move |_ctx| held.set(held.get() + 1))
            } else {
                button
            }
        })
    };
    let mut t = Tester::mount_in(probe.view(), button_window());
    let rebuild_with = |t: &mut Tester, long_press: bool| {
        with_long_press.set(long_press);
        let count = signals.get().expect("the probe built").count;
        probe
            .write(|ctx| count.update(ctx, |n| *n += 1))
            .expect("the probe's signal takes a write");
        t.pump();
    };

    rebuild_with(&mut t, true);
    press_held(&mut t, Duration::from_millis(700));
    assert_eq!((taps.get(), long_presses.get()), (0, 1), "long press added");

    rebuild_with(&mut t, false);
    press_held(&mut t, Duration::from_millis(700));
    assert_eq!(
        (taps.get(), long_presses.get()),
        (1, 1),
        "long press removed"
    );
    press_held(&mut t, Duration::ZERO);
    assert_eq!((taps.get(), long_presses.get()), (2, 1), "a quick press");
    t.finish();
}

/// Tab focuses an enabled button and Enter presses it, as the activation
/// intent of Flutter's `FocusableActionDetector` does; a disabled button
/// takes no focus, so Tab leaves it unfocused.
#[test]
fn the_activation_key_presses_a_focused_button_and_a_disabled_one_takes_no_focus() {
    use std::cell::Cell;
    use std::rc::Rc;

    let presses = Rc::new(Cell::new(0));
    let counted = Rc::clone(&presses);
    let mut t = Tester::mount(
        CupertinoButton::new(Text::new("Tap")).on_pressed(move |_ctx| {
            counted.set(counted.get() + 1);
        }),
    );
    t.press_keys(&["Tab"]);
    t.expect(&find::button("Tap"), matcher::focused());
    assert_eq!(presses.get(), 0, "focusing presses nothing");
    t.press_keys(&["Enter"]);
    assert_eq!(presses.get(), 1, "Enter presses the focused button");
    t.finish();

    let mut t = Tester::mount(CupertinoButton::new(Text::new("Tap")));
    t.press_keys(&["Tab"]);
    let disabled = t.read(&find::button("Tap"));
    assert!(
        !disabled.focusable && !disabled.focused,
        "a disabled button takes no focus: {disabled:?}"
    );
    t.finish();
}

/// The press fade follows a held contact: it rests at the pressed opacity while the pointer is
/// down, past the fade-out time, and returns to full opacity after the release, which calls the
/// handler once. A press that moves past the slop, or that the platform cancels, fades back
/// without calling it. Each contact is held across steps through the window's driver lease: a
/// sequence put together by hand leaves it down, and a later one with the same pointer lifts,
/// moves or cancels it.
#[test]
fn the_press_fade_follows_the_held_contact_and_a_cancelled_press_restores_it() {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    use flui_protocol::geometry::LogicalPoint;

    let taps = Rc::new(Cell::new(0));
    let counted = Rc::clone(&taps);
    let mut t = Tester::mount_in(
        Constrain::loose(Size::new(100.0, 60.0)).child(
            CupertinoButton::new(Text::new("Tap"))
                .on_pressed(move |_| counted.set(counted.get() + 1)),
        ),
        TestWindow::default(),
    );
    let finger = HeldPointer::touch();
    let at = t.rect(&find::role(Role::Button)).center();
    let settle = |t: &mut Tester| {
        for _ in 0..3 {
            t.pump_for(Duration::from_millis(200));
        }
    };
    let assert_held = |t: &mut Tester, case: &str| {
        let alpha = fade_opacity(t);
        assert!(
            (alpha - 0.4).abs() < 1e-6,
            "{case}: a held press rests at the pressed opacity, at {alpha}"
        );
        assert_eq!(
            opacity_layers(t),
            1,
            "{case}: a held press composites its fade"
        );
    };
    let assert_released = |t: &mut Tester, case: &str| {
        let alpha = fade_opacity(t);
        assert!(
            (alpha - 1.0).abs() < 1e-9,
            "{case}: the button returns to full opacity, at {alpha}"
        );
        assert_eq!(opacity_layers(t), 0, "{case}");
    };

    finger.press(&mut t, at);
    settle(&mut t);
    assert_held(&mut t, "held");
    assert_eq!(taps.get(), 0, "a held press has not tapped yet");
    finger.release(&mut t);
    settle(&mut t);
    assert_released(&mut t, "released");
    assert_eq!(taps.get(), 1, "the release taps once");

    finger.press(&mut t, at);
    settle(&mut t);
    assert_held(&mut t, "before moving out");
    finger.move_to(&mut t, LogicalPoint::new(at.x, 300.0));
    settle(&mut t);
    assert_released(&mut t, "moved out");
    finger.release(&mut t);
    settle(&mut t);
    assert_eq!(taps.get(), 1, "a press moved past the slop does not tap");

    finger.press(&mut t, at);
    settle(&mut t);
    assert_held(&mut t, "before the cancel");
    finger.cancel(&mut t);
    settle(&mut t);
    assert_released(&mut t, "cancelled");
    assert_eq!(taps.get(), 1, "a cancelled press does not tap");
    t.finish();
}

/// An activation with no contact behind it, here a screen reader's click,
/// calls the handler once and changes no fade, as Flutter's `_handleTap`
/// does: the path the activation key takes too. No ticker runs, so the
/// button asks for no frames.
#[test]
fn a_contactless_activation_runs_the_handler_without_a_fade() {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    let taps = Rc::new(Cell::new(0));
    let counted = Rc::clone(&taps);
    let mut t = Tester::mount_in(
        CupertinoButton::new(Text::new("Tap")).on_pressed(move |_| counted.set(counted.get() + 1)),
        button_window(),
    );
    t.semantics_action(&find::button("Tap"), ActionName::Invoke);
    assert_eq!(taps.get(), 1, "the click calls the handler once");
    assert!(
        !t.freeze_at(Duration::ZERO).ticking(),
        "no fade runs, so no frames are requested"
    );
    t.pump();
    t.pump_for(Duration::from_millis(60));
    let alpha = fade_opacity(&mut t);
    assert!(
        (alpha - 1.0).abs() < 1e-9,
        "a contactless activation leaves full opacity, at {alpha}"
    );
    assert_eq!(opacity_layers(&mut t), 0, "and composites no fade");
    assert!(!t.freeze_at(Duration::ZERO).ticking());
    assert_eq!(taps.get(), 1);
    t.finish();
}

/// A plain button paints its dynamic colour with the alpha of the variant
/// the theme's brightness resolves: `SEPARATOR` is alpha 73 light and 153
/// dark.
#[test]
fn a_plain_button_paints_its_resolved_colour_with_its_own_alpha() {
    use flui_cupertino::{CupertinoTheme, CupertinoThemeData};
    use flui_sdk::painting::DrawOp;
    use flui_sdk::platform::Brightness;

    for (brightness, alpha) in [(Brightness::Light, 73), (Brightness::Dark, 153)] {
        let mut theme = CupertinoThemeData::default();
        theme.brightness = Some(brightness);
        let mut t = Tester::mount_unobserved(
            CupertinoTheme::new(
                theme,
                CupertinoButton::new(SizedBox::new(40.0, 20.0))
                    .color(CupertinoColors::SEPARATOR)
                    .on_pressed(|_ctx| {}),
            ),
            button_window(),
        );
        let fills: Vec<u8> = t
            .frame()
            .draw_list()
            .iter()
            .filter_map(|command| match &command.op {
                DrawOp::RRect { paint, .. } => Some(paint.color.to_rgba8()[3]),
                _ => None,
            })
            .collect::<Vec<u8>>();
        assert_eq!(fills, [alpha], "{brightness:?}: the fill's alpha");
        t.finish();
    }
}

/// The ring of a focused button runs along the rounded fill, not along its box.
///
/// Red-check:
/// ```diff
/// src/button.rs
/// -            .focus_ring(SurfaceOutline::Rounded(corners))
/// +            .focus_ring(SurfaceOutline::RECTANGLE)
/// ```
#[test]
fn the_focus_ring_follows_the_corners_of_the_fill() {
    let button = CupertinoButton::filled(Text::new("Tap")).on_pressed(|_ctx| {});
    let mut t = Tester::mount_in(button, button_window());
    t.press_keys(&["Tab"]);
    let ops = t.frame().draw_list();
    let fill = ops
        .iter()
        .find_map(|command| match &command.op {
            DrawOp::RRect { rrect, .. } => Some(*command.payload(*rrect)),
            _ => None,
        })
        .expect("the fill has corners");
    let ring = ops
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::DRRect { rrects, .. } => Some(command.payload(*rrects).outer),
            _ => None,
        })
        .next_back()
        .expect("the button draws its ring");
    assert_eq!(ring, fill);
    t.finish();
}

/// The title of a disabled button is the tertiary label's grey on a filled button too, whose
/// contrasting colour would not be read on the disabled fill.
///
/// Red-check:
/// ```diff
/// src/button.rs
/// -        (ButtonFillStyle::Filled, true) => theme.primary_contrasting_color,
/// +        (ButtonFillStyle::Filled, _) => theme.primary_contrasting_color,
/// ```
#[test]
fn the_title_of_a_disabled_button_is_grey_in_every_style() {
    let styles = [
        CupertinoButton::new(Text::new("Tap")),
        CupertinoButton::tinted(Text::new("Tap")),
        CupertinoButton::filled(Text::new("Tap")),
    ];
    for button in styles {
        let mut t = Tester::mount_in(button, button_window());
        let ops = t.frame().draw_list();
        let ink = ops
            .iter()
            .find_map(|command| match &command.op {
                DrawOp::Paragraph {
                    paragraph, fill, ..
                } => paragraph
                    .runs()
                    .next()
                    .and_then(|run| run.fill().unwrap_or(fill).color()),
                _ => None,
            })
            .expect("the title is drawn");
        assert_eq!(ink, CupertinoColors::TERTIARY_LABEL.color);
        t.finish();
    }
}
