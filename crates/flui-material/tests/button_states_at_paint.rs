//! A button's state colours are read at paint (ADR-0423): a hover or a press
//! that moves only its painted fields repaints the surface with the new
//! values and builds nothing beyond the inner well's attach and detach of its
//! painter; a state that moves a field the build reads rebuilds; a resolver
//! that panics reaches the button's error view.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use flui_material::{
    AnimatedIcons, ButtonStyle, ElevatedButton, IconButton, InkWell, Theme, ThemeData,
};
use flui_objects::{RenderErrorBox, RenderIcon, RenderPadding, RenderPhysicalModel};
use flui_protocol::geometry::LogicalPoint;
use flui_rendering::layout::Mounted;
use flui_sdk::animation::ConstantAnimation;
use flui_sdk::geometry::EdgeInsets;
use flui_sdk::painting::DrawOp;
use flui_sdk::painting::styling::Color;
use flui_sdk::painting::typography::{TextSpan, TextStyle};
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    AnimatedIcon, Icon, IconData, IconTheme, IconThemeData, Row, SizedBox, Text, WidgetState,
    WidgetStateProperty, WidgetStates, WidgetStatesController,
};
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec, find};

const IDLE: Color = Color::rgb(250, 250, 250);
const HOVERED: Color = Color::rgb(0, 0, 200);
const PRESSED: Color = Color::rgb(200, 0, 0);

/// The window a button fills: 120 by 48.
fn window() -> TestWindow {
    TestWindow::new(WindowSpec::new(120, 48))
}

/// Inside the button.
const ON: LogicalPoint = LogicalPoint::new(60.0, 24.0);

/// The colour for `states`: pressed over hovered over idle.
fn by_state(states: &WidgetStates) -> Color {
    if states.contains_state(WidgetState::Pressed) {
        PRESSED
    } else if states.contains_state(WidgetState::Hovered) {
        HOVERED
    } else {
        IDLE
    }
}

/// A style whose background, elevation and shadow color follow the states; its overlay
/// is the theme's, which the well paints through its painter.
fn colour_style() -> ButtonStyle {
    ButtonStyle {
        background_color: Some(WidgetStateProperty::resolve_with(
            |states: &WidgetStates| Some(by_state(states)),
        )),
        elevation: Some(WidgetStateProperty::resolve_with(
            |states: &WidgetStates| {
                Some(if states.contains_state(WidgetState::Pressed) {
                    1.0
                } else if states.contains_state(WidgetState::Hovered) {
                    3.0
                } else {
                    2.0
                })
            },
        )),
        shadow_color: Some(WidgetStateProperty::resolve_with(
            |states: &WidgetStates| Some(by_state(states)),
        )),
        ..ButtonStyle::default()
    }
}

fn mount(style: ButtonStyle) -> Tester {
    Tester::mount_in(
        Theme::new(
            ThemeData::light(),
            ElevatedButton::new(Text::new("Save"))
                .on_pressed(|_ctx| {})
                .style(style),
        ),
        window(),
    )
}

/// The surface's fill and elevation as the render object reads them now.
fn surface(t: &mut Tester) -> (Color, f64) {
    let mut frame = t.frame();
    let color = frame
        .read::<Mounted<RenderPhysicalModel>, Color>(&find::root(), |surface| {
            surface.configuration().color()
        })
        .expect("the button composes one Material surface");
    let elevation = frame
        .read::<Mounted<RenderPhysicalModel>, f64>(&find::root(), |surface| {
            surface.configuration().elevation()
        })
        .expect("the button composes one Material surface");
    (color, elevation)
}

/// Whether the last presented scene fills a rounded surface with `color` and casts, in `color` too, a
/// shadow at `elevation`.
fn painted(t: &mut Tester, color: Color, elevation: f64) -> bool {
    let commands = t.frame().draw_list();
    commands.count(|op| matches!(op, DrawOp::RRect { paint, .. } if paint.color == color)) > 0
        && commands.count(|op| matches!(op, DrawOp::Shadow { elevation: e, color: c, .. } if *e == elevation && *c == color))
            > 0
}

/// The builds `step` ran, over every frame it played.
pub fn builds(t: &mut Tester, step: impl FnOnce(&mut Tester)) -> usize {
    t.measure(step)
        .report()
        .expect("the window is open")
        .build
        .builds_run
}

