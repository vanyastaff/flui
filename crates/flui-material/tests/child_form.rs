//! The child rule of `docs/extending.md` for this catalog: a child Flutter
//! leaves nullable is set with `.child(…)`, and the widget lays out without
//! one.
//!
//! Each row mounts its widget once without a child and once with a marker
//! child, the same shape as `flui-widgets`' `child_form` table. The marker is
//! counted by what the frame painted: it fills itself with a color no widget of
//! this catalog paints, so each fill of that color is one marker mounted.

use flui_material::{Card, Dialog, FloatingActionButton, InkWell, Theme, ThemeData};
use flui_objects::RenderConstrainedBox;
use flui_rendering::layout::Mounted;
use flui_sdk::geometry::Size;
use flui_sdk::painting::DrawOp;
use flui_sdk::painting::styling::Color;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{ColoredBox, SizedBox};
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};

/// The color only the marker paints.
const MARKER: Color = Color::rgb(1, 254, 3);

/// The child each row is given: a 10 by 10 fill of [`MARKER`].
#[derive(Clone, StatelessView)]
struct Marker;

impl StatelessView for Marker {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(10.0, 10.0).child(ColoredBox::new(MARKER))
    }
}

/// One widget's two forms under the light theme: built with no child, and
/// built around `child`.
struct Row {
    name: &'static str,
    build: fn(Option<Marker>) -> BoxedView,
}

/// Sets the child when the row is given one.
macro_rules! row {
    ($name:literal, $widget:expr) => {
        Row {
            name: $name,
            build: |child| match child {
                Some(child) => Theme::new(ThemeData::light(), $widget.child(child)).boxed(),
                None => Theme::new(ThemeData::light(), $widget).boxed(),
            },
        }
    };
}

fn rows() -> [Row; 4] {
    [
        row!("InkWell", InkWell::new()),
        row!("Card", Card::new()),
        row!("Dialog", Dialog::new()),
        row!("FloatingActionButton", FloatingActionButton::new()),
    ]
}

/// `view` laid out under loose 200 by 200 constraints.
fn mount(view: BoxedView) -> Tester {
    Tester::mount_in(
        Constrain::loose(Size::new(200.0, 200.0)).child(view),
        TestWindow::new(WindowSpec::new(200, 200)),
    )
}

/// How many markers the frame painted.
fn markers(t: &mut Tester) -> usize {
    t.frame()
        .draw_list()
        .iter()
        .filter(
            |command| matches!(&command.op, DrawOp::Rect { paint, .. } if paint.color == MARKER),
        )
        .count()
}

/// Every optional-child widget of the catalog lays out without its child
/// and mounts the one it is given. The childless size is the size of the
/// constrained box the fixture lays the widget out in, the first in tree order,
/// which takes the widget's size.
#[test]
fn optional_child_is_a_builder_and_may_be_absent() {
    let mut failures = Vec::<String>::new();
    for row in rows() {
        let mut empty = mount((row.build)(None));
        let empty_markers = markers(&mut empty);
        if empty_markers != 0 {
            failures.push(format!(
                "{}: {empty_markers} child(ren) mounted with none given",
                row.name
            ));
        }
        let size = empty
            .frame()
            .render_all::<Mounted<RenderConstrainedBox>>()
            .first()
            .and_then(|fixture| fixture.size)
            .expect("the fixture's constrained box is laid out");
        if !(size.width.is_finite() && size.height.is_finite()) {
            failures.push(format!("{}: childless size {size:?}", row.name));
        }
        empty.finish();

        let mut full = mount((row.build)(Some(Marker)));
        let markers = markers(&mut full);
        if markers != 1 {
            failures.push(format!(
                "{}: {markers} child(ren) mounted, expected the one given",
                row.name
            ));
        }
        full.finish();
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
