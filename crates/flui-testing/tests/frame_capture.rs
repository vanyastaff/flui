//! A frame's capture, and the seam two captures part at (ADR-0406 §1, §2).

use std::fmt;
use std::rc::Rc;

use flui_foundation::RenderId;
use flui_foundation::geometry::{DevicePixelRatio, Offset, Point, Rect, Size};
use flui_objects::RenderPadding;
use flui_painting::paint::{Image, Paint};
use flui_painting::styling::{Color, Shadow};
use flui_painting::typography::{FontWeight, TextStyle};
use flui_platform::TargetPlatform;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::delegates::{CustomPaintContext, CustomPainter, SingleChildLayoutDelegate};
use flui_testing::FrameReport;
use flui_testing::frame::{FrameCapture, Seam};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};
use flui_testing::widgets::SharedSignal;
use flui_view::BoxedView;
use flui_view::prelude::*;
use flui_widgets::{
    Center, ColoredBox, Column, CustomPaint, CustomSingleChildLayout, Expanded, ListView, Opacity,
    Padding, RepaintBoundary, Semantics, SizedBox, Text,
};

/// The seams a capture of a mounted window holds, its semantics on, until the engine and the
/// renderer have a record.
const HELD: [Seam; 6] = [
    Seam::Build,
    Seam::Configuration,
    Seam::Layout,
    Seam::Paint,
    Seam::Semantics,
    Seam::Scene,
];

/// Draws an image of its shade, then a square of it. Its `Debug` leaves the shade out, as a
/// painter's code is no field of its render object.
struct Stamp(u8);

impl fmt::Debug for Stamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Stamp")
    }
}

impl CustomPainter for Stamp {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let shade = Color::rgb(self.0, 0, 0);
        let whole = Rect::from_origin_size(Point::ZERO, ctx.size());
        ctx.canvas()
            .draw_image(Image::solid_color(8, 8, shade), whole, None);
        ctx.canvas().draw_rect(
            Rect::from_origin_size(Point::ZERO, Size::new(2.0, 2.0)),
            &Paint::fill(shade),
        );
    }

    fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
        true
    }

    fn repaint(&self) -> Option<Rc<dyn flui_foundation::Listenable>> {
        None
    }
}

/// Puts its child `by` to the right. Its `Debug` leaves `by` out, as a delegate's code is no
/// field of its render object.
struct Shift(f64);

impl fmt::Debug for Shift {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Shift")
    }
}

impl SingleChildLayoutDelegate for Shift {
    fn constraints_for_child(&self, constraints: BoxConstraints) -> BoxConstraints {
        constraints.loosen()
    }

    fn position_for_child(&self, _size: Size, _child_size: Size) -> Offset {
        Offset::new(self.0, 0.0)
    }

    fn should_relayout(&self, _old: &dyn SingleChildLayoutDelegate) -> bool {
        true
    }
}

/// What a row of the planted-change table changes of [`panel`].
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct Planted {
    /// A view that only builds its child stands around the text.
    pub(crate) wrapped: bool,
    /// The text sits in a `Center` in place of a `Padding`.
    pub(crate) centered: bool,
    /// The padding around the text.
    pub(crate) padding: f64,
    /// The colour of the box in the repaint boundary.
    pub(crate) tint: u8,
    /// The text is bold.
    pub(crate) bold: bool,
    /// The text casts a shadow.
    pub(crate) shadowed: bool,
    /// How far a layout delegate shifts a box that paints into the window's own boundary.
    pub(crate) nudge: f64,
    /// How far the layout delegate shifts the repaint boundary.
    pub(crate) shift: f64,
    /// The shade the painter stamps.
    pub(crate) shade: u8,
    /// How much more of a row the first of two expanded boxes takes than the second.
    pub(crate) share: i32,
    /// The label the stamped image is announced by.
    pub(crate) label: &'static str,
}

/// Builds its child and nothing else.
#[derive(Clone, StatelessView)]
struct Passthrough {
    child: BoxedView,
}

impl StatelessView for Passthrough {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.child.clone()
    }
}

