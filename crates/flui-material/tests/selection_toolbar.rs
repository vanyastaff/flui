//! The toolbar a `MaterialApp` shows over a touch selection: a card with a
//! round end at each side, 44 px tall, white with black labels over the
//! light baseline, `0xFF424242` with white labels over the dark one, and the
//! theme's surface and on-surface once a theme sets its own.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use flui_material::{MaterialApp, ThemeData};
use flui_objects::{RenderParagraph, RenderPhysicalModel};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::wire::Role;
use flui_rendering::layout::Mounted;
use flui_sdk::foundation::TextDirection;
use flui_sdk::geometry::{Radius, Rect};
use flui_sdk::painting::DrawOp;
use flui_sdk::painting::styling::{BorderRadius, Color};
use flui_sdk::platform::TargetPlatform;
use flui_sdk::rendering::objects::SurfaceOutline;
use flui_sdk::view::ViewExt;
use flui_sdk::widgets::{
    Actions, CallbackAction, Center, Directionality, GestureCommand, Intent, SelectionArea, Text,
};
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec, find};

/// What the toolbar drew: its card and the colours of its labels.
#[derive(Debug)]
struct Drawn {
    card: Vec<(Rect, SurfaceOutline, f64, Color)>,
    labels: Vec<Color>,
    /// Each button's padding beside its label, start and end, left first.
    paddings: Vec<(f64, f64)>,
}

/// Waits out the frames a gesture's answer takes to show.
fn settle(t: &mut Tester) {
    for _ in 0..4 {
        t.pump_for(Duration::from_millis(16));
    }
}

/// Long presses the middle of the one paragraph the app shows.
fn long_press_middle(t: &mut Tester) {
    let paragraph = t
        .frame()
        .only::<RenderParagraph>()
        .expect("the app shows one paragraph")
        .rect()
        .expect("the paragraph is laid out");
    let middle = LogicalPoint::new(paragraph.center().x, paragraph.center().y);
    t.perform(
        &Gesture::new()
            .pointer(
                Pointer::touch(middle)
                    .down()
                    .hold(Duration::from_millis(800))
                    .up(),
            )
            .build(),
    );
    settle(t);
}

/// The toolbar a long press on a word shows on `platform` under `theme`, in an
/// app laid out in `direction`.
fn toolbar_under(theme: ThemeData, direction: TextDirection, platform: TargetPlatform) -> Drawn {
    let mut t = Tester::mount_in(
        MaterialApp::new(Center::new().child(SelectionArea::new(Text::new("alpha beta gamma"))))
            .theme(theme)
            .builder(move |_ctx, child| {
                Directionality::new(
                    direction,
                    child.expect("the app has a home, so its builder wraps the navigator"),
                )
                .boxed()
            }),
        // The labels of the plain toolbar take the app's 48 px W900 warning style:
        // 600 px holds both commands without an overflow button.
        TestWindow::new(WindowSpec::new(600, 300).platform(platform)),
    );
    long_press_middle(&mut t);
    let commands = t
        .frame()
        .draw_commands(&find::role(Role::Toolbar))
        .expect("a long press shows the toolbar");
    let card = t
        .frame()
        .read_all::<Mounted<RenderPhysicalModel>, (Color, f64, SurfaceOutline)>(|surface| {
            let surface = surface.configuration();
            (surface.color(), surface.elevation(), surface.outline())
        })
        .into_iter()
        .map(|(geometry, (color, elevation, outline))| {
            (
                geometry.rect().expect("the card is laid out"),
                outline,
                elevation,
                color,
            )
        })
        .collect::<Vec<(Rect, SurfaceOutline, f64, Color)>>();
    let labels = commands
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::Paragraph { fill, .. } => fill.color(),
            _ => None,
        })
        .collect::<Vec<Color>>();
    // Each label where the toolbar drew it, in the window, beside the bounds
    // its button reports to assistive technology.
    let drawn_labels = commands.iter().filter_map(|command| match &command.op {
        DrawOp::Paragraph {
            paragraph, offset, ..
        } => {
            let (left, _) = command.transform.transform_point(offset.dx, offset.dy);
            Some((
                paragraph.text().to_owned(),
                left,
                left + paragraph.size().width,
            ))
        }
        _ => None,
    });
    let mut paddings: Vec<(f64, f64, f64)> = drawn_labels
        .map(|(text, left, right)| {
            let button = t.rect(&find::button(text));
            (button.x, left - button.x, button.x + button.width - right)
        })
        .collect();
    paddings.sort_by(|a, b| a.0.total_cmp(&b.0));
    let paddings = paddings
        .into_iter()
        .map(|(_, start, end)| (start, end))
        .collect::<Vec<(f64, f64)>>();
    t.finish();
    Drawn {
        card,
        labels,
        paddings,
    }
}

