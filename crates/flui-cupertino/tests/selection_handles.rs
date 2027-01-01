//! The touch handles a `CupertinoApp` gives a selection: a stem the height
//! of the line with a knob above it at the left end and below it at the
//! right, in systemBlue resolved for the app's brightness.

use std::time::Duration;

use flui_cupertino::{CupertinoApp, CupertinoColors, CupertinoThemeData};
use flui_objects::{RenderEditable, RenderParagraph};
use flui_protocol::geometry::LogicalPoint;
use flui_sdk::foundation::TextDirection;
use flui_sdk::geometry::{RRect, Rect};
use flui_sdk::interaction::FocusNode;
use flui_sdk::painting::DrawOp;
use flui_sdk::painting::styling::Color;
use flui_sdk::platform::{Brightness, TargetPlatform};
use flui_sdk::widgets::{
    CaretHandle, Center, DefaultSelectionStyle, Directionality, EditableText, SelectionArea,
    SelectionStyle, Semantics, SizedBox, Text, TextEditingController,
};
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

/// `CupertinoColors.systemBlue`, light and dark.
const SYSTEM_BLUE_LIGHT: Color = Color::rgb(0, 122, 255);
const SYSTEM_BLUE_DARK: Color = Color::rgb(10, 132, 255);

/// A highlight no theme colour equals, so the selected word is the one
/// rect drawn in it.
const HIGHLIGHT: Color = Color::rgb(1, 2, 3);

/// An app on iOS after a long press selected the middle word of its line.
struct Selected {
    t: Tester,
    color: Color,
}

/// A long press on the middle word of `words`, a line read in `direction`,
/// under a theme of `brightness`, whose handles are drawn in `color`.
fn select_a_word(
    brightness: Brightness,
    color: Color,
    direction: TextDirection,
    words: &str,
) -> Selected {
    let mut theme = CupertinoThemeData::default();
    theme.brightness = Some(brightness);
    // A primary that is not systemBlue, the handles' own colour.
    theme.primary_color = Some(CupertinoColors::SYSTEM_RED.into());
    let mut t = Tester::mount_in(
        CupertinoApp::new(Directionality::new(
            direction,
            Center::new().child(DefaultSelectionStyle::new(
                SelectionStyle::new(HIGHLIGHT, HIGHLIGHT),
                SelectionArea::new(Text::new(words)),
            )),
        ))
        .theme(theme),
        TestWindow::new(WindowSpec::new(400, 300).platform(TargetPlatform::iOS)),
    );
    let paragraph = t
        .frame()
        .only::<RenderParagraph>()
        .expect("the app shows one paragraph")
        .rect()
        .expect("the paragraph is laid out");
    let middle = LogicalPoint::new(paragraph.center().x, paragraph.center().y);
    let mut selected = Selected { t, color };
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

    /// The knobs drawn in the handles' colour, left first.
    fn knobs(&mut self) -> Vec<Rect> {
        let color = self.color;
        let commands = self
            .t
            .frame()
            .draw_commands(&find::root())
            .expect("the app paints");
        let mut knobs: Vec<Rect> = commands
            .iter()
            .filter_map(|command| match &command.op {
                DrawOp::RRect { rrect, paint } if paint.color == color => {
                    let shape: &RRect = command.payload(*rrect);
                    Some(command.transform.transform_rect(&shape.rect))
                }
                _ => None,
            })
            .collect();
        knobs.sort_by(|a, b| a.left().total_cmp(&b.left()));
        knobs
    }

    /// The stems drawn in the handles' colour, left first.
    fn stems(&mut self) -> Vec<Rect> {
        let color = self.color;
        let mut stems = self
            .t
            .frame()
            .draw_commands(&find::root())
            .expect("the app paints")
            .rects_of(color);
        stems.sort_by(|a, b| a.left().total_cmp(&b.left()));
        stems
    }

    /// The bounds of the selection's highlight.
    fn highlight(&mut self) -> Rect {
        self.t
            .frame()
            .draw_commands(&find::root())
            .expect("the app paints")
            .rects_of(HIGHLIGHT)
            .into_iter()
            .reduce(|a, b| a.union(&b))
            .expect("the selection is highlighted")
    }
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.5
}

#[test]
fn a_selection_shows_stems_with_knobs_outside_the_line() {
    for (brightness, color, direction, words) in [
        (
            Brightness::Light,
            SYSTEM_BLUE_LIGHT,
            TextDirection::Ltr,
            "alpha beta gamma",
        ),
        (
            Brightness::Dark,
            SYSTEM_BLUE_DARK,
            TextDirection::Rtl,
            "אלפא בטא גמא",
        ),
    ] {
        let mut selected = select_a_word(brightness, color, direction, words);
        let word = selected.highlight();
        let (knobs, stems) = (selected.knobs(), selected.stems());
        let ([left_knob, right_knob], [left_stem, right_stem]) =
            (knobs.as_slice(), stems.as_slice())
        else {
            panic!(
                "{direction:?}: a word selected by touch shows two knobs and two stems in \
                 {color:?}, saw {knobs:?} {stems:?}"
            );
        };
        for knob in [left_knob, right_knob] {
            assert_eq!(
                (knob.width(), knob.height()),
                (12.0, 12.0),
                "{direction:?}: a knob is Flutter's radius 6: {knob:?}"
            );
        }
        for stem in [left_stem, right_stem] {
            assert!(
                stem.width() == 2.0
                    && near(stem.top(), word.top())
                    && near(stem.bottom(), word.bottom()),
                "{direction:?}: a stem is 2 px wide and spans the line {word:?}: {stem:?}"
            );
        }
        assert!(
            near(left_stem.center().x, word.left()) && near(right_stem.center().x, word.right()),
            "{direction:?}: the stems stand on the word's ends {word:?}: {left_stem:?} \
             {right_stem:?}"
        );
        assert!(
            near(left_knob.center().x, word.left()) && near(left_knob.bottom(), word.top() + 1.5),
            "{direction:?}: the left knob sits on top of its stem, overlapping it 1.5 px: \
             {left_knob:?} over {word:?}"
        );
        assert!(
            near(right_knob.center().x, word.right())
                && near(right_knob.top(), word.bottom() - 1.5),
            "{direction:?}: the right knob hangs under its stem, overlapping it 1.5 px: \
             {right_knob:?} under {word:?}"
        );
        selected.t.finish();
    }
}