/// A text, a boundary a delegate places with a tinted box in it under an opacity, a painter
/// that stamps an image, and a list: every kind of line a record has, as `planted` changes it.
fn panel(planted: Planted) -> BoxedView {
    let mut style = TextStyle::new();
    if planted.bold {
        style = style.with_font_weight(FontWeight::W700);
    }
    if planted.shadowed {
        style = style.with_shadow(Shadow::new(Color::rgb(0, 0, 0), Offset::new(1.0, 1.0), 2.0));
    }
    let text = Text::new("Hello").style(style);
    let text = if planted.centered {
        Center::new().child(text).into_view().boxed()
    } else {
        Padding::all(planted.padding)
            .child(text)
            .into_view()
            .boxed()
    };
    let text = if planted.wrapped {
        Passthrough { child: text }.into_view().boxed()
    } else {
        text
    };
    Column::new((
        SizedBox::new(200.0, 40.0).child(text),
        SizedBox::new(200.0, 40.0).child(CustomSingleChildLayout::new(Shift(planted.shift)).child(
            RepaintBoundary::new().child(Opacity::new(0.5).child(
                SizedBox::new(30.0, 20.0).child(ColoredBox::new(Color::rgb(planted.tint, 20, 30))),
            )),
        )),
        SizedBox::new(200.0, 20.0).child(
            CustomSingleChildLayout::new(Shift(planted.nudge))
                .child(SizedBox::new(10.0, 10.0).child(ColoredBox::new(Color::rgb(1, 2, 3)))),
        ),
        Semantics::new().label(planted.label).child(
            CustomPaint::new()
                .painter(Stamp(planted.shade))
                .size(Size::new(16.0, 16.0)),
        ),
        SizedBox::new(200.0, 10.0).child(flui_widgets::Row::new((
            Expanded::new(SizedBox::new(0.0, 10.0).child(ColoredBox::new(Color::rgb(4, 5, 6))))
                .flex(1 + planted.share),
            Expanded::new(SizedBox::new(0.0, 10.0).child(ColoredBox::new(Color::rgb(7, 8, 9)))),
        ))),
        SizedBox::new(200.0, 60.0).child(ListView::new(
            20.0,
            (Text::new("first"), Text::new("second")),
        )),
    ))
    .into_view()
    .boxed()
}

fn capture_of(planted: Planted) -> FrameCapture {
    Tester::mount(panel(planted)).frame().capture()
}

/// The seams whose records differ between the two.
fn moved(ours: &FrameCapture, theirs: &FrameCapture) -> Vec<Seam> {
    HELD.into_iter()
        .filter(|seam| ours.record(*seam) != theirs.record(*seam))
        .collect::<Vec<Seam>>()
}

/// Two mounts of one view capture alike, seam for seam and header for header, though the
/// second minted every scene node and link anew: a record names a node by its place.
///
/// Fails if a record carries an identity the process mints for a scene, an address, or a count
/// of what the mount did. Two windows mint the same element and render ids, so an id of
/// those is held out of a record by
/// `a_frame_reached_by_patches_and_the_frame_painted_whole_capture_alike`.
#[test]
fn captures_of_two_mounts_of_one_view_are_equal() {
    let first = capture_of(Planted::default());
    // A window the second mount does not show, mounted between the two.
    let _between = capture_of(Planted {
        wrapped: true,
        ..Planted::default()
    });
    let second = capture_of(Planted::default());
    assert_eq!(first.seams(), HELD);
    for seam in HELD {
        assert_eq!(first.record(seam), second.record(seam), "{seam}");
        assert!(
            first
                .record(seam)
                .is_some_and(|record| record.lines().count() > 1),
            "the {seam} record holds the frame"
        );
    }
    // A picture of the scene prints its commands and not their fingerprint, which a build
    // fixes and the commands already say.
    let scene = first
        .record(Seam::Scene)
        .expect("the window presented a scene");
    assert!(scene.contains("Picture  commands="), "{scene}");
    assert!(!scene.contains("content="), "{scene}");
    assert_eq!(first, second);
    assert_eq!(
        first.taken_on().size,
        Size::new(800.0, 600.0),
        "the window's logical size"
    );
    assert_eq!(first.taken_on().scale, Some(DevicePixelRatio::ONE));
    assert_eq!(
        first
            .divergence(&second)
            .map(|parted| (parted.blamed, parted.absent)),
        Ok((Vec::new(), Vec::new()))
    );
}

/// A window whose semantics are off holds no `Semantics` record, not an empty one.
///
/// Fails if a capture holds a record of a semantics tree nobody assembled.
#[test]
fn a_window_without_semantics_holds_no_semantics_record() {
    let unobserved = Tester::mount_unobserved(panel(Planted::default()), TestWindow::default())
        .frame()
        .capture();
    assert_eq!(
        unobserved.seams(),
        HELD.into_iter()
            .filter(|seam| *seam != Seam::Semantics)
            .collect::<Vec<Seam>>()
    );
    assert_eq!(unobserved.record(Seam::Semantics), None);
}