pub fn the_toolbar_is_a_card_in_the_android_menu_colours() {
    let round_ends = SurfaceOutline::Rounded(BorderRadius::all(Radius::circular(22.0)));
    fn own_surface() -> ThemeData {
        let mut theme = ThemeData::light();
        theme.color_scheme.surface = Color::rgb(250, 240, 230);
        theme
    }
    fn own_on_surface() -> ThemeData {
        let mut theme = ThemeData::light();
        theme.color_scheme.on_surface = Color::rgb(20, 30, 40);
        theme
    }
    for (name, theme, direction, card, label) in [
        (
            "light",
            ThemeData::light as fn() -> ThemeData,
            TextDirection::Ltr,
            Color::WHITE,
            Color::BLACK,
        ),
        (
            "right to left",
            ThemeData::light as fn() -> ThemeData,
            TextDirection::Rtl,
            Color::WHITE,
            Color::BLACK,
        ),
        (
            "dark",
            ThemeData::dark,
            TextDirection::Ltr,
            Color::rgb(0x42, 0x42, 0x42),
            Color::WHITE,
        ),
        (
            "a theme's own surface",
            own_surface,
            TextDirection::Ltr,
            Color::rgb(250, 240, 230),
            Color::BLACK,
        ),
        (
            "a theme's own on-surface",
            own_on_surface,
            TextDirection::Ltr,
            Color::WHITE,
            Color::rgb(20, 30, 40),
        ),
    ] {
        let drawn = toolbar_under(theme(), direction, TargetPlatform::Android);
        let cards: Vec<&(Rect, SurfaceOutline, f64, Color)> = drawn
            .card
            .iter()
            .filter(|(_, _, _, color)| *color == card)
            .collect();
        let [(rect, outline, elevation, _)] = cards.as_slice() else {
            panic!("{name}: the toolbar draws one card in {card:?}, saw {drawn:?}");
        };
        assert!(
            (rect.height() - 44.0).abs() < 0.1 && *outline == round_ends && *elevation == 1.0,
            "{name}: the card is 44 px tall with round ends, raised one level: {rect:?} \
             outline {outline:?} elevation {elevation}"
        );
        assert!(
            !drawn.labels.is_empty() && drawn.labels.iter().all(|color| *color == label),
            "{name}: every label is {label:?}: {:?}",
            drawn.labels
        );
        let [first, .., last] = drawn.paddings.as_slice() else {
            panic!("{name}: the toolbar offers two commands or more, saw {drawn:?}");
        };
        let near =
            |a: &(f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 0.1 && (a.1 - b.1).abs() < 0.1;
        assert!(
            near(first, (14.5, 9.5)) && near(last, (9.5, 14.5)),
            "{name}: buttons pad 14.5 px toward the ends and 9.5 px between: {:?}",
            drawn.paddings
        );
    }
    // Flutter shows the card on Android alone; elsewhere the plain toolbar
    // stays until the platform's own look replaces it.
    for platform in [TargetPlatform::Linux, TargetPlatform::iOS] {
        let drawn = toolbar_under(ThemeData::light(), TextDirection::Ltr, platform);
        assert!(
            !drawn
                .card
                .iter()
                .any(|(_, outline, elevation, _)| *outline == round_ends && *elevation == 1.0),
            "{platform:?}: no Material card shows: {drawn:?}"
        );
    }
}

#[derive(Clone, Copy, Debug)]
struct Go;
impl Intent for Go {}

/// Where the toolbar drew `text`: its left and right edges and its colour.
fn drawn_text(t: &mut Tester, text: &str) -> Option<(f64, f64, Color)> {
    let commands = t.frame().draw_commands(&find::role(Role::Toolbar)).ok()?;
    commands.iter().find_map(|command| match &command.op {
        DrawOp::Paragraph {
            paragraph,
            offset,
            fill,
        } if paragraph.text() == text => {
            // A mirrored icon draws under a flip, so its edges are read
            // through the transform and sorted.
            let (a, _) = command.transform.transform_point(offset.dx, offset.dy);
            let (b, _) = command
                .transform
                .transform_point(offset.dx + paragraph.size().width, offset.dy);
            Some((a.min(b), a.max(b), fill.color()?))
        }
        _ => None,
    })
}

/// How many buttons named `label` show.
fn buttons_named(t: &mut Tester, label: &str) -> usize {
    t.find_all(&find::button(label).all()).len()
}

/// How the toolbar drew `text`: whether under a mirroring flip, and the
/// spans that reached the shaper (family, weight, size).
fn drawn_shape(t: &mut Tester, text: &str) -> Option<(bool, Vec<String>)> {
    let commands = t.frame().draw_commands(&find::role(Role::Toolbar)).ok()?;
    commands.iter().find_map(|command| match &command.op {
        DrawOp::Paragraph {
            paragraph, offset, ..
        } if paragraph.text() == text => {
            let (a, _) = command.transform.transform_point(offset.dx, offset.dy);
            let (b, _) = command
                .transform
                .transform_point(offset.dx + paragraph.size().width, offset.dy);
            Some((b < a, paragraph.describe_spans()))
        }
        _ => None,
    })
}

/// Whether the icon `glyph` stands in the middle of the button `label`, in
/// `color`.
fn icon_centred_in(t: &mut Tester, glyph: &str, label: &str, color: Color) -> bool {
    let button = t.rect(&find::button(label));
    let Some((left, right, drawn)) = drawn_text(t, glyph) else {
        return false;
    };
    (f64::midpoint(left, right) - (button.x + button.width / 2.0)).abs() < 0.5 && drawn == color
}

/// A narrow toolbar keeps its first command in the row behind `more_vert`;
/// the button opens a column of the rest behind `arrow_back`, both icons in
/// the middle of their button in the scheme's `on_surface_variant`, each
/// label at the start of its row in either direction, and a command chosen
/// there runs.
pub fn the_toolbar_s_more_button_opens_a_column_whose_commands_run() {
    for direction in [TextDirection::Ltr, TextDirection::Rtl] {
        let chosen = Rc::new(Cell::new(0));
        let heard = Rc::clone(&chosen);
        let mut t = Tester::mount_in(
            MaterialApp::new(
                Actions::new(
                    Center::new().child(
                        SelectionArea::new(Text::new("alpha beta"))
                            .menu_command(GestureCommand::new("Go", Go)),
                    ),
                )
                .action(CallbackAction::new(move |_ctx, _: &Go| {
                    heard.set(heard.get() + 1);
                })),
            )
            .builder(move |_ctx, child| {
                Directionality::new(
                    direction,
                    child.expect("the app has a home, so its builder wraps the navigator"),
                )
                .boxed()
            }),
            TestWindow::new(WindowSpec::new(150, 300).platform(TargetPlatform::Android)),
        );
        long_press_middle(&mut t);
        let on_surface_variant = ThemeData::light().color_scheme.on_surface_variant;
        assert_eq!(
            (buttons_named(&mut t, "More"), buttons_named(&mut t, "Go")),
            (1, 0),
            "{direction:?}: a narrow toolbar holds its last commands behind the more button"
        );
        assert!(
            icon_centred_in(&mut t, "\u{E5D4}", "More", on_surface_variant),
            "{direction:?}: the more button draws more_vert in its middle in on-surface-variant"
        );

        let (mirrored, spans) =
            drawn_shape(&mut t, "\u{E5D4}").expect("the more button draws more_vert");
        assert!(
            !mirrored && spans.iter().all(|span| span.contains("Material Icons")),
            "{direction:?}: more_vert comes from Material Icons, never mirrored: {spans:?}"
        );
        t.tap(&find::button("More"));
        settle(&mut t);
        assert_eq!(
            (buttons_named(&mut t, "Back"), buttons_named(&mut t, "Go")),
            (1, 1),
            "{direction:?}: the more button opens the column and turns into the back button"
        );
        assert!(
            icon_centred_in(&mut t, "\u{E5C4}", "Back", on_surface_variant),
            "{direction:?}: the back button draws arrow_back in its middle in on-surface-variant"
        );
        let (mirrored, spans) =
            drawn_shape(&mut t, "\u{E5C4}").expect("the back button draws arrow_back");
        assert!(
            mirrored == (direction == TextDirection::Rtl)
                && spans.iter().all(|span| span.contains("Material Icons")),
            "{direction:?}: arrow_back comes from Material Icons, mirrored right to left: \
             mirrored {mirrored}, {spans:?}"
        );
        let row = t.rect(&find::button("Go"));
        let (left, right, _) = drawn_text(&mut t, "Go").expect("the column shows the label Go");
        assert_eq!(
            row.height, 48.0,
            "{direction:?}: a row of the column is 48 px tall, where the toolbar is 44"
        );
        // "Go" is the last command: 9.5 px of padding at its start.
        let start_gap = match direction {
            TextDirection::Ltr => left - row.x,
            TextDirection::Rtl => row.x + row.width - right,
        };
        assert!(
            (start_gap - 9.5).abs() < 0.1 && row.width > right - left + 9.5 + 14.5 + 1.0,
            "{direction:?}: the last command's label stands 9.5 px from the start of a row \
             wider than it: label {left}..{right}, row {row:?}"
        );

        t.tap(&find::button("Go"));
        settle(&mut t);
        assert_eq!(
            chosen.get(),
            1,
            "{direction:?}: a command chosen in the column runs"
        );
        t.finish();
    }
}

/// A press on a command of the toolbar shows ink in the colour of its label, on the
/// more button in the colour of its icon, and neither shows any before.
///
/// Fails against a button that only listens for a tap.
pub fn a_press_on_a_toolbar_button_is_shown() {
    let theme = ThemeData::light();
    let icon = theme.color_scheme.on_surface_variant;
    for (label, ink) in [("Copy", Color::BLACK), ("More", icon)] {
        let mut t = Tester::mount_in(
            MaterialApp::new(Center::new().child(SelectionArea::new(Text::new("alpha beta"))))
                .theme(ThemeData::light()),
            TestWindow::new(WindowSpec::new(150, 300).platform(TargetPlatform::Android)),
        );
        long_press_middle(&mut t);
        // The waves a press starts, by their colour.
        let waves = |t: &mut Tester| {
            let commands = t.frame().shown_commands();
            let is_wave = |op: &DrawOp| match op {
                DrawOp::Circle { paint, .. } => paint.color.with_opacity(1.0) == ink,
                _ => false,
            };
            commands
                .iter()
                .filter(|shown| shown.opacity > 0.0 && is_wave(&shown.command.op))
                .count()
        };
        assert_eq!(waves(&mut t), 0, "{label}: at rest");
        let button = t.rect(&find::button(label));
        let middle = LogicalPoint::new(
            button.x + button.width / 2.0,
            button.y + button.height / 2.0,
        );
        let finger = HeldPointer::touch();
        finger.press(&mut t, middle);
        t.pump_for(Duration::from_millis(400));
        assert_ne!(waves(&mut t), 0, "{label}: under a press");
        finger.cancel(&mut t);
        t.finish();
    }
}