/// The builds a bare well runs when a hover first attaches its painter, and
/// when it comes to rest after the pointer left and lets the painter go.
pub fn well_painter_builds() -> (usize, usize) {
    let mut t = Tester::mount_in(
        Theme::new(
            ThemeData::light(),
            InkWell::new()
                .on_tap(|_ctx| {})
                .states_controller(WidgetStatesController::default())
                .child(SizedBox::new(120.0, 48.0).child(Text::new("Save"))),
        ),
        window(),
    );
    let mouse = HeldPointer::mouse();
    let attach = builds(&mut t, |t| mouse.move_to(t, ON));
    let detach = builds(&mut t, |t| {
        mouse.move_to(t, LogicalPoint::new(500.0, 500.0));
        t.pump_for(Duration::from_secs(2));
    });
    t.finish();
    (attach, detach)
}

/// Hovering a button attaches the well's painter and builds nothing else;
/// pressing, releasing and leaving it repaint the surface with the state's
/// colours and build nothing; coming to rest builds what a bare well's
/// detach builds.
///
/// Red-check: rebuild the button from its controller's listener on every
/// state change, and the press, the release and the leave each build.
/// ```diff
/// src/button_style_button.rs
/// -        built_style.differs(build)
/// +        true || built_style.differs(build)
/// ```
#[test]
fn hovering_and_pressing_a_button_repaints_without_building() {
    let (attach, detach) = well_painter_builds();
    assert!(attach >= 1, "a well's first hover attaches its painter");

    let mut t = mount(colour_style());
    assert_eq!(surface(&mut t), (IDLE, 2.0));
    let mouse = HeldPointer::mouse();

    let hovered = builds(&mut t, |t| mouse.move_to(t, ON));
    assert_eq!(surface(&mut t), (HOVERED, 3.0));
    assert_eq!(
        hovered, attach,
        "a hover builds what a well's attach builds, and nothing of the button"
    );
    assert!(
        painted(&mut t, HOVERED, 3.0),
        "the hover repainted the surface"
    );

    let pressed = builds(&mut t, |t| mouse.press(t, ON));
    assert_eq!(surface(&mut t), (PRESSED, 1.0));
    assert!(
        painted(&mut t, PRESSED, 1.0),
        "the press repainted the surface"
    );

    let released = builds(&mut t, |t| {
        mouse.release(t);
        // The well holds `Pressed` a short while after a quick release.
        t.pump_for(Duration::from_millis(150));
    });
    assert_eq!(surface(&mut t), (HOVERED, 3.0));
    assert!(painted(&mut t, HOVERED, 3.0));

    let left = builds(&mut t, |t| {
        mouse.move_to(t, LogicalPoint::new(500.0, 500.0));
    });
    assert_eq!(surface(&mut t), (IDLE, 2.0));
    assert!(painted(&mut t, IDLE, 2.0));
    assert_eq!(
        [("press", pressed), ("release", released), ("leave", left)],
        [("press", 0), ("release", 0), ("leave", 0)],
        "a state change under an attached painter repaints without a build"
    );

    // The press ripple and the state layer come to rest, and the well
    // detaches its painter; the button builds nothing.
    let at_rest = builds(&mut t, |t| t.pump_for(Duration::from_secs(2)));
    assert_eq!(
        at_rest, detach,
        "coming to rest builds what a well's detach builds, and nothing of the button"
    );
    t.finish();
}