/// Shows [`panel`] as a signal the test holds says to.
#[derive(Clone, StatefulView)]
pub(crate) struct Live {
    pub(crate) planted: SharedSignal<Planted>,
}

pub(crate) struct LiveState {
    planted: SharedSignal<Planted>,
}

impl StatefulView for Live {
    type State = LiveState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        LiveState {
            planted: self.planted.clone(),
        }
    }
}

impl ViewState<Live> for LiveState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.planted.bind(ctx);
    }

    fn build(&self, _view: &Live, ctx: &dyn BuildContext) -> impl IntoView {
        panel(self.planted.get(ctx))
    }
}

/// A frame the window reached by rebuilding, laying out and repainting part of a mounted tree
/// captures as the frame of a tree mounted that way from the start: a record says what a
/// frame is, never how it was reached. The patched window replaced the subtree around its
/// text, so the render objects of that subtree have ids the other window gave no node.
///
/// Fails if a record holds what was kept from the frame before (a dirty flag, a generation, a
/// patch), if it names a node by its id, or if a patched frame differs from the frame painted
/// whole, which is a defect of the layer the divergence names.
#[test]
fn a_frame_reached_by_patches_and_the_frame_painted_whole_capture_alike() {
    let end = Planted {
        padding: 6.0,
        tint: 90,
        shift: 12.0,
        shade: 40,
        bold: true,
        ..Planted::default()
    };
    let planted = SharedSignal::new(Planted {
        centered: true,
        ..Planted::default()
    });
    let mut patched = Tester::mount(Live {
        planted: planted.clone(),
    });
    let before = patched.frame().capture();
    planted.set(end);
    patched.pump();
    let after = patched.frame().capture();
    assert_eq!(
        moved(&before, &after),
        HELD,
        "the change reached every seam"
    );

    let mut whole = Tester::mount(Live {
        planted: SharedSignal::new(end),
    });
    let paddings = |t: &mut Tester| {
        t.frame()
            .render_all::<RenderPadding>()
            .iter()
            .map(|found| found.render)
            .collect::<Vec<RenderId>>()
    };
    assert_ne!(paddings(&mut whole), Vec::<RenderId>::new());
    assert_ne!(
        paddings(&mut patched),
        paddings(&mut whole),
        "the patched window names the padding by another id"
    );
    let whole = whole.frame().capture();
    let parted = after
        .divergence(&whole)
        .expect("both windows are 800 by 600 at scale 1");
    assert_eq!(
        parted.blamed,
        Vec::new(),
        "the patched frame is the frame painted whole"
    );
    for seam in HELD {
        assert_eq!(after.record(seam), whole.record(seam), "{seam}");
    }
    assert!(
        after.taken_on().frame > whole.taken_on().frame,
        "the header says how many frames each window had presented"
    );
}

/// One row a planted change: what is changed, the seam the change is made at, and every seam
/// it moves.
struct Row {
    name: &'static str,
    planted: Planted,
    blamed: Seam,
    moves: &'static [Seam],
}

/// Whether `reader` reads `seam`, directly or through another seam.
fn reads(reader: Seam, seam: Seam) -> bool {
    reader
        .reads()
        .iter()
        .any(|read| *read == seam || reads(*read, seam))
}

