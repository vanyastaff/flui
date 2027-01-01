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

/// An app on Android under a theme, after a long press selected the middle
/// word of its one line.
struct Selected {
    t: Tester,
    primary: Color,
    highlights: [Color; 2],
}

/// A long press on the middle word of `words`, a line read in `direction`,
/// on Android, under `theme`.
fn select_a_word(theme: ThemeData, direction: TextDirection, words: &str) -> Selected {
    let (primary, selection) = (theme.color_scheme.primary, theme.selection);
    let mut t = Tester::mount_in(
        MaterialApp::new(Directionality::new(
            direction,
            Center::new().child(SelectionArea::new(Text::new(words))),
        ))
        .theme(theme),
        // Unstyled text here takes the app's 48 px W900 warning style, whose
        // synthetic bold widens it: 600 px holds the three words on one line.
        TestWindow::new(WindowSpec::new(600, 300).platform(TargetPlatform::Android)),
    );
    let paragraph = t
        .frame()
        .only::<RenderParagraph>()
        .expect("the app shows one paragraph")
        .rect()
        .expect("the paragraph is laid out");
    let middle = LogicalPoint::new(paragraph.center().x, paragraph.center().y);
    let mut selected = Selected {
        t,
        primary,
        highlights: [selection.active, selection.inactive],
    };
    selected.touch(
        Pointer::touch(middle)
            .down()
            .hold(Duration::from_millis(800))
            .up(),
    );
    selected
}

impl Selected {
    /// Performs `touch` and lets the frames it asks for run.
    fn touch(&mut self, touch: Pointer) {
        self.t.perform(&Gesture::new().pointer(touch).build());
        for _ in 0..4 {
            self.t.pump_for(Duration::from_millis(16));
        }
    }

    /// The drops shown, left first.
    fn drops(&mut self) -> Vec<Teardrop> {
        drops(&mut self.t, self.primary)
    }

    /// The bounds of the selection's highlight.
    fn highlight(&mut self) -> Rect {
        let highlights = self.highlights;
        self.t
            .frame()
            .draw_commands(&find::root())
            .expect("the app paints")
            .rects()
            .into_iter()
            .filter(|(_, color)| highlights.contains(color))
            .map(|(rect, _)| rect)
            .reduce(|a, b| a.union(&b))
            .expect("the selection is highlighted")
    }
}

#[test]
fn a_selection_shows_material_drops_pointing_at_its_ends() {
    // The dark theme's primary is not the light fallback, so a drop found in
    // it was coloured by the theme it was built under.
    for (theme, direction, words) in [
        (
            ThemeData::light as fn() -> ThemeData,
            TextDirection::Ltr,
            "alpha beta gamma",
        ),
        (ThemeData::dark, TextDirection::Rtl, "אלפא בטא גמא"),
        // A word read against its line: each drop stands on the side its
        // end's run puts outside the word, not the line's.
        (ThemeData::light, TextDirection::Ltr, "alpha בטא alpha"),
        (ThemeData::dark, TextDirection::Rtl, "אלפא beta אלפא"),
    ] {
        let mut selected = select_a_word(theme(), direction, words);
        let (drops, word) = (selected.drops(), selected.highlight());
        let [left, right] = drops.as_slice() else {
            panic!(
                "{words:?} read {direction:?}: a word selected by touch shows two drops, saw {drops:?}"
            );
        };
        for drop in [left, right] {
            assert_eq!(
                (drop.rect.width(), drop.rect.height()),
                (22.0, 22.0),
                "{words:?} read {direction:?}: a drop is Flutter's 22 px handle: {drop:?}"
            );
            assert_eq!(
                drop.bottom_radius, 11.0,
                "{words:?} read {direction:?}: a drop is round but for its square corner: {drop:?}"
            );
            assert!(
                (drop.rect.top() - word.bottom()).abs() < 0.5,
                "{words:?} read {direction:?}: a drop hangs from the bottom of the word {word:?}: {drop:?}"
            );
        }
        assert!(
            left.square_top_right && !left.square_top_left,
            "{words:?} read {direction:?}: the left drop points up-right at its end: {left:?}"
        );
        assert!(
            right.square_top_left && !right.square_top_right,
            "{words:?} read {direction:?}: the right drop points up-left at its end: {right:?}"
        );
        // Each square corner is on one of the word's ends, the drop outside it.
        assert!(
            (left.rect.right() - word.left()).abs() < 0.5
                && (right.rect.left() - word.right()).abs() < 0.5,
            "{words:?} read {direction:?}: the corners sit on the ends of {word:?}: {left:?} {right:?}"
        );
        selected.t.finish();
    }
}