#[test]
fn a_knob_takes_the_touch_where_it_is_drawn() {
    let mut selected = select_a_word(
        Brightness::Light,
        SYSTEM_BLUE_LIGHT,
        TextDirection::Ltr,
        "alpha beta gamma",
    );
    let word = selected.highlight();
    let knob = selected.knobs()[0];
    let grip = LogicalPoint::new(knob.center().x, knob.center().y);
    let past_the_line = LogicalPoint::new(grip.x - 120.0, grip.y);
    selected.touch(
        Pointer::touch(grip)
            .down()
            .move_to(past_the_line, Duration::from_millis(192))
            .up(),
    );
    let moved = selected.highlight();
    assert!(
        moved.left() < word.left() - 20.0 && near(moved.right(), word.right()),
        "a drag from the top of the start's knob moves the start: {word:?} became {moved:?}"
    );
    selected.t.finish();
}

#[test]
fn a_caret_box_takes_the_touch_over_the_line() {
    let controller = TextEditingController::with_text("alpha beta gamma");
    let field = EditableText::new(controller.clone(), FocusNode::with_debug_label("field"))
        .caret_handle(CaretHandle::on_tap());
    let mut t = Tester::mount_in(
        CupertinoApp::new(
            Center::new()
                .child(SizedBox::width(300.0).child(Semantics::new().label("Field").child(field))),
        ),
        TestWindow::new(WindowSpec::new(400, 300).platform(TargetPlatform::iOS)),
    );
    let line = t
        .frame()
        .only::<RenderEditable>()
        .expect("the app shows one field")
        .rect()
        .expect("the field is laid out");
    let middle = LogicalPoint::new(line.center().x, line.center().y);
    t.perform(
        &Gesture::new()
            .pointer(Pointer::touch(middle).down().up())
            .build(),
    );
    for _ in 0..4 {
        t.pump_for(Duration::from_millis(16));
    }
    let placed = controller.caret_byte_offset();
    assert!(placed > 0, "the tap places the caret past the start");
    // The caret's box is invisible and centred on the bottom of the line's
    // knob-free handle: it spans the caret's line and 5.25 px beyond it
    // above and below, so a drag that starts just above the line or just
    // under it moves the caret, as on iOS.
    let commands = t
        .frame()
        .draw_commands(&find::root())
        .expect("the app paints");
    assert!(
        commands.rects_of(SYSTEM_BLUE_LIGHT).is_empty()
            && commands.count(|op| matches!(op, DrawOp::RRect { .. })) == 0,
        "a caret's handle draws nothing: {:?}",
        commands.rects()
    );
    let caret = commands
        .rects()
        .into_iter()
        .map(|(rect, _)| rect)
        .find(|rect| rect.width() <= 3.0 && rect.height() > 8.0)
        .expect("the field draws its caret");
    let above = LogicalPoint::new(caret.left(), caret.top() - 3.0);
    drag(&mut t, above, LogicalPoint::new(line.left() + 1.0, above.y));
    assert_eq!(
        (
            controller.caret_byte_offset(),
            controller.selection().is_empty()
        ),
        (0, true),
        "a drag from just above the caret, placed at {placed}, moves it to the start"
    );
    let caret = t
        .frame()
        .draw_commands(&find::root())
        .expect("the app paints")
        .rects()
        .into_iter()
        .map(|(rect, _)| rect)
        .find(|rect| rect.width() <= 3.0 && rect.height() > 8.0)
        .expect("the field draws its caret");
    let under = LogicalPoint::new(caret.left(), caret.bottom() + 3.0);
    drag(
        &mut t,
        under,
        LogicalPoint::new(line.right() - 1.0, under.y),
    );
    assert_eq!(
        controller.caret_byte_offset(),
        "alpha beta gamma".len(),
        "a drag from just under the caret moves it to the end"
    );
    t.finish();
}

/// A touch drag from `from` to `to`, and the frames it asks for.
fn drag(t: &mut Tester, from: LogicalPoint, to: LogicalPoint) {
    t.perform(
        &Gesture::new()
            .pointer(
                Pointer::touch(from)
                    .down()
                    .move_to(to, Duration::from_millis(192))
                    .up(),
            )
            .build(),
    );
    for _ in 0..4 {
        t.pump_for(Duration::from_millis(16));
    }
}