/// A foreground that varies by state repaints the label and an icon in it and
/// builds nothing, on a text button and on an icon button alike; an icon size and an opacity
/// set above the button reaches the icon, for which the button names none.
///
/// Red-check: the label takes the foreground of the last build.
/// ```diff
/// src/button_style_button.rs
/// -            label = label.live_color(foreground.clone());
/// +            label = label.live_color(PaintValue::Fixed(foreground.get()));
/// ```
///
/// Red-check: the button's icon theme hides the enclosing one's fields.
/// ```diff
/// src/button_style_button.rs
/// -        let mut icons = IconTheme::maybe_of(ctx)
/// -            .unwrap_or_default()
/// -            .merge(&view.icons);
/// +        let _ = ctx;
/// +        let mut icons = view.icons.clone();
/// ```
#[test]
fn a_foreground_that_varies_by_state_repaints_the_label_and_the_icon() {
    let style = || ButtonStyle {
        foreground_color: Some(WidgetStateProperty::resolve_with(
            |states: &WidgetStates| Some(by_state(states)),
        )),
        ..ButtonStyle::default()
    };
    let icon = || Icon::new(IconData::new(0x41)).semantic_label("Star");
    let sized = |button: BoxedView| {
        Theme::new(
            ThemeData::light(),
            IconTheme::new(IconThemeData::default().size(18.0).opacity(0.5), button),
        )
    };
    let label = || Row::new(vec![icon().boxed(), Text::new("Save").boxed()]);
    let text_button = ElevatedButton::new(label()).on_pressed(|_ctx| {});
    let icon_button = IconButton::new(icon()).on_pressed(|_ctx| {});
    let (attach, _) = well_painter_builds();
    let glyphs = |t: &mut Tester| {
        let commands = t.frame().draw_list();
        let mut colors = Vec::new();
        for command in &commands {
            if let DrawOp::Paragraph { fill, .. } = &command.op {
                colors.extend(fill.color());
            }
        }
        colors
    };
    for (view, has_text, side) in [
        (text_button.style(style()).boxed(), true, 18.0),
        (icon_button.style(style()).boxed(), false, 24.0),
    ] {
        // The icon comes first and takes half of the colour, the text the whole of it.
        let drawn = |color: Color| {
            let icon = std::iter::once(color.with_opacity(0.5));
            icon.chain(has_text.then_some(color)).collect::<Vec<_>>()
        };
        let mut t = Tester::mount_in(sized(view), window());
        assert_eq!(glyphs(&mut t), drawn(IDLE));
        let shown = t.frame().only::<RenderIcon>().expect("one icon").rect();
        assert_eq!(shown.expect("it is laid out").width(), side);

        let mouse = HeldPointer::mouse();
        let hovered = builds(&mut t, |t| mouse.move_to(t, ON));
        assert_eq!(glyphs(&mut t), drawn(HOVERED));
        assert_eq!(hovered, attach, "a hover builds what a well's does");
        let pressed = builds(&mut t, |t| mouse.press(t, ON));
        assert_eq!(glyphs(&mut t), drawn(PRESSED));
        assert_eq!(pressed, 0, "a press builds nothing");
        t.finish();
    }
}

/// Of a label's text and its icons, what names no colour follows the
/// foreground, an icon of paths too, and a span that names one keeps it,
/// though it be the very foreground of the button at rest.
#[test]
fn what_names_its_colour_in_a_label_keeps_it() {
    let foreground =
        WidgetStateProperty::resolve_with(|states: &WidgetStates| Some(by_state(states)));
    let style = ButtonStyle {
        foreground_color: Some(foreground),
        ..ButtonStyle::default()
    };
    let named = TextSpan::styled("b", TextStyle::new().with_color(IDLE));
    let label = Row::new(vec![
        Text::rich(TextSpan::new("a ").with_child(named)).boxed(),
        AnimatedIcon::new(AnimatedIcons::MENU_CLOSE, ConstantAnimation::new(0.0))
            .size(12.0)
            .boxed(),
    ]);
    let button = ElevatedButton::new(label)
        .on_pressed(|_ctx| {})
        .style(style);
    let mut t = Tester::mount_in(Theme::new(ThemeData::light(), button), window());
    let inks = |t: &mut Tester| {
        let commands = t.frame().draw_list();
        let (mut texts, mut icons) = (Vec::new(), Vec::new());
        for command in &commands {
            match &command.op {
                DrawOp::Paragraph {
                    paragraph, fill, ..
                } => texts.extend(
                    paragraph
                        .runs()
                        .map(|run| run.fill().unwrap_or(fill).color().expect("one colour")),
                ),
                DrawOp::Path { paint, .. } => icons.push(paint.color),
                _ => {}
            }
        }
        icons.dedup();
        (texts, icons)
    };
    assert_eq!(inks(&mut t), (vec![IDLE, IDLE], vec![IDLE]));
    let mouse = HeldPointer::mouse();
    mouse.move_to(&mut t, ON);
    assert_eq!(inks(&mut t), (vec![HOVERED, IDLE], vec![HOVERED]));
    mouse.press(&mut t, ON);
    assert_eq!(inks(&mut t), (vec![PRESSED, IDLE], vec![PRESSED]));
    t.finish();
}