#[test]
fn a_drop_takes_the_touch_where_it_is_drawn() {
    let mut selected = select_a_word(ThemeData::light(), TextDirection::Ltr, "alpha beta gamma");
    let word = selected.highlight();
    let drops = selected.drops();
    let start = drops
        .first()
        .expect("a word selected by touch shows its drops");
    // The far side of the start drop: a box laid out centred under the end,
    // rather than where the drop is drawn, does not reach it.
    let grip = LogicalPoint::new(start.rect.left() + 3.0, start.rect.center().y);
    let past_the_line = LogicalPoint::new(grip.x - 120.0, grip.y);
    selected.touch(
        Pointer::touch(grip)
            .down()
            .move_to(past_the_line, Duration::from_millis(192))
            .up(),
    );
    let moved = selected.highlight();
    assert!(
        moved.left() < word.left() - 20.0 && (moved.right() - word.right()).abs() < 0.5,
        "a drag from the far side of the start drop moves the start: {word:?} became {moved:?}"
    );
    selected.t.finish();
}

#[test]
fn a_caret_shows_a_material_drop_pointing_up() {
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
    // It points at the caret: its centre is over the offset where the field
    // draws its caret, in the same colour.
    // The focused underline is the other rect in that colour, a line wide.
    let cursors: Vec<Rect> = commands
        .rects_of(primary)
        .into_iter()
        .filter(|rect| rect.width() < 4.0)
        .collect();
    let [cursor] = cursors.as_slice() else {
        panic!("the field draws one caret, saw {cursors:?}");
    };
    assert!(
        (bounds.center().x - cursor.left()).abs() < 0.5,
        "the caret's drop is centred on the caret's offset, the left of {cursor:?}: {bounds:?}"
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

/// The bounds of the middle word of `editable`'s text, in its own
/// coordinates.
fn middle_word(editable: &RenderEditable) -> Option<Rect> {
    let text = editable.plain_text();
    let start = text.find(' ')? + 1;
    let end = start + text[start..].find(' ')?;
    editable.local_rect_for_range(start..end)
}

#[test]
fn a_field_selection_shows_material_drops_outside_a_word_read_against_its_line() {
    // A word read against the field's line: each drop stands on the side its
    // end's run puts outside the word, not the field's.
    for (direction, words) in [
        (TextDirection::Ltr, "alpha בטא alpha"),
        (TextDirection::Rtl, "אלפא beta אלפא"),
    ] {
        let theme = ThemeData::light();
        let primary = theme.color_scheme.primary;
        let field =
            TextField::new(TextEditingController::with_text(words)).decoration(InputDecoration {
                label_text: Some("Name".to_owned()),
                ..InputDecoration::default()
            });
        let mut t = Tester::mount_in(
            MaterialApp::new(Directionality::new(direction, Center::new().child(field)))
                .theme(theme),
            TestWindow::new(WindowSpec::new(400, 300).platform(TargetPlatform::Android)),
        );
        let fields = t.frame().read_all::<RenderEditable, _>(middle_word);
        let [(geometry, Some(local))] = fields.as_slice() else {
            panic!("{words:?}: one field lays out its middle word, saw {fields:?}");
        };
        let word = geometry
            .to_window
            .expect("the field is placed")
            .transform_rect(local);
        let middle = LogicalPoint::new(word.center().x, word.center().y);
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
        let drops = drops(&mut t, primary);
        let [left, right] = drops.as_slice() else {
            panic!("{words:?}: a word selected by touch shows two drops, saw {drops:?}");
        };
        assert!(
            left.square_top_right && right.square_top_left,
            "{words:?} read {direction:?}: the left drop points up-right and the right one \
             up-left: {left:?} {right:?}"
        );
        assert!(
            (left.rect.right() - word.left()).abs() < 0.5
                && (right.rect.left() - word.right()).abs() < 0.5,
            "{words:?} read {direction:?}: the corners sit on the ends of {word:?}, the drops \
             outside it: {left:?} {right:?}"
        );
        t.finish();
    }
}
