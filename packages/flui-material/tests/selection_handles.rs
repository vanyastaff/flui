//! The touch handles a `MaterialApp` gives a selection: drops in the
//! theme's primary colour, each with its square corner on the end it moves.

use std::time::Duration;

use flui_material::{InputDecoration, TextField};
use flui_material::{MaterialApp, ThemeData};
use flui_objects::{RenderEditable, RenderParagraph};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::wire::Role;
use flui_sdk::foundation::TextDirection;
use flui_sdk::geometry::{RRect, Rect};
use flui_sdk::painting::DrawOp;
use flui_sdk::painting::styling::Color;
use flui_sdk::platform::TargetPlatform;
use flui_sdk::widgets::{Center, Directionality, SelectionArea, Text, TextEditingController};
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

/// One drop as the window shows it: where it stands and whether its
/// top-left or top-right corner is the square one.
#[derive(Debug)]
struct Teardrop {
    rect: Rect,
    square_top_left: bool,
    square_top_right: bool,
    /// The radius of its bottom corners, round on every drop.
    bottom_radius: f64,
}

/// Every rounded rectangle painted in `color`, as a [`Teardrop`].
fn drops(t: &mut Tester, color: Color) -> Vec<Teardrop> {
    let commands = t
        .frame()
        .draw_commands(&find::root())
        .expect("the app paints");
    let mut drops: Vec<Teardrop> = commands
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::RRect { rrect, paint } if paint.color == color => {
                let shape: &RRect = command.payload(*rrect);
                Some(Teardrop {
                    rect: command.transform.transform_rect(&shape.rect),
                    square_top_left: shape.top_left.x == 0.0,
                    square_top_right: shape.top_right.x == 0.0,
                    bottom_radius: shape.bottom_left.x.min(shape.bottom_right.x),
                })
            }
            _ => None,
        })
        .collect();
    drops.sort_by(|a, b| a.rect.left().total_cmp(&b.rect.left()));
    drops
}

/// A long press on the middle word of `words`, a line read in `direction`, on
/// Android, under `theme`: the two drops it shows, left first, and the
/// bounds of the selected word's highlight.
fn handles_of_a_word(
    theme: ThemeData,
    direction: TextDirection,
    words: &str,
) -> (Vec<Teardrop>, Rect) {
    let (primary, selection) = (theme.color_scheme.primary, theme.selection);
    let mut t = Tester::mount_in(
        MaterialApp::new(Directionality::new(
            direction,
            Center::new().child(SelectionArea::new(Text::new(words))),
        ))
        .theme(theme),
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
    let found = drops(&mut t, primary);
    let highlights = [selection.active, selection.inactive];
    let selected = t
        .frame()
        .draw_commands(&find::root())
        .expect("the app paints")
        .rects()
        .into_iter()
        .filter(|(_, color)| highlights.contains(color))
        .map(|(rect, _)| rect)
        .reduce(|a, b| a.union(&b))
        .expect("the selected word is highlighted");
    t.finish();
    (found, selected)
}

pub fn a_selection_shows_material_drops_pointing_at_its_ends() {
    // The dark theme's primary is not the light fallback, so a drop found in
    // it was coloured by the theme it was built under.
    for (theme, direction, words) in [
        (
            ThemeData::light as fn() -> ThemeData,
            TextDirection::Ltr,
            "alpha beta gamma",
        ),
        (ThemeData::dark, TextDirection::Rtl, "אלפא בטא גמא"),
    ] {
        let (drops, word) = handles_of_a_word(theme(), direction, words);
        let [left, right] = drops.as_slice() else {
            panic!("{direction:?}: a word selected by touch shows two drops, saw {drops:?}");
        };
        for drop in [left, right] {
            assert_eq!(
                (drop.rect.width(), drop.rect.height()),
                (22.0, 22.0),
                "{direction:?}: a drop is Flutter's 22 px handle: {drop:?}"
            );
            assert_eq!(
                drop.bottom_radius, 11.0,
                "{direction:?}: a drop is round but for its square corner: {drop:?}"
            );
            assert!(
                (drop.rect.top() - word.bottom()).abs() < 0.5,
                "{direction:?}: a drop hangs from the bottom of the word {word:?}: {drop:?}"
            );
        }
        assert!(
            left.square_top_right && !left.square_top_left,
            "{direction:?}: the left drop points up-right at its end: {left:?}"
        );
        assert!(
            right.square_top_left && !right.square_top_right,
            "{direction:?}: the right drop points up-left at its end: {right:?}"
        );
        // Each square corner is on one of the word's ends, the drop outside it.
        assert!(
            (left.rect.right() - word.left()).abs() < 0.5
                && (right.rect.left() - word.right()).abs() < 0.5,
            "{direction:?}: the corners sit on the ends of {word:?}: {left:?} {right:?}"
        );
    }
}

pub fn a_caret_shows_a_material_drop_pointing_up() {
    let theme = ThemeData::light();
    let primary = theme.color_scheme.primary;
    let controller = TextEditingController::with_text("alpha beta");
    let mut t = Tester::mount_in(
        MaterialApp::new(TextField::new(controller).decoration(InputDecoration {
            label_text: Some("Name".to_owned()),
            ..InputDecoration::default()
        }))
        .theme(theme),
        TestWindow::new(WindowSpec::new(400, 300).platform(TargetPlatform::Android)),
    );
    let field = t.rect(&find::role(Role::TextInput));
    let at = LogicalPoint::new(field.center().x, field.center().y);
    t.perform(
        &Gesture::new()
            .pointer(Pointer::touch(at).down().up())
            .build(),
    );
    for _ in 0..4 {
        t.pump_for(Duration::from_millis(16));
    }
    let commands = t
        .frame()
        .draw_commands(&find::root())
        .expect("the app paints");
    let carets: Vec<_> = commands
        .iter()
        .filter(
            |command| matches!(&command.op, DrawOp::RRect { paint, .. } if paint.color == primary),
        )
        .collect();
    let [caret] = carets.as_slice() else {
        panic!("a tap by touch shows one drop under the caret, saw {carets:?}");
    };
    let shape: &RRect = caret.payload(match &caret.op {
        DrawOp::RRect { rrect, .. } => *rrect,
        _ => unreachable!("filtered to rounded rectangles"),
    });
    assert!(
        shape.top_left.x == 0.0 && shape.top_right.x > 0.0,
        "the caret's drop is the one with its top-left corner square: {shape:?}"
    );
    // Turned 45 degrees about its centre, the square corner
    // points straight up and the drop's bounds are its diagonal wide.
    let bounds = caret.transform.transform_rect(&shape.rect);
    let diagonal = 22.0 * std::f64::consts::SQRT_2;
    assert!(
        (bounds.width() - diagonal).abs() < 0.01,
        "the caret's drop is turned to point up: {bounds:?}"
    );
    let (tip_x, tip_y) = caret
        .transform
        .transform_point(shape.rect.left(), shape.rect.top());
    assert!(
        (tip_y - bounds.top()).abs() < 0.01 && (tip_x - bounds.center().x).abs() < 0.01,
        "the square corner is the top of the turned drop: ({tip_x}, {tip_y}) in {bounds:?}"
    );
    // Its 22 px box hangs from the bottom of the line, raised 4 px into it.
    let line = t
        .frame()
        .only::<RenderEditable>()
        .expect("the field has one editable")
        .rect()
        .expect("the editable is laid out");
    let centre = bounds.center();
    assert!(
        (centre.y - (line.bottom() + 11.0 - 4.0)).abs() < 0.01,
        "the caret's drop rises 4 px into the line: centre {centre:?}, line {line:?}"
    );
    t.finish();
}
