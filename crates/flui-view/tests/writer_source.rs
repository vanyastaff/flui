//! `LifecycleContext::writer_source` (ADR-0086): the source a widget takes from
//! its lifecycle context writes into its own presentation's graph and rebuilds
//! the reader.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_objects::RenderSizedBox;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::protocol::BoxProtocol;
use flui_testing::widgets::{lay_out, tight};
use flui_view::prelude::*;
use flui_view::testing::{Record, Recorder, Recording};

const FRAME: Duration = Duration::from_millis(16);

/// A leaf that renders nothing, so a build chain bottoms out.
#[derive(Clone)]
struct Leaf;

impl RenderView for Leaf {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        RenderSizedBox::shrink()
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }
}

impl View for Leaf {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// The signal and the writer source the reader acquires in `create_state`.
type Acquired = (Signal<u32>, WriterSource);

pub(crate) fn writer_source_from_init_state_writes_and_rebuilds_the_reader() {
    let recording = Recording::new();
    let acquired: Rc<RefCell<Option<Acquired>>> = Rc::default();
    let reads: Rc<RefCell<Vec<u32>>> = Rc::default();
    let reader = Recorder::new(Leaf, &recording)
        .on_create_state({
            let acquired = Rc::clone(&acquired);
            move |ctx| *acquired.borrow_mut() = Some((ctx.signal(0), ctx.writer_source()))
        })
        .on_build({
            let acquired = Rc::clone(&acquired);
            let reads = Rc::clone(&reads);
            move |ctx| {
                let (count, _) = acquired.borrow().clone().expect("acquired in create_state");
                reads.borrow_mut().push(count.get(ctx));
            }
        });
    let mut laid = lay_out(reader, tight(100.0, 100.0));
    assert_eq!(*reads.borrow(), [0], "mounted once, read the initial value");
    let (count, source) = acquired.borrow().clone().expect("the reader built");

    assert_eq!(source.write(|ctx| count.set(ctx, 5)), Ok(()));
    laid.pump_for(FRAME);

    assert_eq!(
        *reads.borrow(),
        [0, 5],
        "the write rebuilt the reader exactly once, and it read the new value"
    );
    assert_eq!(recording.count(Record::Built), 2, "{recording:?}");
    let report = laid.with_build_owner_mut(|owner| owner.last_frame_build_report());
    assert_eq!(report.count(RebuildReason::SignalChange), 1, "{report:?}");
}
