//! What a layout leaves beside the size and the places of its children: a value for the hooks
//! (`LayoutContext::keep`), the line of the box read from it (`Hooks::kept_line`) and what it adds
//! to a record that several boxes share (`LayoutContext::contribute`). A question leaves none of
//! them, and neither does a layout that fails (ADR-0521 §4, §5).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::RenderId;
use flui_foundation::geometry::{Axis, Offset, Size};
use flui_foundation::inspect::Inspect;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::error::RenderError;
use flui_rendering::layout::{
    BoxLayout, End, Gathers, Hooks, KidsOf, LayoutContext, Many, Mounted, Render, RenderConfig,
    Room,
};
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::testing::{
    BoxQueryRun, LayoutRun, Probe, RenderTester, box_node, update_render_object,
};
use flui_rendering::traits::TextBaseline;
use flui_rendering::{RenderResult, RenderUpdateImpact};

/// The widths given to it, with the boxes that gave them, until it panics.
#[derive(Debug, Default)]
struct Record {
    given: RefCell<Vec<(f64, RenderId)>>,
    panics: Cell<bool>,
}

impl Gathers<f64> for Record {
    fn gather(&self, width: f64, by: RenderId) {
        assert!(!self.panics.get(), "deliberate test failure in a record");
        self.given.borrow_mut().push((width, by));
    }
}

/// How a [`Shelf`] ends its layout.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Ending {
    Well,
    /// Without a value for the hooks.
    LeavingNothing,
    /// With an error after it left everything.
    Failing,
    /// With a second contribution.
    GivingTwice,
}

/// Stands as many children beside each other as there are, each as wide as the widest, and leaves that
/// width.
#[derive(Clone, RenderConfig, Inspect)]
#[keeps(f64)]
struct Shelf {
    #[affects(layout)]
    #[inspect(skip)]
    ends: Ending,
    #[affects(by = marks_nothing)]
    #[inspect(skip)]
    record: Rc<Record>,
}

fn marks_nothing(_: &Rc<Record>, _: &Rc<Record>) -> RenderUpdateImpact {
    RenderUpdateImpact::NONE
}

impl Render for Shelf {
    type Children = Many<BoxProtocol>;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .kept_line(|widest, kind| (kind == TextBaseline::Alphabetic).then_some(*widest / 2.0))
        .inspect(|shown, out| {
            if let Some(widest) = shown.kept() {
                out.field("widest", widest);
            }
        });
}

impl BoxLayout for Shelf {
    fn layout(
        &self,
        room: Room,
        children: KidsOf<'_, Self>,
        cx: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let mut widest = 0.0_f64;
        for at in 0..children.len() {
            let child = children.peek(at).expect("one of those there are");
            widest = widest.max(
                child
                    .ask(Room::OPEN.asking(Axis::Horizontal, End::Most))?
                    .width,
            );
        }
        assert!(children.peek(children.len()).is_none());
        if self.ends != Ending::LeavingNothing {
            cx.keep(widest);
        }
        cx.contribute(&self.record, widest)?;
        match self.ends {
            Ending::Failing => return Err(RenderError::TextContextBusy),
            Ending::GivingTwice => cx.contribute(&self.record, widest)?,
            Ending::Well | Ending::LeavingNothing => {}
        }
        let mut left = 0.0;
        for child in children {
            let child = child.layout(Room::OPEN.give(Axis::Horizontal, widest..=widest))?;
            child.place(Offset::new(left, 0.0));
            left += widest;
        }
        Ok(room.clamp(Size::new(left, 20.0)))
    }
}

/// A box that wants to be as wide as it says.
#[derive(RenderConfig, Inspect)]
struct Wide {
    #[affects(layout)]
    width: f64,
}

impl Render for Wide {
    type Children = ();
}

impl BoxLayout for Wide {
    fn layout(&self, room: Room, (): (), _: &mut LayoutContext<'_, Self>) -> RenderResult<Size> {
        Ok(room.clamp(Size::new(self.width, 10.0)))
    }
}

/// A shelf of three boxes, the widest of them 30 wide, before its first layout.
fn shelf(ends: Ending) -> (LayoutRun, Rc<Record>) {
    let record = Rc::<Record>::default();
    let shelf = Shelf {
        ends,
        record: Rc::clone(&record),
    };
    let mut tree = box_node(Mounted::new(shelf)).label("shelf");
    for (width, label) in [(10.0, "first"), (30.0, "second"), (20.0, "third")] {
        tree = tree.child(box_node(Mounted::new(Wide { width })).label(label));
    }
    let run = RenderTester::mount(tree)
        .with_constraints(BoxConstraints::loose(Size::new(200.0, 200.0)))
        .run_mount();
    (run, record)
}

