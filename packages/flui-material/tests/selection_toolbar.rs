//! The toolbar a `MaterialApp` shows over a touch selection: a card with a
//! round end at each side, 44 px tall, white with black labels over the
//! light baseline, `0xFF424242` with white labels over the dark one, and the
//! theme's surface and on-surface once a theme sets its own.

use std::time::Duration;

use flui_material::{MaterialApp, ThemeData};
use flui_objects::{RenderParagraph, RenderPhysicalShape};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::wire::Role;
use flui_sdk::foundation::TextDirection;
use flui_sdk::geometry::{Radius, Rect};
use flui_sdk::painting::DrawOp;
use flui_sdk::painting::styling::{BorderRadius, Color};
use flui_sdk::platform::TargetPlatform;
use flui_sdk::rendering::objects::PathClipConfiguration;
use flui_sdk::view::ViewExt;
use flui_sdk::widgets::{Center, Directionality, SelectionArea, Text};
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

/// What the toolbar drew: its card and the colours of its labels.
#[derive(Debug)]
struct Drawn {
    card: Vec<(Rect, String, f64, Color)>,
    labels: Vec<Color>,
    /// Each button's padding beside its label, start and end, left first.
    paddings: Vec<(f64, f64)>,
}

/// The toolbar a long press on a word shows on Android under `theme`, in an
/// app laid out in `direction`.
fn toolbar_under(theme: ThemeData, direction: TextDirection) -> Drawn {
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
        TestWindow::new(WindowSpec::new(400, 300).platform(TargetPlatform::Android)),
    );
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
    for _ in 0..4 {
        t.pump_for(Duration::from_millis(16));
    }
    let commands = t
        .frame()
        .draw_commands(&find::role(Role::Toolbar))
        .expect("a long press shows the toolbar");
    let card = t
        .frame()
        .read_all::<RenderPhysicalShape, (Color, f64, String)>(|shape| {
            (shape.color(), shape.elevation(), format!("{shape:?}"))
        })
        .into_iter()
        .map(|(geometry, (color, elevation, radius))| {
            (
                geometry.rect().expect("the card is laid out"),
                radius,
                elevation,
                color,
            )
        })
        .collect();
    let labels = commands
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::Paragraph { color, .. } => Some(*color),
            _ => None,
        })
        .collect();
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
        .collect();
    t.finish();
    Drawn {
        card,
        labels,
        paddings,
    }
}

pub fn the_toolbar_is_a_card_in_the_android_menu_colours() {
    // The shape's configuration as the render object reports it.
    let round_ends = format!(
        "{:?}",
        Some(PathClipConfiguration::RoundedRect(BorderRadius::all(
            Radius::circular(22.0)
        )))
    );
    fn custom() -> ThemeData {
        let mut custom = ThemeData::light();
        custom.color_scheme.surface = Color::rgb(250, 240, 230);
        custom.color_scheme.on_surface = Color::rgb(20, 30, 40);
        custom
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
            custom,
            TextDirection::Ltr,
            Color::rgb(250, 240, 230),
            Color::rgb(20, 30, 40),
        ),
    ] {
        let drawn = toolbar_under(theme(), direction);
        let cards: Vec<_> = drawn
            .card
            .iter()
            .filter(|(_, _, _, color)| *color == card)
            .collect();
        let [(rect, radius, elevation, _)] = cards.as_slice() else {
            panic!("{name}: the toolbar draws one card in {card:?}, saw {drawn:?}");
        };
        assert!(
            (rect.height() - 44.0).abs() < 0.1 && radius.contains(&round_ends) && *elevation == 1.0,
            "{name}: the card is 44 px tall with round ends, raised one level: {rect:?} \
             radius {radius} elevation {elevation}"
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
}