/// A state that moves a field the build reads, the padding here, rebuilds
/// the button, and the new padding is laid out; the colour-only states
/// around it build nothing.
#[test]
fn a_state_that_changes_the_padding_rebuilds_the_button() {
    let narrow = EdgeInsets::all(4.0);
    let wide = EdgeInsets::all(12.0);
    let mut t = mount(ButtonStyle {
        padding: Some(WidgetStateProperty::resolve_with(
            move |states: &WidgetStates| {
                Some(if states.contains_state(WidgetState::Pressed) {
                    wide
                } else {
                    narrow
                })
            },
        )),
        ..colour_style()
    });
    let padding = |t: &mut Tester| {
        t.frame()
            .read::<Mounted<RenderPadding>, EdgeInsets>(&find::root(), |node| {
                node.configuration().padding()
            })
            .expect("the button pads its label once")
    };
    assert_eq!(padding(&mut t), narrow);
    let mouse = HeldPointer::mouse();
    mouse.move_to(&mut t, ON);

    let pressed = builds(&mut t, |t| mouse.press(t, ON));
    assert!(pressed >= 1, "a state that moves the padding rebuilds");
    assert_eq!(padding(&mut t), wide);
    assert_eq!(surface(&mut t), (PRESSED, 1.0));

    let released = builds(&mut t, |t| {
        mouse.release(t);
        // The well holds `Pressed` a short while after a quick release.
        t.pump_for(Duration::from_millis(150));
    });
    assert!(released >= 1, "and rebuilds when it moves back");
    assert_eq!(padding(&mut t), narrow);
    t.finish();
}

/// A background resolver that panics on `Hovered`: the controller's
/// listener contains the panic, so the hover itself raises nothing, and the
/// rebuild it schedules raises the panic in the button's build, where the
/// build boundary contains it and puts the error view in the button's
/// place. The resolver refuses twice, the listener's resolve and the
/// build's, then answers: the button builds again and paints its hover.
///
/// A resolver that refuses `Hovered` every time flips the button between its
/// error view and itself each frame while the pointer rests on it: the error
/// view drops the well that holds `Hovered`, and the rebuilt well is hovered
/// again, as it would for a button that rebuilt on every state change.
///
/// Red-check: let the listener resolve uncontained, and the hover step
/// raises the resolver's panic; let it skip the rebuild on a panic, and no
/// build raises it.
/// ```diff
/// src/state_source.rs
/// -        let Some((resolved_style, settled)) = failure.contain(|| self.resolve_current(controller))
/// -        else {
/// -            if let Some(payload) = failure.into_payload() {
/// -                discard_payload(payload);
/// -            }
/// -            rebuild();
/// -            return ListenerOutcome::Resolved;
/// -        };
/// +        let (resolved_style, settled) = self.resolve_current(controller);
/// ```
/// ```diff
/// src/state_source.rs
///                  discard_payload(payload);
///              }
/// -            rebuild();
/// ```
#[test]
fn a_resolver_that_panics_on_hover_reaches_the_error_view() {
    const REFUSAL: &str = "the background resolver refuses Hovered";
    let refusals = Rc::new(Cell::new(2_u32));
    let style = ButtonStyle {
        background_color: Some(WidgetStateProperty::resolve_with({
            let refusals = Rc::clone(&refusals);
            move |states: &WidgetStates| {
                if states.contains_state(WidgetState::Hovered) && refusals.get() > 0 {
                    refusals.set(refusals.get() - 1);
                    panic!("{REFUSAL}");
                }
                Some(by_state(states))
            }
        })),
        ..colour_style()
    };
    let mut t = mount(style);
    let mouse = HeldPointer::mouse();

    let ((), log) = flui_testing::log_capture::capture(|| mouse.move_to(&mut t, ON));
    assert_eq!(
        refusals.get(),
        0,
        "the listener and the build both resolved"
    );
    let log = log.to_string();
    assert_eq!(
        log.lines()
            .filter(|line| line.contains("lifecycle hook panicked; contained")
                && line.contains(REFUSAL))
            .count(),
        1,
        "the build raised the resolver's panic once and its boundary contained it: {log}"
    );
    assert_eq!(
        t.frame().render_all::<RenderErrorBox>().len(),
        0,
        "no error view stays"
    );
    assert_eq!(surface(&mut t), (HOVERED, 3.0));
    t.finish();
}

