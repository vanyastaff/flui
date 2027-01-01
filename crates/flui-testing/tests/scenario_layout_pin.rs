//! `StillFrame::expect_layout` and the comparison behind it, over screens built from widgets
//! (ADR-0589).

use flui_objects::{CrossAxisAlignment, MainAxisSize};
use flui_painting::Alignment;
use flui_painting::styling::Color;
use flui_protocol::client::{Connection as _, EndChecks};
use flui_protocol::layout::LayoutPin;
use flui_testing::scenario::{DevicePixelRatio, TestWindow, Tester, WindowSpec};
use flui_view::prelude::*;
use flui_widgets::{
    Align, Center, ColoredBox, Column, Expanded, Padding, RawButton, Row, Semantics,
    SingleChildScrollView, SizedBox, Text, Wrap,
};

/// What of a screen an author changes with one edit.
#[derive(Clone, Copy)]
struct Look {
    padding: f64,
    gap: f64,
    /// The padding above and below the third label.
    third: f64,
    third_name: &'static str,
}

const LOOK: Look = Look {
    padding: 8.0,
    gap: 8.0,
    third: 6.0,
    third_name: "Item 2",
};

fn button(name: String, padding: f64) -> BoxedView {
    let label = Padding::symmetric(12.0, padding).child(Text::new(name));
    RawButton::new(ColoredBox::new(Color::rgb(0, 0, 80)).child(label))
        .on_pressed(|_| {})
        .boxed()
}

fn group(name: &str, content: BoxedView) -> BoxedView {
    Semantics::new()
        .container(true)
        .label(name)
        .child(content)
        .boxed()
}

fn column(gap: f64, children: Vec<BoxedView>) -> BoxedView {
    Column::new(children)
        .spacing(gap)
        .cross_axis_alignment(CrossAxisAlignment::Start)
        .main_axis_size(MainAxisSize::Min)
        .boxed()
}

fn row(gap: f64, children: Vec<BoxedView>) -> BoxedView {
    Row::new(children)
        .spacing(gap)
        .main_axis_size(MainAxisSize::Min)
        .boxed()
}

fn padded(padding: f64, child: BoxedView) -> BoxedView {
    Padding::all(padding).child(child).boxed()
}

impl Look {
    fn name(self, item: usize) -> String {
        if item == 2 {
            self.third_name.to_owned()
        } else {
            format!("Item {item}")
        }
    }

    fn item(self, item: usize) -> BoxedView {
        button(self.name(item), if item == 2 { self.third } else { 6.0 })
    }

    fn items(self, count: usize) -> Vec<BoxedView> {
        (0..count).map(|item| self.item(item)).collect()
    }

    fn list(self) -> BoxedView {
        padded(self.padding, column(self.gap, self.items(10)))
    }
}