/// `Seam::reads` is held to the code in both directions. A change planted in the layer that
/// computes a seam moves that seam's record and no record outside the seams that read it, and
/// `divergence` blames that seam alone; and every edge of the table between two seams a
/// capture holds is shown by a row whose change moves the reader while the seams between them
/// stand still, or is carried by a change of the seam itself.
///
/// Fails if a record holds something of a seam it does not read (the table lacks an edge), if
/// an edge of the table is shown by no row, or if `divergence` blames a seam whose change was
/// computed from another's.
#[test]
fn a_planted_change_moves_its_seam_and_its_readers() {
    let rows = [
        Row {
            name: "a view that only builds its child",
            planted: Planted {
                wrapped: true,
                ..Planted::default()
            },
            blamed: Seam::Build,
            moves: &[Seam::Build],
        },
        Row {
            name: "another view in a view's place",
            planted: Planted {
                centered: true,
                ..Planted::default()
            },
            blamed: Seam::Build,
            moves: &[
                Seam::Build,
                Seam::Configuration,
                Seam::Layout,
                Seam::Paint,
                Seam::Semantics,
                Seam::Scene,
            ],
        },
        Row {
            name: "a padding configured wider",
            planted: Planted {
                padding: 7.0,
                ..Planted::default()
            },
            blamed: Seam::Configuration,
            moves: &[
                Seam::Configuration,
                Seam::Layout,
                Seam::Paint,
                Seam::Semantics,
                Seam::Scene,
            ],
        },
        Row {
            name: "a box configured with another colour",
            planted: Planted {
                tint: 200,
                ..Planted::default()
            },
            blamed: Seam::Configuration,
            moves: &[Seam::Configuration, Seam::Paint, Seam::Scene],
        },
        Row {
            name: "a box a parent-data view gives more of its row",
            planted: Planted {
                share: 1,
                ..Planted::default()
            },
            blamed: Seam::Configuration,
            moves: &[Seam::Configuration, Seam::Layout, Seam::Paint, Seam::Scene],
        },
        Row {
            name: "an image announced by another label",
            planted: Planted {
                label: "stamp",
                ..Planted::default()
            },
            blamed: Seam::Configuration,
            moves: &[Seam::Configuration, Seam::Semantics],
        },
        Row {
            name: "a layout that places a painted box elsewhere",
            planted: Planted {
                nudge: 5.0,
                ..Planted::default()
            },
            blamed: Seam::Layout,
            moves: &[Seam::Layout, Seam::Paint, Seam::Scene],
        },
        Row {
            name: "a layout that places a boundary elsewhere",
            planted: Planted {
                shift: 9.0,
                ..Planted::default()
            },
            blamed: Seam::Layout,
            moves: &[Seam::Layout, Seam::Scene],
        },
        Row {
            name: "a paint that draws another shade",
            planted: Planted {
                shade: 77,
                ..Planted::default()
            },
            blamed: Seam::Paint,
            moves: &[Seam::Paint, Seam::Scene],
        },
    ];

    let reference = capture_of(Planted::default());
    for row in &rows {
        let planted = capture_of(row.planted);
        assert_eq!(
            moved(&reference, &planted),
            row.moves,
            "{}: the records that moved",
            row.name
        );
        for seam in row.moves {
            assert!(
                *seam == row.blamed || reads(*seam, row.blamed),
                "{}: {seam} moved and does not read {}",
                row.name,
                row.blamed
            );
        }
        let parted = reference
            .divergence(&planted)
            .expect("both windows are 800 by 600 at scale 1");
        assert_eq!(
            parted
                .blamed
                .iter()
                .map(|parted| parted.seam)
                .collect::<Vec<Seam>>(),
            [row.blamed],
            "{}: the seam blamed",
            row.name
        );
        assert!(parted.absent.is_empty(), "{}", row.name);
        let blamed = &parted.blamed[0];
        assert!(
            blamed.ours != blamed.theirs
                && reference
                    .record(row.blamed)
                    .and_then(|record| record.lines().nth(blamed.line - 1))
                    .unwrap_or_default()
                    == blamed.ours,
            "{}: the divergence quotes the first line that differs: {blamed}",
            row.name
        );
    }

    // Each edge between two held seams: a row moves the reader and not what stands between.
    let shown = |read: Seam, reader: Seam| {
        rows.iter().any(|row| {
            row.moves.contains(&read)
                && row.moves.contains(&reader)
                && reader
                    .reads()
                    .iter()
                    .filter(|other| **other != read && reads(**other, read))
                    .all(|between| !row.moves.contains(between))
        })
    };
    for reader in HELD {
        for read in reader.reads() {
            assert!(
                shown(*read, reader),
                "no row shows that {reader} reads {read}"
            );
        }
    }
}