/// A style or a theme that changes with no change of the states repaints
/// the surface with the new colours: the build commits the new resolution
/// to the source, which notifies the surface, since its setters see the
/// same source and mark nothing.
///
/// Red-check: store the record in the build's commit without notifying,
/// and the presented scene keeps the old fill.
/// ```diff
/// src/state_source.rs
///              let (resolved_style, settled) = self.resolve_current(controller);
/// -            self.commit(resolved_style.painted, &mut failure);
/// +            let _ = self.replace_record(resolved_style.painted);
/// ```
#[test]
fn a_style_or_theme_change_with_no_state_change_repaints() {
    let styled = |background: Color| ButtonStyle {
        background_color: Some(WidgetStateProperty::all(Some(background))),
        elevation: Some(WidgetStateProperty::all(Some(2.0))),
        shadow_color: Some(WidgetStateProperty::all(Some(background))),
        ..ButtonStyle::default()
    };
    let (first, second) = (Color::rgb(10, 20, 30), Color::rgb(40, 50, 60));
    let mut t = mount(styled(first));
    assert!(painted(&mut t, first, 2.0), "the first style's fill");

    t.replace_root(Theme::new(
        ThemeData::light(),
        ElevatedButton::new(Text::new("Save"))
            .on_pressed(|_ctx| {})
            .style(styled(second)),
    ));
    t.pump();
    assert!(
        painted(&mut t, second, 2.0),
        "a style change with no state change repaints the surface"
    );

    // The theme's default fill: the button sets no background of its own.
    let themed = |surface: Color| {
        let mut theme = ThemeData::light();
        theme.color_scheme.surface_container_low = surface;
        Theme::new(
            theme,
            ElevatedButton::new(Text::new("Save")).on_pressed(|_ctx| {}),
        )
    };
    t.replace_root(themed(first));
    t.pump();
    assert!(
        t.frame()
            .draw_list()
            .count(|op| matches!(op, DrawOp::RRect { paint, .. } if paint.color == first))
            > 0,
        "the first theme's default fill"
    );
    t.replace_root(themed(second));
    t.pump();
    assert!(
        t.frame()
            .draw_list()
            .count(|op| matches!(op, DrawOp::RRect { paint, .. } if paint.color == second))
            > 0,
        "a theme change with no state change repaints the surface"
    );
    t.finish();
}

/// A button removed while it holds a state runs none of its style's
/// resolvers as it goes, whatever holds the state: the well's hold of
/// `Pressed` after a tap, a pointer still down on it, or the focus. The
/// node's teardown (a cancelled contact clearing `Pressed`, the last clear of
/// what it wrote, `Focused` included) reaches the button's listener as its
/// teardown, not as a state change, and the well's release of its hold after
/// it changes nothing. The focus host lets go of its node's listener before it
/// detaches the node, so the focus edge writes nothing as it goes.
///
/// Red-check: cancel the recognizers outside `while_disposing`, and the
/// removal with the pointer down resolves the style.
/// ```diff
/// /crates/flui-widgets/src/interaction/node.rs
/// -            Some(states) => states.while_disposing(|| self.dispose_hosts(&mut failure)),
/// +            Some(states) => {
/// +                failure.contain(|| self.recognizers.dispose());
/// +                states.while_disposing(|| self.dispose_hosts(&mut failure));
/// +            }
/// ```
#[test]
fn a_button_removed_while_pressed_resolves_nothing_as_it_goes() {
    struct Removal {
        name: &'static str,
        /// Brings the button to the state it is removed in.
        hold: fn(&mut Tester, &HeldPointer),
        /// What the controller holds at removal.
        held: WidgetState,
    }
    let removals = [
        Removal {
            name: "the well holds the press after a tap",
            hold: |t, mouse| {
                mouse.move_to(t, ON);
                mouse.press(t, ON);
                // The tap fires on the release, and the well holds `Pressed` a
                // short while after it.
                mouse.release(t);
            },
            held: WidgetState::Pressed,
        },
        Removal {
            name: "the pointer is still down",
            hold: |t, mouse| {
                mouse.move_to(t, ON);
                mouse.press(t, ON);
            },
            held: WidgetState::Pressed,
        },
        Removal {
            name: "the button holds the focus",
            hold: |t, _mouse| t.press_keys(&["Tab"]),
            held: WidgetState::Focused,
        },
    ];
    for removal in removals {
        let resolves = Rc::new(Cell::new(0_u32));
        let seen = Rc::new(Cell::new(WidgetStates::NONE));
        let style = ButtonStyle {
            background_color: Some(WidgetStateProperty::resolve_with({
                let (resolves, seen) = (Rc::clone(&resolves), Rc::clone(&seen));
                move |states: &WidgetStates| {
                    resolves.set(resolves.get() + 1);
                    seen.set(*states);
                    Some(by_state(states))
                }
            })),
            ..colour_style()
        };
        let mut t = mount(style);
        let mouse = HeldPointer::mouse();
        (removal.hold)(&mut t, &mouse);
        assert!(
            seen.get().contains_state(removal.held),
            "{}: the style resolved the held state",
            removal.name
        );

        resolves.set(0);
        t.replace_root(SizedBox::new(120.0, 48.0));
        t.pump();
        assert_eq!(
            resolves.get(),
            0,
            "{}: removing the button ran none of its resolvers",
            removal.name
        );
        t.finish();
    }
}