/// A screen by its name, and how it looks.
type Screen = (&'static str, fn(Look) -> BoxedView);

/// The kinds of screen an edit is made on.
fn screens() -> [Screen; 10] {
    [
        ("a list", Look::list),
        ("a list between others", |look| {
            let list = group("List", look.list());
            let title = Text::new("Title").boxed();
            padded(
                16.0,
                column(16.0, vec![title, list, button("Save".to_owned(), 6.0)]),
            )
        }),
        ("a toolbar", |look| {
            let bar = padded(look.padding, row(look.gap, look.items(8)));
            Align::new(Alignment::TOP_LEFT).child(bar).boxed()
        }),
        ("a form", |look| {
            let line = |item| {
                let label = SizedBox::width(120.0).child(Text::new(look.name(item)));
                let third = if item == 2 { look.third } else { 6.0 };
                row(12.0, vec![label.boxed(), button("Edit".to_owned(), third)])
            };
            padded(look.padding, column(look.gap, (0..6).map(line).collect()))
        }),
        ("a grid", |look| {
            let cell = |item| SizedBox::width(150.0).child(look.item(item)).boxed();
            let line = |at: usize| row(look.gap, (4 * at..4 * at + 4).map(cell).collect());
            padded(look.padding, column(look.gap, (0..4).map(line).collect()))
        }),
        ("a wrap", |look| {
            let wrap = Wrap::new(look.items(14)).spacing(look.gap).run_spacing(8.0);
            padded(look.padding, SizedBox::width(400.0).child(wrap).boxed())
        }),
        ("a card in a card", |look| {
            let inner = group(
                "Inner",
                padded(look.padding, column(look.gap, look.items(4))),
            );
            let head = Text::new("Head").boxed();
            let all = column(look.gap, vec![head, inner, button("After".to_owned(), 6.0)]);
            padded(16.0, group("Outer", padded(look.padding, all)))
        }),
        ("a dialog", |look| {
            let actions = vec![button("Cancel".to_owned(), 6.0), look.item(2)];
            let all = vec![Text::new("Delete?").boxed(), row(look.gap, actions)];
            let dialog = group("Dialog", padded(look.padding, column(look.gap, all)));
            Center::new().child(dialog).boxed()
        }),
        ("a list beside a page", |look| {
            let side = SizedBox::width(200.0).child(group("Side", look.list()));
            let lines = (0..6)
                .map(|line| Text::new(format!("Line {line}")).boxed())
                .collect();
            let main = Expanded::new(group("Main", padded(24.0, column(12.0, lines))));
            Row::new(vec![side.boxed(), main.boxed()])
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .boxed()
        }),
        ("a list that scrolls", |look| {
            SingleChildScrollView::new().child(look.list()).boxed()
        }),
    ]
}

fn pin(screen: BoxedView) -> LayoutPin {
    // A box is rounded to whole device pixels: at four to one a quarter of a pixel shows.
    let scale = DevicePixelRatio::try_new(4.0).expect("a ratio in range");
    let window = TestWindow::new(WindowSpec::new(800, 1000).scale(scale));
    let mut t = Tester::mount_in(screen, window);
    let tree = t.snapshot();
    let ended = t.connection_mut().finish(&EndChecks::none());
    assert!(ended.is_empty(), "{ended:?}");
    LayoutPin::of(&tree).expect("a whole tree")
}

/// One edit is at most four lines on any of the screens, and the edit's own size is one of them; most
/// are a line. A list of new boxes would be as long as the screen.
#[test]
fn one_edit_is_few_lines_on_any_screen() {
    // The edit, and the change it makes in device pixels.
    let edits = [
        (
            "a padding",
            16,
            Look {
                padding: 12.0,
                ..LOOK
            },
        ),
        ("a gap", 16, Look { gap: 12.0, ..LOOK }),
        ("a taller row", 24, Look { third: 9.0, ..LOOK }),
    ];
    let mut lines = Vec::new();
    for (screen, build) in screens() {
        let before = pin(build(LOOK));
        for (edit, by, look) in edits {
            let moved = (before.shifts_to(&pin(build(look))))
                .unwrap_or_else(|| panic!("{screen}: {edit} moves something"));
            assert!(
                moved.to_string().lines().count() <= 5,
                "{screen}, {edit}: {moved}"
            );
            let others = [moved.appeared.len(), moved.gone.len(), moved.renamed.len()];
            assert_eq!(others, [0; 3], "{screen}, {edit}: {moved}");
            assert!(
                moved.shifts.iter().any(|shift| shift.by == by),
                "{screen}, {edit}: {moved}"
            );
            lines.push(moved.shifts.len());
        }
        let named = pin(build(Look {
            third_name: "Item two, longer",
            ..LOOK
        }));
        let moved = before.shifts_to(&named).expect("another name");
        // A longer label also moves the dialog it is centred in.
        assert!(moved.shifts.len() <= 2, "{screen}, a label: {moved}");
        assert!(!moved.renamed.is_empty(), "{screen}, a label: {moved}");
    }
    lines.sort_unstable();
    assert!(lines[lines.len() / 2] <= 2, "{lines:?}");
}

/// The file beside this test holds the screen. What a screen that differs is told is a test of the module
/// itself, as a run that blesses would write this file over.
#[test]
fn a_screen_is_held_to_its_file() {
    let (_, build) = screens()[1];
    let window = TestWindow::new(WindowSpec::new(400, 600));
    let mut t = Tester::mount_in(build(LOOK), window);
    t.settle()
        .expect_layout("tests/layouts/list_between_others.jsonl");
    t.finish();
}