/// A bold text is the text it was in every field its paragraph prints but the weight that
/// reached the shaper, which the `Paint` record names span by span, on the command that draws
/// the paragraph and on the one that draws its shadow.
///
/// Fails if either command prints its text and size alone.
#[test]
fn a_restyled_span_moves_the_paint_record() {
    let regular = capture_of(Planted {
        shadowed: true,
        ..Planted::default()
    });
    let bold = capture_of(Planted {
        shadowed: true,
        bold: true,
        ..Planted::default()
    });
    // What follows ` spans: ` on the first command of `op` that draws the text.
    let spans = |capture: &FrameCapture, op: &str| {
        capture
            .record(Seam::Paint)
            .and_then(|record| {
                record
                    .lines()
                    .find(|line| line.contains(op) && line.contains("text: \"Hello\""))
                    .and_then(|line| line.split(" spans: ").nth(1))
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| panic!("no {op} command names its spans"))
    };
    for op in ["op: Paragraph {", "op: ParagraphShadow {"] {
        let (regular, bold) = (spans(&regular, op), spans(&bold, op));
        assert!(regular.contains("weight=400"), "{op} {regular}");
        assert!(bold.contains("weight=700"), "{op} {bold}");
    }
}

/// Captures of windows of another size or scale are not compared: a record of one says nothing
/// of the other.
///
/// Fails if `divergence` blames the layout of a window for being another window's.
#[test]
fn captures_of_other_windows_are_not_compared() {
    let mount = |spec: WindowSpec| {
        Tester::mount_in(panel(Planted::default()), TestWindow::new(spec))
            .frame()
            .capture()
    };
    let reference = mount(WindowSpec::new(800, 600));
    let narrow = mount(WindowSpec::new(640, 600));
    let dense = mount(
        WindowSpec::new(800, 600)
            .scale(DevicePixelRatio::try_new(2.0).expect("a scale of 2 is a scale")),
    );
    assert_eq!(
        reference
            .divergence(&mount(WindowSpec::new(800, 600)))
            .map(|parted| parted.blamed),
        Ok(Vec::new())
    );
    let refused = reference
        .divergence(&narrow)
        .expect_err("a window 640 wide is another window");
    assert_eq!(refused.ours.0, Size::new(800.0, 600.0));
    assert_eq!(refused.theirs.0, Size::new(640.0, 600.0));
    assert_eq!(
        refused.to_string(),
        "a capture of a window of 800x600 at scale 1 is not compared with one of 640x600 at \
         scale 1"
    );
    let refused = reference
        .divergence(&dense)
        .expect_err("a window at scale 2 is another window");
    assert_eq!(refused.theirs.1, DevicePixelRatio::try_new(2.0));
}

/// A capture's header says what the frame was taken on and at: the platform whose conventions
/// the window follows, whether a frame or other work was still owed, and the step of the
/// tester's journal it followed. Lending the frame is no step.
///
/// Fails if the header names the platform of the machine that runs the test, calls a window
/// settled while a written signal owes it a frame, or counts its steps apart from the journal.
#[test]
fn a_capture_says_what_it_was_taken_on() {
    let planted = SharedSignal::new(Planted::default());
    let mut t = Tester::mount_in(
        Live {
            planted: planted.clone(),
        },
        TestWindow::new(WindowSpec::new(800, 600).platform(TargetPlatform::MacOS)),
    );
    t.pump();
    let settled = t.frame().capture();
    let header = settled.taken_on();
    assert_eq!(header.platform, TargetPlatform::MacOS);
    assert!(header.settled, "the pumped window owes nothing");
    let step = header.step;
    assert_eq!(
        step, 1,
        "the pump is the journal's first step; a mount is none"
    );

    planted.set(Planted {
        padding: 6.0,
        ..Planted::default()
    });
    let owed = t.frame().capture();
    assert!(
        !owed.taken_on().settled,
        "the written signal owes the window a frame"
    );
    assert_eq!(owed.taken_on().step, step, "lending a frame is no step");

    t.pump();
    let presented = t.frame().capture();
    assert!(
        presented.taken_on().settled,
        "the pump presented the frame owed"
    );
    assert_eq!(presented.taken_on().step, step + 1);
}

/// Taking a capture reads the frame and changes nothing of it: the capture after another
/// capture is the same capture, and the window presents no frame for either.
///
/// Fails if a capture marks a node, runs a build or presents a frame.
#[test]
fn a_capture_leaves_the_frame_as_it_was() {
    let mut t = Tester::mount(panel(Planted::default()));
    t.pump();
    assert_eq!(
        t.frame().report(),
        &FrameReport::default(),
        "the mounted window owes nothing before the capture"
    );
    let first = t.frame().capture();
    let second = t.frame().capture();
    assert_eq!(first, second);
    t.pump();
    assert_eq!(
        t.frame().report(),
        &FrameReport::default(),
        "a capture marks no node and asks for no build"
    );
}