fn change<T: BoxLayout>(run: &mut LayoutRun, label: &str, change: impl FnOnce(&T) -> T) {
    let id = run.id(label);
    update_render_object::<Mounted<T>>(run.owner_mut(), id, |shown| {
        let mut next = change(shown.configuration());
        shown.update(&mut next)
    });
}

/// What the hooks of the shelf read.
fn kept(run: &LayoutRun) -> Option<f64> {
    run.node_snapshot(run.id("shelf")).fact_as("widest").ok()
}

#[test]
fn a_value_is_shown_with_the_places_of_its_layout() {
    let (mut run, _) = shelf(Ending::Well);
    assert_eq!(kept(&run), None, "nothing is left before a layout");
    run.relayout();
    let at = |run: &LayoutRun| run.offset(run.id("third")).dx;
    assert_eq!((kept(&run), at(&run)), (Some(30.0), 60.0));

    change::<Wide>(&mut run, "first", |_| Wide { width: 40.0 });
    assert_eq!((kept(&run), at(&run)), (Some(30.0), 60.0));
    run.relayout();
    assert_eq!((kept(&run), at(&run)), (Some(40.0), 80.0));

    change::<Shelf>(&mut run, "shelf", |shelf| Shelf {
        ends: Ending::LeavingNothing,
        ..shelf.clone()
    });
    run.relayout();
    assert_eq!(
        kept(&run),
        None,
        "a layout that leaves nothing takes it back"
    );
}

#[test]
fn a_layout_that_fails_leaves_what_was_shown() {
    let (mut run, record) = shelf(Ending::Well);
    run.relayout();
    let given = record.given.borrow().len();
    change::<Wide>(&mut run, "first", |_| Wide { width: 40.0 });
    change::<Shelf>(&mut run, "shelf", |shelf| Shelf {
        ends: Ending::Failing,
        ..shelf.clone()
    });
    let failed = run.owner_mut().layout_pass().run_layout();
    assert!(failed.is_err(), "{failed:?}");
    assert_eq!(kept(&run), Some(30.0));
    assert_eq!(
        record.given.borrow().len(),
        given,
        "and its record hears of none"
    );
}

#[test]
fn a_question_leaves_nothing() {
    let (mut run, record) = shelf(Ending::Well);
    let id = run.id("shelf");
    let room = BoxConstraints::loose(Size::new(200.0, 200.0));
    assert_eq!(run.dry_layout(id, room), Size::new(90.0, 20.0));
    assert_eq!(run.max_intrinsic_width(id, f64::INFINITY), 90.0);
    assert_eq!(kept(&run), None);
    assert_eq!(*record.given.borrow(), []);
}

#[test]
fn a_box_has_the_line_its_layout_left() {
    let (mut run, _) = shelf(Ending::Well);
    let id = run.id("shelf");
    let room = BoxConstraints::loose(Size::new(200.0, 200.0));
    let lines = [
        (TextBaseline::Alphabetic, Some(15.0)),
        (TextBaseline::Ideographic, None),
    ];
    for (kind, line) in lines {
        assert_eq!(
            run.dry_baseline(id, room, kind),
            line,
            "asked before a layout"
        );
    }
    run.relayout();
    for (kind, line) in lines {
        assert_eq!(run.baseline(id, kind), line, "{kind:?}");
    }

    change::<Shelf>(&mut run, "shelf", |shelf| Shelf {
        ends: Ending::LeavingNothing,
        ..shelf.clone()
    });
    run.relayout();
    assert_eq!(run.baseline(id, TextBaseline::Alphabetic), None);
    assert_eq!(run.dry_baseline(id, room, TextBaseline::Alphabetic), None);
}

#[test]
fn a_shared_record_is_given_what_each_layout_measured() {
    let (mut run, record) = shelf(Ending::Well);
    let id = run.id("shelf");
    run.relayout();
    assert_eq!(*record.given.borrow(), [(30.0, id)]);
    change::<Wide>(&mut run, "third", |_| Wide { width: 50.0 });
    run.relayout();
    assert_eq!(*record.given.borrow(), [(30.0, id), (50.0, id)]);
}

#[test]
fn a_layout_gives_to_one_record_once() {
    let (mut run, record) = shelf(Ending::GivingTwice);
    let _ = run.owner_mut().layout_pass().run_layout();
    assert_eq!(kept(&run), None, "the layout failed");
    assert_eq!(*record.given.borrow(), []);
}

/// The panic of a record fails the layout that gives to it: the value and the places stay together.
#[test]
fn a_record_that_panics_fails_the_layout() {
    let (mut run, record) = shelf(Ending::Well);
    run.relayout();
    record.panics.set(true);
    change::<Wide>(&mut run, "first", |_| Wide { width: 40.0 });
    let _ = run.owner_mut().layout_pass().run_layout();
    let id = run.id("shelf");
    assert_eq!((kept(&run), run.box_geometry(id).width), (Some(30.0), 90.0));
    assert_eq!(record.given.borrow().len(), 1);
}
